//! `approval-policy`：审批策略引擎、跨平台工作区路径边界校验器与高危命令拦截基线。
//!
//! 实现 [ADR-0009](../../docs/architecture/adr/0009-approval-policy-and-workspace-boundary.md)
//! 冻结的安全契约：
//! - 规则裁决优先级严格遵循 `deny > ask > allow`，无命中时失败安全回退 `ask (Medium)`；
//! - 跨 Windows / Unix 的工作区路径边界校验，封堵 `..` 穿越、符号链接逃逸、悬空软链接、
//!   不存在目标的经软链接逃逸、驱动器相对路径、UNC 网络路径与设备命名空间路径；
//! - 内置高危命令默认 `Deny` 基线与引号/转义感知的两级复合命令拆解；
//! - 实现 `agent_core::Hook::before_tool` 无状态接入 `AgentRuntime`，同时导出同步领域判定 API。

pub mod command;
pub mod engine;
pub mod matcher;
pub mod model;
pub mod path;

pub use command::{
    CommandAnalysis, CommandAnalyzer, CommandParseIssue, CommandStatement, HighRiskCategory,
    HighRiskMatch, SimpleCommand,
};
pub use engine::ApprovalPolicyEngine;
pub use matcher::{
    is_absolute_path_pattern, is_unanchored_glob_pattern, path_glob_match,
    path_glob_match_unanchored, wildcard_match,
};
pub use model::{
    CommandToolSpec, DEFAULT_COMMAND_ARG_KEYS, DEFAULT_PATH_ARG_KEYS, PathArgCheck, PathToolSpec,
    PolicyConfig, PolicyEffect, PolicyError, PolicyEvaluation, PolicyRule, RuleMatcher,
    WorkspaceBoundary,
};
pub use path::{
    PathCheckOutcome, PathViolation, WindowsLexicalOutcome, WorkspacePathValidator,
    strip_windows_verbatim_drive_prefix, validate_windows_path_lexical,
};
