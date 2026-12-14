//! 安全策略配置规范化、防绕过校验与原子持久化加载器（ADR-0028）。

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;

use agent_core::{PathAccessKind, ShellKind};
use command_guard::{ShellSyntax, extract_safe_command_prefix};
use workspace_sandbox::{
    is_forbidden_remember_directory, strip_display_path, workspace_roots_equivalent,
};

use runtime_dto::{
    CommandPrefixRuleDto, IpcError, WorkspaceContentTrustDto, WorkspaceExtraDirDto,
    WorkspaceTrustEntryDto,
};

use crate::config_store::{POLICY_CONFIG_FILENAME, write_json_atomic};

use super::PersistentPolicyConfig;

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

pub(super) fn matching_workspace_key(
    map: &BTreeMap<String, WorkspaceTrustEntryDto>,
    query: &str,
) -> Option<String> {
    map.keys()
        .find(|existing| trust_paths_equivalent(existing, query))
        .cloned()
}

pub(super) fn find_or_canonical_workspace_key(
    map: &BTreeMap<String, WorkspaceTrustEntryDto>,
    raw: &str,
) -> Result<String, IpcError> {
    let normalized = normalize_trust_path_key(raw)?;
    Ok(matching_workspace_key(map, &normalized).unwrap_or(normalized))
}

pub(super) fn prune_if_empty(map: &mut BTreeMap<String, WorkspaceTrustEntryDto>, key: &str) {
    if map.get(key).is_some_and(WorkspaceTrustEntryDto::is_empty) {
        map.remove(key);
    }
}

pub(super) fn validate_tool_name(raw: &str) -> Result<String, IpcError> {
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

pub(super) fn validate_raw_prefix_tokens(tokens: &[String]) -> Result<(), IpcError> {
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

pub(super) fn validate_command_prefix_rule(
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
    Ok(CommandPrefixRuleDto {
        shell,
        prefix: canonical,
    })
}

pub(super) fn validate_extra_dir_entry(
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

/// 合并等价工作区键的内容信任状态：冲突时按 fail-closed 优先保留 `Untrusted`（`Untrusted > Trusted > None`）。
const fn merge_content_trust(
    current: Option<WorkspaceContentTrustDto>,
    incoming: Option<WorkspaceContentTrustDto>,
) -> Option<WorkspaceContentTrustDto> {
    match (current, incoming) {
        (Some(WorkspaceContentTrustDto::Untrusted), _)
        | (_, Some(WorkspaceContentTrustDto::Untrusted)) => {
            Some(WorkspaceContentTrustDto::Untrusted)
        }
        (Some(WorkspaceContentTrustDto::Trusted), _)
        | (_, Some(WorkspaceContentTrustDto::Trusted)) => Some(WorkspaceContentTrustDto::Trusted),
        (None, None) => None,
    }
}

fn merge_workspace_entry(
    target: &mut WorkspaceTrustEntryDto,
    incoming: &WorkspaceTrustEntryDto,
    protected_paths: &[String],
    strict: bool,
) -> Result<(), IpcError> {
    for cmd in &incoming.command_prefixes {
        match validate_command_prefix_rule(cmd.shell, &cmd.prefix) {
            Ok(v) if !target.command_prefixes.contains(&v) => target.command_prefixes.push(v),
            Ok(_) => {}
            Err(e) if strict => return Err(e),
            Err(_) => {}
        }
    }
    for dir in &incoming.extra_dirs {
        match validate_extra_dir_entry(&dir.canonical_dir, dir.access, protected_paths) {
            Ok(v) => merge_extra_dir(&mut target.extra_dirs, v),
            Err(e) if strict => return Err(e),
            Err(_) => {}
        }
    }
    for tool in &incoming.allowed_tools {
        match validate_tool_name(tool) {
            Ok(v) if !target.allowed_tools.contains(&v) => target.allowed_tools.push(v),
            Ok(_) => {}
            Err(e) if strict => return Err(e),
            Err(_) => {}
        }
    }
    target.content_trust = merge_content_trust(target.content_trust, incoming.content_trust);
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

fn sanitize_protected_paths(raw: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(raw.len());
    let mut seen = HashSet::with_capacity(raw.len());
    for item in raw {
        if item.contains('\0') || item.chars().any(char::is_control) {
            continue;
        }
        let trimmed = item.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_owned()) {
            out.push(trimmed.to_owned());
        }
    }
    out
}

fn normalize_policy_config(
    config: &PersistentPolicyConfig,
    strict: bool,
) -> Result<PersistentPolicyConfig, IpcError> {
    let protected_paths = match validate_protected_paths(&config.protected_paths) {
        Ok(list) => list,
        Err(e) if strict => return Err(e),
        Err(_) => sanitize_protected_paths(&config.protected_paths),
    };
    let mut merged: BTreeMap<String, WorkspaceTrustEntryDto> = BTreeMap::new();

    for (raw_key, incoming_entry) in &config.workspace_trust {
        let key = match find_or_canonical_workspace_key(&merged, raw_key) {
            Ok(k) => k,
            Err(e) if strict => return Err(e),
            Err(_) => continue,
        };
        let target_entry = merged.entry(key.clone()).or_default();
        merge_workspace_entry(target_entry, incoming_entry, &protected_paths, strict)?;
        prune_if_empty(&mut merged, &key);
    }

    Ok(PersistentPolicyConfig {
        default_mode: config.default_mode,
        protected_paths,
        workspace_trust: merged,
    })
}

/// 校验并归一化完整 `PersistentPolicyConfig`（含工作区等价键归并、外目录去重与安全前缀二次核验）。
pub fn validate_persistent_policy_config(
    config: &PersistentPolicyConfig,
) -> Result<PersistentPolicyConfig, IpcError> {
    normalize_policy_config(config, true)
}

/// 从磁盘加载 `policy.json`；缺失或 JSON 损坏回退默认，仅隔离剔除局部失效信任条目而非重置整库。
#[must_use]
pub fn load_policy_config_or_default(path: &Path) -> PersistentPolicyConfig {
    let Ok(text) = fs::read_to_string(path) else {
        return PersistentPolicyConfig::default();
    };
    let Ok(parsed) = serde_json::from_str::<PersistentPolicyConfig>(&text) else {
        return PersistentPolicyConfig::default();
    };
    normalize_policy_config(&parsed, false).unwrap_or_default()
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
