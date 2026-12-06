//! `approval-policy`：审批策略引擎（路径沙箱委托 `workspace-sandbox`，命令词法与高危基线委托 `command-guard`）。
//!
//! 实现 [ADR-0009](../../docs/architecture/adr/0009-approval-policy-and-workspace-boundary.md) 与
//! [ADR-0020](../../docs/architecture/adr/0020-architecture-boundaries-and-primitives-extraction.md) 冻结的安全契约：
//! - 规则裁决优先级严格遵循 `deny > ask > allow`，无命中时失败安全回退 `ask (Medium)`；
//! - 跨 Windows / Unix 的工作区路径边界校验与通配匹配复用 `workspace-sandbox`；
//! - 复合命令两级拆解、高危基线拦截与安全前缀白名单复用 `command-guard`；
//! - 支持从 `agent_core::Tool::policy_metadata()` 注册声明式策略规格，未声明工具 fail-closed 回退默认参数键检查；
//! - 实现 `agent_core::Hook::before_tool` 无状态接入 `AgentRuntime`，同时导出同步领域判定 API。

pub mod engine;
pub mod model;

pub use command_guard::{
    CommandAnalysis, CommandAnalyzer, CommandParseIssue, CommandStatement, HighRiskCategory,
    HighRiskMatch, SafeCommandPrefix, SimpleCommand, classify_safe_command_prefix,
    classify_safe_command_prefix_for, has_unquoted_redirection_or_wildcard,
    has_unquoted_redirection_or_wildcard_for,
};
pub use engine::ApprovalPolicyEngine;
pub use model::{
    CommandToolSpec, DEFAULT_COMMAND_ARG_KEYS, DEFAULT_PATH_ARG_KEYS, PathArgCheck, PathToolSpec,
    PolicyConfig, PolicyEffect, PolicyError, PolicyEvaluation, PolicyRule, RuleMatcher,
    WorkspaceBoundary,
};
pub use workspace_sandbox::{
    PathCheckOutcome, PathViolation, SandboxError, WindowsLexicalOutcome, WorkspacePathValidator,
    apply_denied_path_patterns, find_denied_path_pattern, is_absolute_path_pattern,
    is_unanchored_glob_pattern, matcher, matches_inside_path_pattern, matches_outside_path_pattern,
    path, path_glob_match, path_glob_match_unanchored, strip_display_path,
    strip_windows_verbatim_drive_prefix, validate_windows_path_lexical, wildcard_match,
};
