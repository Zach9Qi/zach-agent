#![forbid(unsafe_code)]
//! 受工作区沙箱与审批策略约束的内置文件工具集（见 ADR-0012 第 1 节与 T-027 规格）。
//!
//! 导出 `file_read`、`file_write`、`file_edit`、`file_list` 四个 `agent_core::Tool` 实现与
//! 统一装配入口 [`builtin_fs_tools`]。

mod edit;
mod helpers;
mod list;
mod read;
mod restore;
mod sandbox;
mod write;

use std::sync::Arc;

use agent_core::{Tool, ToolPolicyMetadata};
pub use workspace_sandbox::SandboxError;

pub use crate::edit::FileEditTool;
pub use crate::list::FileListTool;
pub use crate::read::FileReadTool;
pub use crate::restore::{
    RestoreBatch, RestoreConfig, RestoreExecutionSummary, RestoreFilePlan, execute_restore,
    execute_restore_batches, preflight_restore,
};
pub use crate::sandbox::{FsSandboxConfig, OutsidePolicy};
pub use crate::write::FileWriteTool;

use crate::sandbox::FsSandbox;

/// `file_read` 工具名称。
pub const TOOL_FILE_READ: &str = "file_read";
/// `file_write` 工具名称。
pub const TOOL_FILE_WRITE: &str = "file_write";
/// `file_edit` 工具名称。
pub const TOOL_FILE_EDIT: &str = "file_edit";
/// `file_list` 工具名称。
pub const TOOL_FILE_LIST: &str = "file_list";

/// `file_read` 最终返回文本总字节上限（含行号前缀与截断提示，64 KiB）。
pub const MAX_READ_OUTPUT_BYTES: usize = 65_536;
/// `file_read` 默认读取行数。
pub const DEFAULT_READ_LIMIT: usize = 200;
/// `file_read` 单次最多读取行数。
pub const MAX_READ_LIMIT: usize = 1_000;
/// `file_write` 写入内容上限（2 MiB）。
pub const MAX_WRITE_BYTES: usize = 2 * 1024 * 1024;
/// `file_edit` 目标文件大小上限（2 MiB）。
pub const MAX_EDIT_FILE_BYTES: usize = 2 * 1024 * 1024;
/// `file_list` 默认递归深度。
pub const DEFAULT_LIST_MAX_DEPTH: usize = 2;
/// `file_list` 最大递归深度。
pub const MAX_LIST_DEPTH: usize = 5;
/// `file_list` 默认返回条目上限。
pub const DEFAULT_LIST_LIMIT: usize = 200;
/// `file_list` 最大返回条目上限。
pub const MAX_LIST_LIMIT: usize = 500;

/// 返回全部 4 个内置文件工具的 `(工具名, 声明式策略元数据)` 清单（与 `Tool::policy_metadata` 单源同步）。
#[must_use]
pub fn builtin_fs_tool_metadata() -> Vec<(&'static str, ToolPolicyMetadata)> {
    vec![
        (TOOL_FILE_READ, FileReadTool::policy_metadata_spec()),
        (TOOL_FILE_WRITE, FileWriteTool::policy_metadata_spec()),
        (TOOL_FILE_EDIT, FileEditTool::policy_metadata_spec()),
        (TOOL_FILE_LIST, FileListTool::policy_metadata_spec()),
    ]
}

/// 校验配置并构造全部 4 个内置文件沙箱工具（共享同一份规范化路径边界校验器）。
///
/// # Errors
/// 当 `workspace_root` 或任意 `extra_allowed_roots` 不存在、不是目录或无法规范化时返回 [`SandboxError`]。
pub fn builtin_fs_tools(config: FsSandboxConfig) -> Result<Vec<Arc<dyn Tool>>, SandboxError> {
    let sandbox = Arc::new(FsSandbox::new(config)?);
    Ok(vec![
        Arc::new(FileReadTool::from_sandbox(Arc::clone(&sandbox))),
        Arc::new(FileWriteTool::from_sandbox(Arc::clone(&sandbox))),
        Arc::new(FileEditTool::from_sandbox(Arc::clone(&sandbox))),
        Arc::new(FileListTool::from_sandbox(sandbox)),
    ])
}

#[cfg(test)]
mod tests;
