//! 持久化安全策略配置管理（`policy.json`，契约见 ADR-0028 第 5、6 节）。
//!
//! 安全不变量：
//! - 顶层仅保留 `{ defaultMode, protectedPaths, workspaceTrust }`；
//! - 全部高危命令 7 类基线与路径越界/软链/受保护路径底线由策略引擎硬编码强制执行，不可经配置关闭；
//! - `workspaceTrust` 的审批项仅能经 `resolve_approval` 增量写入，内容信任仅能经 `set_workspace_content_trust` 写入，经 `revoke_workspace_trust` 单向收缩，严禁经 `save_security_policy` 构造或改写；
//! - 落盘与内存校验同步复检命令前缀白名单、危险参数禁区及禁止记忆目录（盘符根/系统根/家目录/`protectedPaths`）。

#[cfg(test)]
mod tests;
mod validation;

use std::collections::BTreeMap;
use std::path::Path;

use agent_core::{ApprovalMode, PathAccessKind, RememberPayload};
use serde::{Deserialize, Serialize};
use workspace_sandbox::is_forbidden_remember_directory;

use runtime_dto::{
    CommandPrefixRuleDto, IpcError, RevokeTrustTargetDto, SecurityPolicyDto,
    WorkspaceContentTrustDto, WorkspaceTrustEntryDto,
};

use validation::{
    find_or_canonical_workspace_key, matching_workspace_key, prune_if_empty,
    validate_command_prefix_rule, validate_extra_dir_entry, validate_raw_prefix_tokens,
    validate_tool_name,
};
pub use validation::{
    load_policy_config_or_default, normalize_trust_path_key, save_policy_config_atomic,
    trust_paths_equivalent, validate_persistent_policy_config, validate_protected_paths,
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

    /// 查询指定工作区目录是否已显式授予内容信任（仅 `Some(Trusted)` 返回 `true`，缺失或 `Untrusted` 均 fail-closed）。
    #[must_use]
    pub fn is_workspace_content_trusted(&self, workspace_root: &str) -> bool {
        self.find_workspace_trust(workspace_root)
            .is_some_and(|entry| entry.content_trust == Some(WorkspaceContentTrustDto::Trusted))
    }

    /// 在 `policy_write_lock` 保护下记录或切换指定工作区目录的内容信任状态（仅修改 `content_trust`，不触碰其余三项审批授权）。
    ///
    /// 通过 `trust_paths_equivalent` 复用既有等价工作区键，避免因盘符大小写或斜杠差异裂变重复键；返回是否实际发生变更。
    pub fn set_workspace_content_trust(
        &mut self,
        canonical_workspace_root: &str,
        decision: WorkspaceContentTrustDto,
    ) -> Result<bool, IpcError> {
        let ws_key =
            find_or_canonical_workspace_key(&self.workspace_trust, canonical_workspace_root)?;
        let entry = self.workspace_trust.entry(ws_key).or_default();
        if entry.content_trust == Some(decision) {
            return Ok(false);
        }
        entry.content_trust = Some(decision);
        Ok(true)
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
            RevokeTrustTargetDto::All | RevokeTrustTargetDto::ContentTrust => {}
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
                RevokeTrustTargetDto::ContentTrust => {
                    if let Some(entry) = self.workspace_trust.get_mut(&key) {
                        if entry.content_trust.take().is_some() {
                            changed = true;
                        }
                        prune_if_empty(&mut self.workspace_trust, &key);
                    }
                }
            }
        }
        Ok(changed)
    }

    /// 当 `protectedPaths` 收紧时自动裁剪与之重叠的既有 `extraDirs` 授权并清理空工作区条目。
    pub fn prune_forbidden_extra_dirs(&mut self) {
        let protected = &self.protected_paths;
        self.workspace_trust.retain(|_, entry| {
            entry.extra_dirs.retain(|dir| {
                !is_forbidden_remember_directory(Path::new(&dir.canonical_dir), protected)
            });
            !entry.is_empty()
        });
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
