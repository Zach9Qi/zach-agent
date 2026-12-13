#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]
//! `approval-policy`：6 步线性审批策略引擎（路径沙箱委托 `workspace-sandbox`，命令基线与安全前缀委托 `command-guard`）。

pub mod engine;
pub mod model;

pub use command_guard::{
    HighRiskBaselineReport, HighRiskCategory, HighRiskMatch, ShellSyntax,
    extract_safe_command_prefix, has_unquoted_redirection_or_wildcard_for,
    inspect_command_high_risk_baseline, is_builtin_read_only_command,
    matches_remembered_command_prefix,
};
pub use engine::ApprovalPolicyEngine;
pub use model::{NoopTrustLookup, PolicyConfig, PolicyError, TrustLookup};
pub use workspace_sandbox::{
    PathCheckOutcome, PathViolation, SandboxError, WindowsLexicalOutcome, WorkspacePathValidator,
    apply_denied_path_patterns, extract_external_directory_target, find_denied_path_pattern,
    is_absolute_path_pattern, is_forbidden_remember_directory, is_path_within_directory,
    is_unanchored_glob_pattern, matcher, matches_inside_path_pattern, matches_outside_path_pattern,
    path, path_glob_match, path_glob_match_unanchored, strip_display_path,
    strip_windows_verbatim_drive_prefix, validate_path_without_workspace,
    validate_windows_path_lexical, wildcard_match,
};
