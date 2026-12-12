#![forbid(unsafe_code)]
//! 内置工作区文件系统工具（`read` / `write` / `edit` / `grep` / `find`）。
//! 提供基于 `workspace-sandbox` 的路径边界校验、符号链接阻断与禁用路径硬拦截。

use std::sync::Arc;

use agent_core::{PathArgAccess, PathArgSpec, SessionAlwaysScope, Tool, ToolPolicyMetadata};

mod atomic_write;
mod diff;
mod edit;
mod find;
mod grep;
mod helpers;
mod read;
mod restore;
mod sandbox;
mod walk;
mod write;

pub use workspace_sandbox::SandboxError;

pub use crate::edit::{EditTool, MAX_EDIT_FILE_BYTES, MAX_EDIT_MODEL_DIFF_BYTES};
pub use crate::find::{
    DEFAULT_FIND_DEPTH, DEFAULT_FIND_LIMIT, FindTool, MAX_FIND_DEPTH, MAX_FIND_LIMIT,
};
pub use crate::grep::{
    DEFAULT_GREP_LIMIT, GREP_MAX_LINE_CHARS, GrepTool, MAX_GREP_CONTEXT, MAX_GREP_LIMIT,
};
pub use crate::read::{
    DEFAULT_READ_MAX_BYTES, DEFAULT_READ_MAX_LINES, DEFAULT_READ_MAX_TOKENS, MAX_IMAGE_FILE_BYTES,
    READ_MAX_LINE_CHARS, ReadTool,
};
pub use crate::restore::{
    RestoreBatch, RestoreConfig, RestoreExecutionSummary, RestoreFilePlan, execute_restore,
    execute_restore_batches, preflight_restore,
};
pub use crate::sandbox::{FsSandboxConfig, OutsidePolicy};
pub use crate::write::{
    MAX_SNAPSHOT_FILE_BYTES, MAX_WRITE_CONTENT_BYTES, MAX_WRITE_DIFF_BYTES, WriteTool,
};

/// `read` 工具名称。
pub const TOOL_READ: &str = "read";
/// `write` 工具名称。
pub const TOOL_WRITE: &str = "write";
/// `edit` 工具名称。
pub const TOOL_EDIT: &str = "edit";
/// `grep` 工具名称。
pub const TOOL_GREP: &str = "grep";
/// `find` 工具名称。
pub const TOOL_FIND: &str = "find";

/// 返回内置文件工具的静态审批策略元数据（供运行期独立契约校验复用）。
#[must_use]
pub fn builtin_fs_tool_metadata() -> Vec<(&'static str, ToolPolicyMetadata)> {
    vec![
        (
            TOOL_READ,
            ToolPolicyMetadata::declared(
                vec![PathArgSpec::required("path", PathArgAccess::Read)],
                Vec::new(),
                SessionAlwaysScope::WorkspacePath,
            ),
        ),
        (
            TOOL_WRITE,
            ToolPolicyMetadata::declared(
                vec![PathArgSpec::required("path", PathArgAccess::Write)],
                Vec::new(),
                SessionAlwaysScope::WorkspacePath,
            ),
        ),
        (
            TOOL_EDIT,
            ToolPolicyMetadata::declared(
                vec![PathArgSpec::required("path", PathArgAccess::Write)],
                Vec::new(),
                SessionAlwaysScope::WorkspacePath,
            ),
        ),
        (
            TOOL_GREP,
            ToolPolicyMetadata::declared(
                vec![PathArgSpec::optional_with_default(
                    "path",
                    PathArgAccess::Read,
                    ".",
                )],
                Vec::new(),
                SessionAlwaysScope::WorkspacePath,
            ),
        ),
        (
            TOOL_FIND,
            ToolPolicyMetadata::declared(
                vec![PathArgSpec::optional_with_default(
                    "path",
                    PathArgAccess::Read,
                    ".",
                )],
                Vec::new(),
                SessionAlwaysScope::WorkspacePath,
            ),
        ),
    ]
}

/// 一次性构造 5 个内置文件工具实例（共享同一 `FsSandbox` 实例）。
pub fn builtin_fs_tools(config: FsSandboxConfig) -> Result<Vec<Arc<dyn Tool>>, SandboxError> {
    let sandbox = Arc::new(crate::sandbox::FsSandbox::new(config)?);
    Ok(vec![
        Arc::new(ReadTool::with_sandbox(Arc::clone(&sandbox))),
        Arc::new(WriteTool::with_sandbox(Arc::clone(&sandbox))),
        Arc::new(EditTool::with_sandbox(Arc::clone(&sandbox))),
        Arc::new(GrepTool::with_sandbox(Arc::clone(&sandbox))),
        Arc::new(FindTool::with_sandbox(sandbox)),
    ])
}

#[cfg(test)]
mod tests;
