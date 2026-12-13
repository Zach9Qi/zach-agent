#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]
//! `workspace-sandbox`：跨平台工作区路径边界校验、glob 通配匹配与禁用路径模式引擎（见 ADR-0009、ADR-0020）。
//!
//! 零 `agent-core`、`approval-policy`、数据库、异步运行时与桌面壳依赖，
//! 供策略引擎、文件沙箱工具、终端工具与桌面壳工作区绑定共同复用。

pub mod denied;
pub mod dir;
pub mod error;
pub mod matcher;
pub mod path;

pub use denied::{
    apply_denied_path_patterns, find_denied_path_pattern, matches_inside_path_pattern,
    matches_outside_path_pattern,
};
pub use dir::{
    SafeDirChainOutcome, ensure_safe_dir_chain_with_anchor, ensure_safe_directory,
    is_symlink_or_reparse_link,
};
pub use error::SandboxError;
pub use matcher::{
    is_absolute_path_pattern, is_unanchored_glob_pattern, path_glob_match,
    path_glob_match_unanchored, wildcard_match,
};
pub use path::{
    PathCheckOutcome, PathViolation, WindowsLexicalOutcome, WorkspacePathValidator,
    canonicalize_workspace_root, extract_external_directory_target,
    is_forbidden_remember_directory, is_path_within_directory, paths_equivalent, snapshot_path_key,
    strip_display_path, strip_windows_verbatim_drive_prefix, validate_path_without_workspace,
    validate_windows_path_lexical, workspace_roots_equivalent,
};
