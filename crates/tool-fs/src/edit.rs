//! `file_edit` 内置工具：精确局部替换文本内容（目标文件上限 2 MiB，拒绝二进制与非 UTF-8，
//! 未命中或多处命中未开启 `replace_all` 时不写磁盘，写回前二次核对路径安全）。

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::sync::Arc;

use agent_core::{
    BoxFuture, CancelToken, CoreError, Tool, ToolCallContext, ToolDefinition, ToolOutput,
};
use approval_policy::PolicyError;
use serde_json::json;

use crate::sandbox::{
    FsSandbox, FsSandboxConfig, err_text, ok_text, optional_bool, parse_object, required_string,
    run_blocking_cancellable,
};
use crate::{MAX_EDIT_FILE_BYTES, TOOL_FILE_EDIT};

const EDIT_READ_CHUNK_BYTES: usize = 8 * 1024;

/// 精确局部编辑工作区 UTF-8 文本文件的内置工具。
#[derive(Debug, Clone)]
pub struct FileEditTool {
    sandbox: Arc<FsSandbox>,
}

impl FileEditTool {
    /// 以独立配置构造 `file_edit` 工具实例。
    pub fn new(config: FsSandboxConfig) -> Result<Self, PolicyError> {
        Ok(Self {
            sandbox: Arc::new(FsSandbox::new(config)?),
        })
    }

    pub(crate) fn from_sandbox(sandbox: Arc<FsSandbox>) -> Self {
        Self { sandbox }
    }
}

impl Tool for FileEditTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: TOOL_FILE_EDIT.to_owned(),
            description: "在工作区 UTF-8 文本文件中按精确字符串局部替换内容（目标文件上限 2 MiB，默认仅允许唯一命中，避免误改）".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "相对于工作区根目录的文件路径或工作区内绝对路径"
                    },
                    "old_string": {
                        "type": "string",
                        "minLength": 1,
                        "description": "待替换的精确原始文本片段（不能为空）"
                    },
                    "new_string": {
                        "type": "string",
                        "description": "替换后的新文本片段"
                    },
                    "replace_all": {
                        "type": "boolean",
                        "description": "是否替换全部命中项（默认 false）"
                    }
                },
                "required": ["path", "old_string", "new_string"]
            }),
            strict: None,
        }
    }

    fn execute(
        &self,
        call: ToolCallContext,
        cancel: CancelToken,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
        let sandbox = Arc::clone(&self.sandbox);
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(CoreError::Cancelled);
            }

            let parsed = match parse_edit_args(&call.arguments) {
                Ok(p) => p,
                Err(msg) => return Ok(err_text(msg)),
            };

            run_blocking_cancellable(cancel, move |token| {
                execute_edit_sync(&sandbox, &parsed, &token)
            })
            .await
        })
    }
}

struct EditArgs {
    path: String,
    old_string: String,
    new_string: String,
    replace_all: bool,
}

fn parse_edit_args(args: &serde_json::Value) -> Result<EditArgs, String> {
    let obj = parse_object(args)?;
    let path = required_string(obj, "path")?.to_owned();
    let old_string = required_string(obj, "old_string")?.to_owned();
    if old_string.is_empty() {
        return Err("参数 `old_string` 不能为空字符串".to_owned());
    }
    let new_string = required_string(obj, "new_string")?.to_owned();
    let replace_all = optional_bool(obj, "replace_all", false)?;
    Ok(EditArgs {
        path,
        old_string,
        new_string,
        replace_all,
    })
}

fn execute_edit_sync(
    sandbox: &FsSandbox,
    args: &EditArgs,
    cancel: &CancelToken,
) -> Result<ToolOutput, CoreError> {
    if cancel.is_cancelled() {
        return Err(CoreError::Cancelled);
    }

    let target = match sandbox.resolve_path(&args.path) {
        Ok(t) => t,
        Err(reason) => return Ok(err_text(reason)),
    };

    let (canon, meta) = match sandbox.verify_existing_file(&target) {
        Ok(ok) => ok,
        Err(reason) => return Ok(err_text(reason)),
    };

    if meta.len() > MAX_EDIT_FILE_BYTES as u64 {
        return Ok(err_text(format!(
            "目标文件大小 {} 字节超过 2 MiB（{} 字节）上限，已拒绝编辑",
            meta.len(),
            MAX_EDIT_FILE_BYTES
        )));
    }

    let mut file = match File::open(&canon) {
        Ok(f) => f,
        Err(err) => {
            return Ok(err_text(format!(
                "无法打开目标文件 `{}`: {err}",
                target.path.display()
            )));
        }
    };

    // 读取阶段同样实施硬上限与取消检查，防止并发增长文件耗尽内存
    let mut raw_bytes = Vec::with_capacity(
        usize::try_from(meta.len())
            .unwrap_or(0)
            .min(MAX_EDIT_FILE_BYTES),
    );
    let mut chunk = [0u8; EDIT_READ_CHUNK_BYTES];
    loop {
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        let n = match file.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) => {
                return Ok(err_text(format!(
                    "读取文件 `{}` 失败: {err}",
                    target.path.display()
                )));
            }
        };
        if raw_bytes.len().saturating_add(n) > MAX_EDIT_FILE_BYTES {
            return Ok(err_text(format!(
                "目标文件实际内容超过 2 MiB（{} 字节）上限，已拒绝编辑",
                MAX_EDIT_FILE_BYTES
            )));
        }
        raw_bytes.extend_from_slice(&chunk[..n]);
    }
    drop(file);

    if raw_bytes.contains(&0) {
        return Ok(err_text(format!(
            "文件 `{}` 包含空字节 (\\0)，判定为二进制文件并拒绝编辑",
            target.path.display()
        )));
    }

    let original = match String::from_utf8(raw_bytes) {
        Ok(text) => text,
        Err(_) => {
            return Ok(err_text(format!(
                "文件 `{}` 不是有效的 UTF-8 文本文件，已拒绝编辑",
                target.path.display()
            )));
        }
    };

    let match_count = original.matches(&args.old_string).count();
    if match_count == 0 {
        return Ok(err_text(format!(
            "未在文件 `{}` 中找到指定的 old_string，未做任何修改",
            target.path.display()
        )));
    }
    if match_count > 1 && !args.replace_all {
        return Ok(err_text(format!(
            "old_string 在文件 `{}` 中匹配到 {match_count} 处，请提供更长上下文以唯一确定目标，或设置 replace_all: true",
            target.path.display()
        )));
    }

    let replaced_count = if args.replace_all { match_count } else { 1 };
    let removed_bytes = args.old_string.len().saturating_mul(replaced_count);
    let Some(added_bytes) = args.new_string.len().checked_mul(replaced_count) else {
        return Ok(err_text(format!(
            "编辑后文件内容将超过 2 MiB（{} 字节）上限，已拒绝编辑",
            MAX_EDIT_FILE_BYTES
        )));
    };
    let final_len = original
        .len()
        .saturating_sub(removed_bytes)
        .saturating_add(added_bytes);
    if final_len > MAX_EDIT_FILE_BYTES {
        return Ok(err_text(format!(
            "编辑后文件内容大小 {} 字节超过 2 MiB（{} 字节）上限，已拒绝编辑",
            final_len, MAX_EDIT_FILE_BYTES
        )));
    }

    let updated = if args.replace_all {
        original.replace(&args.old_string, &args.new_string)
    } else {
        original.replacen(&args.old_string, &args.new_string, 1)
    };

    if cancel.is_cancelled() {
        return Err(CoreError::Cancelled);
    }

    // 写回前二次核对路径安全，缩小读-改-写之间的 TOCTOU 窗口
    let final_path = match sandbox.verify_before_write(&target) {
        Ok(p) => p,
        Err(reason) => return Ok(err_text(reason)),
    };

    let mut out_file = match OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(&final_path)
    {
        Ok(f) => f,
        Err(err) => {
            return Ok(err_text(format!(
                "无法打开文件用于写回 `{}`: {err}",
                target.path.display()
            )));
        }
    };

    if let Err(err) = out_file
        .write_all(updated.as_bytes())
        .and_then(|()| out_file.flush())
    {
        return Ok(err_text(format!(
            "写回文件 `{}` 失败: {err}",
            target.path.display()
        )));
    }

    Ok(ok_text(format!(
        "已在 {} 中替换 {replaced_count} 处匹配（共 {} 字节）",
        target.path.display(),
        updated.len()
    )))
}
