//! `file_write` 内置工具：限制单次写入 ≤ 2 MiB，路径校验通过后按需创建父目录并写入 UTF-8 文件，
//! 写入前二次核对 `symlink_metadata`/`canonicalize` 缩小 TOCTOU 窗口。

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::sync::Arc;

use agent_core::{
    BoxFuture, CancelToken, CoreError, PathArgAccess, PathArgSpec, SessionAlwaysScope, Tool,
    ToolCallContext, ToolDefinition, ToolOutput, ToolPolicyMetadata,
};
use serde_json::json;
use workspace_sandbox::SandboxError;

use crate::sandbox::{
    FsSandbox, FsSandboxConfig, capture_file_pre_state, err_text, is_symlink_or_reparse_link,
    ok_text, parse_object, required_string, run_blocking_cancellable,
};
use crate::{MAX_WRITE_BYTES, TOOL_FILE_WRITE};

/// 写入或新建工作区 UTF-8 文本文件的内置工具。
#[derive(Debug, Clone)]
pub struct FileWriteTool {
    sandbox: Arc<FsSandbox>,
}

impl FileWriteTool {
    /// 以独立配置构造 `file_write` 工具实例。
    pub fn new(config: FsSandboxConfig) -> Result<Self, SandboxError> {
        Ok(Self {
            sandbox: Arc::new(FsSandbox::new(config)?),
        })
    }

    pub(crate) fn from_sandbox(sandbox: Arc<FsSandbox>) -> Self {
        Self { sandbox }
    }

    /// 返回 `file_write` 的声明式审批策略元数据。
    #[must_use]
    pub fn policy_metadata_spec() -> ToolPolicyMetadata {
        ToolPolicyMetadata::declared(
            vec![PathArgSpec::required("path", PathArgAccess::Write)],
            Vec::new(),
            SessionAlwaysScope::WorkspacePath,
        )
    }
}

impl Tool for FileWriteTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: TOOL_FILE_WRITE.to_owned(),
            description:
                "在工作区内创建或覆写 UTF-8 文本文件（单次写入上限 2 MiB，自动创建缺失父目录）"
                    .to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "相对于工作区根目录的文件路径或工作区内绝对路径"
                    },
                    "content": {
                        "type": "string",
                        "description": "要写入的完整 UTF-8 文本内容（上限 2 MiB）"
                    }
                },
                "required": ["path", "content"]
            }),
            strict: None,
        }
    }

    fn policy_metadata(&self) -> ToolPolicyMetadata {
        Self::policy_metadata_spec()
    }

    fn execute(
        &self,
        call: ToolCallContext,
        cancel: CancelToken,
        _progress: agent_core::ToolProgress,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
        let sandbox = Arc::clone(&self.sandbox);
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(CoreError::Cancelled);
            }

            let (raw_path, content) = match parse_write_args(&call.arguments) {
                Ok(parsed) => parsed,
                Err(msg) => return Ok(err_text(msg)),
            };

            if content.len() > MAX_WRITE_BYTES {
                return Ok(err_text(format!(
                    "写入内容大小 {} 字节超过 2 MiB（{} 字节）上限，已拒绝写入",
                    content.len(),
                    MAX_WRITE_BYTES
                )));
            }

            run_blocking_cancellable(cancel, move |token| {
                execute_write_sync(&sandbox, &raw_path, &content, &token)
            })
            .await
        })
    }
}

fn parse_write_args(args: &serde_json::Value) -> Result<(String, String), String> {
    let obj = parse_object(args)?;
    let path = required_string(obj, "path")?.to_owned();
    let content = required_string(obj, "content")?.to_owned();
    Ok((path, content))
}

fn execute_write_sync(
    sandbox: &FsSandbox,
    raw_path: &str,
    content: &str,
    cancel: &CancelToken,
) -> Result<ToolOutput, CoreError> {
    if cancel.is_cancelled() {
        return Err(CoreError::Cancelled);
    }

    let target = match sandbox.resolve_path(raw_path) {
        Ok(t) => t,
        Err(reason) => return Ok(err_text(reason)),
    };

    // 先检查已存在目标是否为目录或符号链接，避免在非法目标上执行后续操作
    match fs::symlink_metadata(&target.path) {
        Ok(meta) => {
            if is_symlink_or_reparse_link(&target.path, &meta) {
                return Ok(err_text(format!(
                    "目标路径是符号链接或目录联接，已拒绝写入: {}",
                    target.path.display()
                )));
            }
            if meta.is_dir() {
                return Ok(err_text(format!(
                    "目标路径是目录，无法作为文件写入: {}",
                    target.path.display()
                )));
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => {
            return Ok(err_text(format!(
                "无法读取目标路径元数据 `{}`: {err}",
                target.path.display()
            )));
        }
    }

    let created_parents = match sandbox.create_missing_parents_safely(&target) {
        Ok(parents) => parents,
        Err(reason) => return Ok(err_text(reason)),
    };

    if cancel.is_cancelled() {
        return Err(CoreError::Cancelled);
    }

    // 写入前二次核对父目录与目标文件规范路径，缩小 TOCTOU 窗口
    let final_path = match sandbox.verify_before_write(&target) {
        Ok(p) => p,
        Err(reason) => return Ok(err_text(reason)),
    };

    // 仅在装配快照记录器时于截断写盘前捕获原状（上限 2 MiB，超限记 Oversized）
    let pre_state = if sandbox.has_snapshot_recorder() {
        match capture_file_pre_state(&final_path, MAX_WRITE_BYTES, cancel)? {
            Ok(state) => Some(state),
            Err(reason) => return Ok(err_text(reason)),
        }
    } else {
        None
    };

    let mut file = match OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&final_path)
    {
        Ok(f) => f,
        Err(err) => {
            return Ok(err_text(format!(
                "无法打开文件用于写入 `{}`: {err}",
                target.path.display()
            )));
        }
    };

    if let Err(err) = file
        .write_all(content.as_bytes())
        .and_then(|()| file.flush())
    {
        return Ok(err_text(format!(
            "写入文件 `{}` 失败: {err}",
            target.path.display()
        )));
    }
    drop(file);

    if let Some(state) = pre_state {
        sandbox.record_snapshot(&target, state, created_parents)?;
    }

    Ok(ok_text(format!(
        "已写入 {} 字节到 {}",
        content.len(),
        target.path.display()
    )))
}
