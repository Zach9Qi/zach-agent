//! 持久化安全策略与工作区持久信任撤销 DTO（ADR-0028 第 5、6 节、ADR-0032 第 3 节）。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub use super::approval::{ApprovalMode, PathAccessKind, ShellKind};

/// 持久化工作区信任中的单条已授权安全命令前缀。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "policy/")
)]
pub struct CommandPrefixRuleDto {
    #[cfg_attr(
        feature = "ts-export",
        ts(as = "crate::terminal::TerminalShellKindDto")
    )]
    pub shell: ShellKind,
    pub prefix: Vec<String>,
}

/// 持久化工作区信任中的单条工作区外目录读写授权。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "policy/")
)]
pub struct WorkspaceExtraDirDto {
    pub canonical_dir: String,
    #[cfg_attr(
        feature = "ts-export",
        ts(as = "crate::ts_export::PathAccessKindProxy")
    )]
    pub access: PathAccessKind,
}

/// 工作区规则、技能与模板等项目内容的一次性整体信任状态（ADR-0032 第 3 节）。
///
/// 缺失或为 `None` 时一律按未决拒绝（fail-closed）处理；仅当显式记为 `Trusted` 时允许加载工作区 L2 内容。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "WorkspaceContentTrust", export_to = "policy/")
)]
pub enum WorkspaceContentTrustDto {
    Trusted,
    Untrusted,
}

/// `set_workspace_content_trust` 入参：记录或切换指定工作区目录的内容信任状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "policy/")
)]
pub struct SetWorkspaceContentTrustInput {
    pub workspace_root: String,
    pub decision: WorkspaceContentTrustDto,
}

/// 单个工作区名下已记住的持久信任清单（审批项由 `resolve_approval` 增量写入，内容信任由 `set_workspace_content_trust` 写入，设置页可单向撤销）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "policy/")
)]
pub struct WorkspaceTrustEntryDto {
    #[serde(default)]
    pub command_prefixes: Vec<CommandPrefixRuleDto>,
    #[serde(default)]
    pub extra_dirs: Vec<WorkspaceExtraDirDto>,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub content_trust: Option<WorkspaceContentTrustDto>,
}

impl WorkspaceTrustEntryDto {
    /// 当该工作区名下所有审批信任条目与内容信任状态均为空时返回 `true`。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.command_prefixes.is_empty()
            && self.extra_dirs.is_empty()
            && self.allowed_tools.is_empty()
            && self.content_trust.is_none()
    }
}

/// 面向前端展示的持久化安全策略配置 DTO（ADR-0028 第 6 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "policy/")
)]
pub struct SecurityPolicyDto {
    #[cfg_attr(feature = "ts-export", ts(as = "crate::ts_export::ApprovalModeProxy"))]
    pub default_mode: ApprovalMode,
    pub protected_paths: Vec<String>,
    pub default_protected_paths: Vec<String>,
    #[cfg_attr(
        feature = "ts-export",
        ts(type = "Record<string, WorkspaceTrustEntryDto>")
    )]
    pub workspace_trust: BTreeMap<String, WorkspaceTrustEntryDto>,
}

/// 保存安全策略配置的入参；刻意只含 `{ defaultMode, protectedPaths }` 并启用 `deny_unknown_fields`，
/// 禁止前端经保存接口直接写入或伪造 `workspaceTrust`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "policy/")
)]
pub struct SaveSecurityPolicyInput {
    #[cfg_attr(feature = "ts-export", ts(as = "crate::ts_export::ApprovalModeProxy"))]
    pub default_mode: ApprovalMode,
    pub protected_paths: Vec<String>,
}

/// 撤销单条工作区信任或清空整组工作区信任的目标描述。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, rename = "RevokeTrustTarget", export_to = "policy/")
)]
pub enum RevokeTrustTargetDto {
    All,
    CommandPrefix {
        #[cfg_attr(
            feature = "ts-export",
            ts(as = "crate::terminal::TerminalShellKindDto")
        )]
        shell: ShellKind,
        prefix: Vec<String>,
    },
    ExtraDir {
        canonical_dir: String,
    },
    Tool {
        tool_name: String,
    },
    ContentTrust,
}

/// `revoke_workspace_trust` 入参：单向收缩删除指定工作区信任项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    feature = "ts-export",
    derive(ts_rs::TS),
    ts(export, export_to = "policy/")
)]
pub struct RevokeWorkspaceTrustInput {
    pub workspace_key: String,
    pub target: RevokeTrustTargetDto,
}
