//! 持久化安全策略配置管理（`policy.json`，契约见 ADR-0028 第 5、6 节）。
//!
//! 安全不变量：
//! - 顶层仅保留 `{ defaultMode, protectedPaths, workspaceTrust }`；
//! - 全部高危命令 7 类基线与路径越界/软链/受保护路径底线由策略引擎硬编码强制执行，不可经配置关闭；
//! - `workspaceTrust` 仅能经 `resolve_approval` 增量写入、经 `revoke_workspace_trust` 单向收缩，严禁经 `save_security_policy` 构造或改写；
//! - 落盘与内存校验同步复检命令前缀白名单、危险参数禁区及禁止记忆目录（盘符根/系统根/家目录/`protectedPaths`）。

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;

use agent_core::{ApprovalMode, PathAccessKind, RememberPayload, ShellKind};
use command_guard::{ShellSyntax, extract_safe_command_prefix};
use serde::{Deserialize, Serialize};
use workspace_sandbox::{
    is_forbidden_remember_directory, strip_display_path, workspace_roots_equivalent,
};

use crate::config_store::{POLICY_CONFIG_FILENAME, write_json_atomic};
use crate::dto::{
    CommandPrefixRuleDto, IpcError, RevokeTrustTargetDto, SecurityPolicyDto, WorkspaceExtraDirDto,
    WorkspaceTrustEntryDto,
};

/// ADR-0012 / ADR-0028 冻结的默认敏感文件保护路径基线。
pub const DEFAULT_PROTECTED_PATHS: [&str; 9] = [
    "**/.env",
    "**/.env.*",
    "**/secrets/**",
    "secrets/**",
    "**/*.pem",
    "**/*.key",
    "**/*.p12",
    "**/*.pfx",
    "**/.git/credentials",
];

fn default_protected_paths() -> Vec<String> {
    DEFAULT_PROTECTED_PATHS
        .iter()
        .map(|p| (*p).to_owned())
        .collect()
}

/// 落盘至 `policy.json` 的持久化安全策略配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PersistentPolicyConfig {
    #[serde(default)]
    pub default_mode: ApprovalMode,
    #[serde(default = "default_protected_paths")]
    pub protected_paths: Vec<String>,
    #[serde(default)]
    pub workspace_trust: BTreeMap<String, WorkspaceTrustEntryDto>,
}

impl Default for PersistentPolicyConfig {
    fn default() -> Self {
        Self {
            default_mode: ApprovalMode::AutoEdit,
            protected_paths: default_protected_paths(),
            workspace_trust: BTreeMap::new(),
        }
    }
}

impl PersistentPolicyConfig {
    /// 转换为下发前端的 `SecurityPolicyDto`。
    #[must_use]
    pub fn to_dto(&self) -> SecurityPolicyDto {
        SecurityPolicyDto {
            default_mode: self.default_mode,
            protected_paths: self.protected_paths.clone(),
            default_protected_paths: default_protected_paths(),
            workspace_trust: self.workspace_trust.clone(),
        }
    }

    /// 按工作区规范路径查询对应工作区持久信任清单（支持 Windows 大小写与 `\\?\` 归并匹配）。
    #[must_use]
    pub fn find_workspace_trust(&self, workspace_root: &str) -> Option<&WorkspaceTrustEntryDto> {
        let Ok(query_key) = normalize_trust_path_key(workspace_root) else {
            return None;
        };
        if let Some(exact) = self.workspace_trust.get(&query_key) {
            return Some(exact);
        }
        self.workspace_trust
            .iter()
            .find(|(key, _)| trust_paths_equivalent(key, &query_key))
            .map(|(_, entry)| entry)
    }

    /// 在 `policy_write_lock` 保护下增量追加单条“记住授权”载荷，并返回精确回滚增量凭据。
    pub fn apply_remember_payload(
        &mut self,
        canonical_workspace_root: &str,
        payload: &RememberPayload,
    ) -> Result<WorkspaceTrustDelta, IpcError> {
        let ws_key =
            find_or_canonical_workspace_key(&self.workspace_trust, canonical_workspace_root)?;
        let delta = match payload {
            RememberPayload::CommandPrefix { shell, prefix } => {
                let rule = validate_command_prefix_rule(*shell, prefix)?;
                let entry = self.workspace_trust.entry(ws_key.clone()).or_default();
                if entry.command_prefixes.contains(&rule) {
                    WorkspaceTrustDelta::Noop
                } else {
                    entry.command_prefixes.push(rule.clone());
                    WorkspaceTrustDelta::InsertedCommandPrefix {
                        workspace_key: ws_key,
                        rule,
                    }
                }
            }
            RememberPayload::ExternalDirectory {
                canonical_dir,
                access,
            } => {
                let raw_dir = canonical_dir.to_string_lossy();
                let validated = validate_extra_dir_entry(&raw_dir, *access, &self.protected_paths)?;
                let entry = self.workspace_trust.entry(ws_key.clone()).or_default();
                if let Some(existing) = entry.extra_dirs.iter_mut().find(|item| {
                    trust_paths_equivalent(&item.canonical_dir, &validated.canonical_dir)
                }) {
                    if existing.access == PathAccessKind::Read
                        && validated.access == PathAccessKind::Write
                    {
                        let key_dir = existing.canonical_dir.clone();
                        existing.access = PathAccessKind::Write;
                        WorkspaceTrustDelta::UpgradedExtraDirToWrite {
                            workspace_key: ws_key,
                            canonical_dir: key_dir,
                        }
                    } else {
                        WorkspaceTrustDelta::Noop
                    }
                } else {
                    let dir_key = validated.canonical_dir.clone();
                    entry.extra_dirs.push(validated);
                    WorkspaceTrustDelta::InsertedExtraDir {
                        workspace_key: ws_key,
                        canonical_dir: dir_key,
                    }
                }
            }
            RememberPayload::Tool { tool_name } => {
                let normalized_tool = validate_tool_name(tool_name)?;
                let entry = self.workspace_trust.entry(ws_key.clone()).or_default();
                if entry.allowed_tools.contains(&normalized_tool) {
                    WorkspaceTrustDelta::Noop
                } else {
                    entry.allowed_tools.push(normalized_tool.clone());
                    WorkspaceTrustDelta::InsertedAllowedTool {
                        workspace_key: ws_key,
                        tool_name: normalized_tool,
                    }
                }
            }
        };
        Ok(delta)
    }

    /// 精确回滚单次 [`Self::apply_remember_payload`] 所做的增量修改（绝不误删此前已存在或并发新增的条目）。
    pub fn rollback_remember_delta(&mut self, delta: WorkspaceTrustDelta) {
        match delta {
            WorkspaceTrustDelta::Noop => {}
            WorkspaceTrustDelta::InsertedCommandPrefix {
                workspace_key,
                rule,
            } => {
                if let Some(key) = matching_workspace_key(&self.workspace_trust, &workspace_key)
                    && let Some(entry) = self.workspace_trust.get_mut(&key)
                {
                    entry.command_prefixes.retain(|item| item != &rule);
                    prune_if_empty(&mut self.workspace_trust, &key);
                }
            }
            WorkspaceTrustDelta::InsertedExtraDir {
                workspace_key,
                canonical_dir,
            } => {
                if let Some(key) = matching_workspace_key(&self.workspace_trust, &workspace_key)
                    && let Some(entry) = self.workspace_trust.get_mut(&key)
                {
                    entry.extra_dirs.retain(|item| {
                        !trust_paths_equivalent(&item.canonical_dir, &canonical_dir)
                    });
                    prune_if_empty(&mut self.workspace_trust, &key);
                }
            }
            WorkspaceTrustDelta::UpgradedExtraDirToWrite {
                workspace_key,
                canonical_dir,
            } => {
                if let Some(key) = matching_workspace_key(&self.workspace_trust, &workspace_key)
                    && let Some(entry) = self.workspace_trust.get_mut(&key)
                    && let Some(item) = entry
                        .extra_dirs
                        .iter_mut()
                        .find(|item| trust_paths_equivalent(&item.canonical_dir, &canonical_dir))
                {
                    item.access = PathAccessKind::Read;
                }
            }
            WorkspaceTrustDelta::InsertedAllowedTool {
                workspace_key,
                tool_name,
            } => {
                if let Some(key) = matching_workspace_key(&self.workspace_trust, &workspace_key)
                    && let Some(entry) = self.workspace_trust.get_mut(&key)
                {
                    entry.allowed_tools.retain(|item| item != &tool_name);
                    prune_if_empty(&mut self.workspace_trust, &key);
                }
            }
        }
    }

    /// 按工作区路径键单向收缩或清空已保存的持久信任，返回是否实际发生变更。
    pub fn revoke_workspace_trust(
        &mut self,
        workspace_key: &str,
        target: &RevokeTrustTargetDto,
    ) -> Result<bool, IpcError> {
        let normalized_ws = normalize_trust_path_key(workspace_key)?;
        match target {
            RevokeTrustTargetDto::All => {}
            RevokeTrustTargetDto::CommandPrefix { prefix, .. } => {
                validate_raw_prefix_tokens(prefix)?;
            }
            RevokeTrustTargetDto::ExtraDir { canonical_dir } => {
                let _ = normalize_trust_path_key(canonical_dir)?;
            }
            RevokeTrustTargetDto::Tool { tool_name } => {
                let _ = validate_tool_name(tool_name)?;
            }
        }

        let matched_keys: Vec<String> = self
            .workspace_trust
            .keys()
            .filter(|k| trust_paths_equivalent(k, &normalized_ws))
            .cloned()
            .collect();
        if matched_keys.is_empty() {
            return Ok(false);
        }

        let mut changed = false;
        for key in matched_keys {
            match target {
                RevokeTrustTargetDto::All => {
                    if self.workspace_trust.remove(&key).is_some() {
                        changed = true;
                    }
                }
                RevokeTrustTargetDto::CommandPrefix { shell, prefix } => {
                    if let Some(entry) = self.workspace_trust.get_mut(&key) {
                        let before = entry.command_prefixes.len();
                        entry
                            .command_prefixes
                            .retain(|rule| !(rule.shell == *shell && &rule.prefix == prefix));
                        if entry.command_prefixes.len() != before {
                            changed = true;
                        }
                        prune_if_empty(&mut self.workspace_trust, &key);
                    }
                }
                RevokeTrustTargetDto::ExtraDir { canonical_dir } => {
                    let norm_dir = normalize_trust_path_key(canonical_dir)?;
                    if let Some(entry) = self.workspace_trust.get_mut(&key) {
                        let before = entry.extra_dirs.len();
                        entry
                            .extra_dirs
                            .retain(|dir| !trust_paths_equivalent(&dir.canonical_dir, &norm_dir));
                        if entry.extra_dirs.len() != before {
                            changed = true;
                        }
                        prune_if_empty(&mut self.workspace_trust, &key);
                    }
                }
                RevokeTrustTargetDto::Tool { tool_name } => {
                    let norm_tool = validate_tool_name(tool_name)?;
                    if let Some(entry) = self.workspace_trust.get_mut(&key) {
                        let before = entry.allowed_tools.len();
                        entry.allowed_tools.retain(|name| name != &norm_tool);
                        if entry.allowed_tools.len() != before {
                            changed = true;
                        }
                        prune_if_empty(&mut self.workspace_trust, &key);
                    }
                }
            }
        }
        Ok(changed)
    }
}

/// 单次工作区信任写入的精确回滚凭据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceTrustDelta {
    Noop,
    InsertedCommandPrefix {
        workspace_key: String,
        rule: CommandPrefixRuleDto,
    },
    InsertedExtraDir {
        workspace_key: String,
        canonical_dir: String,
    },
    UpgradedExtraDirToWrite {
        workspace_key: String,
        canonical_dir: String,
    },
    InsertedAllowedTool {
        workspace_key: String,
        tool_name: String,
    },
}

const fn shell_kind_to_syntax(kind: ShellKind) -> ShellSyntax {
    if kind.is_powershell() {
        ShellSyntax::PowerShell
    } else {
        ShellSyntax::Posix
    }
}

fn is_windows_drive_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\')
}

fn is_lexical_absolute_path(path: &str) -> bool {
    if path.starts_with('/') {
        return !path.starts_with("//");
    }
    is_windows_drive_path(path)
}

/// 剥离冗余前缀/尾部斜杠，规范化 `workspaceTrust` 工作区键或外部目录键。
pub fn normalize_trust_path_key(raw: &str) -> Result<String, IpcError> {
    if raw.contains('\0') || raw.chars().any(char::is_control) {
        return Err(IpcError::invalid_input("路径不能包含控制字符或空字节"));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(IpcError::invalid_input("路径不能为空白"));
    }
    let unprefixed = trimmed
        .strip_prefix(r"\\?\")
        .filter(|rest| !rest.to_ascii_uppercase().starts_with("UNC\\"))
        .unwrap_or(trimmed);
    let stripped = strip_display_path(Path::new(unprefixed));
    let mut normalized = stripped.to_string_lossy().into_owned();
    while normalized.len() > 1 && (normalized.ends_with('/') || normalized.ends_with('\\')) {
        if normalized.len() == 3 && normalized.as_bytes()[1] == b':' {
            break;
        }
        normalized.pop();
    }
    if !is_lexical_absolute_path(&normalized) {
        return Err(IpcError::invalid_input(format!(
            "工作区信任路径必须为绝对路径：`{raw}`"
        )));
    }
    Ok(normalized)
}

fn canonical_compare_key(raw: &str) -> String {
    let stripped = raw
        .trim()
        .strip_prefix(r"\\?\")
        .filter(|rest| !rest.to_ascii_uppercase().starts_with("UNC\\"))
        .unwrap_or(raw.trim());
    let mut slashed = stripped.replace('\\', "/");
    while slashed.len() > 1 && slashed.ends_with('/') {
        if slashed.len() == 3 && slashed.as_bytes()[1] == b':' {
            break;
        }
        slashed.pop();
    }
    if is_windows_drive_path(&slashed) {
        slashed.to_ascii_lowercase()
    } else {
        slashed
    }
}

/// 按跨平台语义比较两条工作区键或外目录键是否指向同一目录（Windows 下按盘符大小写无关与斜杠归一化归并）。
#[must_use]
pub fn trust_paths_equivalent(lhs: &str, rhs: &str) -> bool {
    if is_windows_drive_path(lhs.trim_start_matches(r"\\?\"))
        || is_windows_drive_path(rhs.trim_start_matches(r"\\?\"))
    {
        return canonical_compare_key(lhs) == canonical_compare_key(rhs);
    }
    workspace_roots_equivalent(Path::new(lhs), Path::new(rhs))
}

fn matching_workspace_key(
    map: &BTreeMap<String, WorkspaceTrustEntryDto>,
    query: &str,
) -> Option<String> {
    map.keys()
        .find(|existing| trust_paths_equivalent(existing, query))
        .cloned()
}

fn find_or_canonical_workspace_key(
    map: &BTreeMap<String, WorkspaceTrustEntryDto>,
    raw: &str,
) -> Result<String, IpcError> {
    let normalized = normalize_trust_path_key(raw)?;
    Ok(matching_workspace_key(map, &normalized).unwrap_or(normalized))
}

fn prune_if_empty(map: &mut BTreeMap<String, WorkspaceTrustEntryDto>, key: &str) {
    if map.get(key).is_some_and(WorkspaceTrustEntryDto::is_empty) {
        map.remove(key);
    }
}

fn validate_tool_name(raw: &str) -> Result<String, IpcError> {
    if raw.contains('\0') || raw.chars().any(char::is_control) {
        return Err(IpcError::invalid_input("工具名不能包含控制字符或空字节"));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(IpcError::invalid_input("工具名不能为空白"));
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err(IpcError::invalid_input("工具名不能包含空白字符"));
    }
    Ok(trimmed.to_owned())
}

fn validate_raw_prefix_tokens(tokens: &[String]) -> Result<(), IpcError> {
    if tokens.is_empty() || tokens.len() > 2 {
        return Err(IpcError::invalid_input(
            "命令前缀必须包含 1 到 2 个非空词元",
        ));
    }
    for token in tokens {
        if token.contains('\0') || token.chars().any(char::is_control) {
            return Err(IpcError::invalid_input("命令前缀词元不能包含控制字符"));
        }
        if token.is_empty() || token.chars().any(char::is_whitespace) {
            return Err(IpcError::invalid_input(
                "命令前缀词元不能为空或包含空白字符",
            ));
        }
    }
    Ok(())
}

fn validate_command_prefix_rule(
    shell: ShellKind,
    raw_prefix: &[String],
) -> Result<CommandPrefixRuleDto, IpcError> {
    validate_raw_prefix_tokens(raw_prefix)?;
    let synthetic = raw_prefix.join(" ");
    let syntax = shell_kind_to_syntax(shell);
    let Some(canonical) = extract_safe_command_prefix(&synthetic, syntax) else {
        return Err(IpcError::invalid_input(format!(
            "命令前缀 `{synthetic}` 命中禁用命令、高危参数或语法安全限制，禁止写入信任列表"
        )));
    };
    if canonical.len() != raw_prefix.len() {
        return Err(IpcError::invalid_input(format!(
            "命令前缀 `{synthetic}` 与受控前缀分段数不匹配"
        )));
    }
    if canonical[0] != raw_prefix[0].to_ascii_lowercase()
        || (canonical.len() == 2 && canonical[1] != raw_prefix[1])
    {
        return Err(IpcError::invalid_input(format!(
            "命令前缀 `{synthetic}` 包含非规范词元，禁止写入信任列表"
        )));
    }
    Ok(CommandPrefixRuleDto {
        shell,
        prefix: canonical,
    })
}

fn validate_extra_dir_entry(
    raw_dir: &str,
    access: PathAccessKind,
    protected_paths: &[String],
) -> Result<WorkspaceExtraDirDto, IpcError> {
    let normalized = normalize_trust_path_key(raw_dir)?;
    if is_forbidden_remember_directory(Path::new(&normalized), protected_paths) {
        return Err(IpcError::invalid_input(format!(
            "禁止将根目录、系统目录、用户家目录或受保护路径 `{normalized}` 加入工作区额外目录信任"
        )));
    }
    Ok(WorkspaceExtraDirDto {
        canonical_dir: normalized,
        access,
    })
}

fn merge_extra_dir(out: &mut Vec<WorkspaceExtraDirDto>, incoming: WorkspaceExtraDirDto) {
    if let Some(existing) = out
        .iter_mut()
        .find(|item| trust_paths_equivalent(&item.canonical_dir, &incoming.canonical_dir))
    {
        // 只读授权可升级为读写，读写授权绝不降级。
        if existing.access == PathAccessKind::Read && incoming.access == PathAccessKind::Write {
            existing.access = PathAccessKind::Write;
        }
        return;
    }
    out.push(incoming);
}

fn validate_and_merge_workspace_entry(
    target: &mut WorkspaceTrustEntryDto,
    incoming: &WorkspaceTrustEntryDto,
    protected_paths: &[String],
) -> Result<(), IpcError> {
    for cmd in &incoming.command_prefixes {
        let validated = validate_command_prefix_rule(cmd.shell, &cmd.prefix)?;
        if !target.command_prefixes.contains(&validated) {
            target.command_prefixes.push(validated);
        }
    }
    for dir in &incoming.extra_dirs {
        let validated = validate_extra_dir_entry(&dir.canonical_dir, dir.access, protected_paths)?;
        merge_extra_dir(&mut target.extra_dirs, validated);
    }
    for tool in &incoming.allowed_tools {
        let validated = validate_tool_name(tool)?;
        if !target.allowed_tools.contains(&validated) {
            target.allowed_tools.push(validated);
        }
    }
    Ok(())
}

/// 校验并归一化受保护路径模式列表（禁空串/控制字符/`\0`，保序去重）。
pub fn validate_protected_paths(raw: &[String]) -> Result<Vec<String>, IpcError> {
    let mut out = Vec::with_capacity(raw.len());
    let mut seen = HashSet::with_capacity(raw.len());
    for item in raw {
        if item.contains('\0') || item.chars().any(char::is_control) {
            return Err(IpcError::invalid_input(
                "敏感文件保护路径模式不能包含控制字符或空字节",
            ));
        }
        let trimmed = item.trim();
        if trimmed.is_empty() {
            return Err(IpcError::invalid_input("敏感文件保护路径模式不能为空白"));
        }
        if seen.insert(trimmed.to_owned()) {
            out.push(trimmed.to_owned());
        }
    }
    Ok(out)
}

/// 校验并归一化完整 `PersistentPolicyConfig`（含工作区等价键归并、外目录去重与安全前缀二次核验）。
pub fn validate_persistent_policy_config(
    config: &PersistentPolicyConfig,
) -> Result<PersistentPolicyConfig, IpcError> {
    let protected_paths = validate_protected_paths(&config.protected_paths)?;
    let mut merged: BTreeMap<String, WorkspaceTrustEntryDto> = BTreeMap::new();

    for (raw_key, incoming_entry) in &config.workspace_trust {
        let key = find_or_canonical_workspace_key(&merged, raw_key)?;
        let target_entry = merged.entry(key.clone()).or_default();
        validate_and_merge_workspace_entry(target_entry, incoming_entry, &protected_paths)?;
        prune_if_empty(&mut merged, &key);
    }

    Ok(PersistentPolicyConfig {
        default_mode: config.default_mode,
        protected_paths,
        workspace_trust: merged,
    })
}

/// 从磁盘加载 `policy.json`；缺失、损坏或校验失败时回退默认安全策略。
#[must_use]
pub fn load_policy_config_or_default(path: &Path) -> PersistentPolicyConfig {
    let Ok(text) = fs::read_to_string(path) else {
        return PersistentPolicyConfig::default();
    };
    let Ok(parsed) = serde_json::from_str::<PersistentPolicyConfig>(&text) else {
        return PersistentPolicyConfig::default();
    };
    validate_persistent_policy_config(&parsed).unwrap_or_default()
}

/// 原子持久化 `policy.json`。
pub fn save_policy_config_atomic(
    path: &Path,
    config: &PersistentPolicyConfig,
) -> Result<(), IpcError> {
    let validated = validate_persistent_policy_config(config)?;
    let payload = serde_json::to_vec_pretty(&validated)
        .map_err(|err| IpcError::internal_error(format!("序列化安全策略配置失败：{err}")))?;
    write_json_atomic(path, POLICY_CONFIG_FILENAME, &payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::{RevokeWorkspaceTrustInput, SaveSecurityPolicyInput};

    #[test]
    fn default_policy_matches_adr_0028_defaults() {
        let cfg = PersistentPolicyConfig::default();
        assert_eq!(cfg.default_mode, ApprovalMode::AutoEdit);
        assert_eq!(cfg.protected_paths.len(), DEFAULT_PROTECTED_PATHS.len());
        assert!(cfg.workspace_trust.is_empty());
        let dto = cfg.to_dto();
        assert_eq!(dto.default_mode, ApprovalMode::AutoEdit);
        assert_eq!(dto.protected_paths, dto.default_protected_paths);
    }

    #[test]
    fn save_security_policy_input_rejects_workspace_trust_and_unknown_fields() {
        let with_trust = serde_json::json!({
            "defaultMode": "auto_edit",
            "protectedPaths": ["**/.env"],
            "workspaceTrust": {}
        });
        assert!(serde_json::from_value::<SaveSecurityPolicyInput>(with_trust).is_err());

        let with_legacy = serde_json::json!({
            "defaultMode": "auto_edit",
            "protectedPaths": ["**/.env"],
            "enableHighRiskCommandBaseline": false
        });
        assert!(serde_json::from_value::<SaveSecurityPolicyInput>(with_legacy).is_err());
    }

    #[test]
    fn merges_equivalent_windows_keys_and_upgrades_read_to_write_only() {
        let tmp = std::env::temp_dir().join(format!("zach-pol-test-{}", std::process::id()));
        fs::create_dir_all(&tmp).unwrap();
        let ext = tmp.join("ext");
        fs::create_dir_all(&ext).unwrap();
        let ext_str = strip_display_path(&ext).to_string_lossy().into_owned();

        let mut raw = PersistentPolicyConfig::default();
        raw.workspace_trust.insert(
            r"C:\Users\Dev\Repo\".to_owned(),
            WorkspaceTrustEntryDto {
                command_prefixes: vec![CommandPrefixRuleDto {
                    shell: ShellKind::Pwsh,
                    prefix: vec!["cargo".to_owned(), "test".to_owned()],
                }],
                extra_dirs: vec![WorkspaceExtraDirDto {
                    canonical_dir: ext_str.clone(),
                    access: PathAccessKind::Write,
                }],
                allowed_tools: vec!["custom_fetch".to_owned()],
            },
        );
        raw.workspace_trust.insert(
            r"c:\users\dev\repo".to_owned(),
            WorkspaceTrustEntryDto {
                command_prefixes: vec![CommandPrefixRuleDto {
                    shell: ShellKind::Pwsh,
                    prefix: vec!["cargo".to_owned(), "test".to_owned()],
                }],
                extra_dirs: vec![WorkspaceExtraDirDto {
                    canonical_dir: ext_str.clone(),
                    access: PathAccessKind::Read,
                }],
                allowed_tools: vec![],
            },
        );

        let validated = validate_persistent_policy_config(&raw).expect("应当成功合并");
        assert_eq!(validated.workspace_trust.len(), 1);
        let entry = validated.workspace_trust.values().next().unwrap();
        assert_eq!(entry.command_prefixes.len(), 1);
        assert_eq!(entry.extra_dirs.len(), 1);
        assert_eq!(entry.extra_dirs[0].access, PathAccessKind::Write);
        assert_eq!(entry.allowed_tools, vec!["custom_fetch"]);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn apply_remember_and_exact_rollback_preserves_existing_and_upgrades() {
        let tmp = std::env::temp_dir().join(format!("zach-pol-rb-{}", std::process::id()));
        let ws = tmp.join("ws");
        let ext = tmp.join("ext");
        fs::create_dir_all(&ws).unwrap();
        fs::create_dir_all(&ext).unwrap();
        let ws_str = strip_display_path(&ws).to_string_lossy().into_owned();

        let mut cfg = PersistentPolicyConfig::default();
        let delta_read = cfg
            .apply_remember_payload(
                &ws_str,
                &RememberPayload::ExternalDirectory {
                    canonical_dir: ext.clone(),
                    access: PathAccessKind::Read,
                },
            )
            .unwrap();
        assert!(matches!(
            delta_read,
            WorkspaceTrustDelta::InsertedExtraDir { .. }
        ));
        let delta_dup = cfg
            .apply_remember_payload(
                &ws_str,
                &RememberPayload::ExternalDirectory {
                    canonical_dir: ext.clone(),
                    access: PathAccessKind::Read,
                },
            )
            .unwrap();
        assert_eq!(delta_dup, WorkspaceTrustDelta::Noop);

        let delta_upgrade = cfg
            .apply_remember_payload(
                &ws_str,
                &RememberPayload::ExternalDirectory {
                    canonical_dir: ext.clone(),
                    access: PathAccessKind::Write,
                },
            )
            .unwrap();
        assert!(matches!(
            delta_upgrade,
            WorkspaceTrustDelta::UpgradedExtraDirToWrite { .. }
        ));
        assert_eq!(
            cfg.find_workspace_trust(&ws_str).unwrap().extra_dirs[0].access,
            PathAccessKind::Write
        );

        // 回滚升级：退回 Read 而非误删原有条目。
        cfg.rollback_remember_delta(delta_upgrade);
        assert_eq!(
            cfg.find_workspace_trust(&ws_str).unwrap().extra_dirs[0].access,
            PathAccessKind::Read
        );

        // 回滚无新增：零变更。
        cfg.rollback_remember_delta(delta_dup);
        assert_eq!(
            cfg.find_workspace_trust(&ws_str).unwrap().extra_dirs.len(),
            1
        );

        // 回滚首次插入：精确清空并剪除空工作区键。
        cfg.rollback_remember_delta(delta_read);
        assert!(cfg.workspace_trust.is_empty());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn revoke_workspace_trust_supports_all_and_targeted_items() {
        let revoke_wire = serde_json::json!({
            "workspaceKey": r"C:\repo",
            "target": { "kind": "command_prefix", "shell": "pwsh", "prefix": ["cargo", "test"] }
        });
        let parsed: RevokeWorkspaceTrustInput = serde_json::from_value(revoke_wire).unwrap();
        assert_eq!(parsed.workspace_key, r"C:\repo");

        let mut cfg = PersistentPolicyConfig::default();
        cfg.workspace_trust.insert(
            r"C:\Repo".to_owned(),
            WorkspaceTrustEntryDto {
                command_prefixes: vec![CommandPrefixRuleDto {
                    shell: ShellKind::Pwsh,
                    prefix: vec!["cargo".to_owned(), "test".to_owned()],
                }],
                extra_dirs: vec![],
                allowed_tools: vec!["custom_fetch".to_owned()],
            },
        );
        let changed = cfg
            .revoke_workspace_trust(r"c:\repo", &parsed.target)
            .unwrap();
        assert!(changed);
        assert_eq!(
            cfg.find_workspace_trust(r"C:\Repo").unwrap().allowed_tools,
            vec!["custom_fetch"]
        );

        let cleared = cfg
            .revoke_workspace_trust(r"C:\Repo", &RevokeTrustTargetDto::All)
            .unwrap();
        assert!(cleared);
        assert!(cfg.workspace_trust.is_empty());
    }

    #[test]
    fn rejects_forbidden_dirs_and_dangerous_command_prefixes() {
        let mut cfg = PersistentPolicyConfig::default();
        let err_dir = cfg.apply_remember_payload(
            r"C:\repo",
            &RememberPayload::ExternalDirectory {
                canonical_dir: Path::new(r"C:\").to_path_buf(),
                access: PathAccessKind::Read,
            },
        );
        assert!(err_dir.is_err());

        for bad in [
            vec!["bash".to_owned()],
            vec!["sudo".to_owned()],
            vec!["git".to_owned()],
            vec!["rm".to_owned()],
            vec!["git".to_owned(), "-c".to_owned()],
        ] {
            let err_cmd = cfg.apply_remember_payload(
                r"C:\repo",
                &RememberPayload::CommandPrefix {
                    shell: ShellKind::Bash,
                    prefix: bad,
                },
            );
            assert!(err_cmd.is_err());
        }
    }
}
