//! `file_edit` 内置工具：精确局部替换文本内容（目标文件上限 2 MiB，拒绝二进制与非 UTF-8，
//! 未命中或多处命中未开启 `replace_all` 时不写磁盘，写回前二次核对路径安全）。

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;

use agent_core::{
    BoxFuture, CancelToken, CoreError, FileSnapshotPreState, PathArgAccess, PathArgSpec,
    SessionAlwaysScope, Tool, ToolCallContext, ToolDefinition, ToolOutput, ToolPolicyMetadata,
};
use serde_json::json;
use workspace_sandbox::SandboxError;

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
    pub fn new(config: FsSandboxConfig) -> Result<Self, SandboxError> {
        Ok(Self {
            sandbox: Arc::new(FsSandbox::new(config)?),
        })
    }

    pub(crate) fn from_sandbox(sandbox: Arc<FsSandbox>) -> Self {
        Self { sandbox }
    }

    /// 返回 `file_edit` 的声明式审批策略元数据。
    #[must_use]
    pub fn policy_metadata_spec() -> ToolPolicyMetadata {
        ToolPolicyMetadata::declared(
            vec![PathArgSpec::required("path", PathArgAccess::Write)],
            Vec::new(),
            SessionAlwaysScope::WorkspacePath,
        )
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
    let raw_bytes = match read_bounded_edit_bytes(&mut file, &target.path, meta.len(), cancel)? {
        BoundedReadOutcome::Bytes(bytes) => bytes,
        BoundedReadOutcome::ErrorOutput(out) => return Ok(out),
    };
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
    drop(out_file);

    if sandbox.has_snapshot_recorder() {
        sandbox.record_snapshot(
            &target,
            FileSnapshotPreState::Bytes(original.into_bytes()),
            Vec::new(),
        )?;
    }

    Ok(ok_text(format!(
        "已在 {} 中替换 {replaced_count} 处匹配（共 {} 字节）",
        target.path.display(),
        updated.len()
    )))
}

enum BoundedReadOutcome {
    Bytes(Vec<u8>),
    ErrorOutput(ToolOutput),
}

fn read_bounded_edit_bytes<R: Read>(
    reader: &mut R,
    display_path: &Path,
    hint_len: u64,
    cancel: &CancelToken,
) -> Result<BoundedReadOutcome, CoreError> {
    let mut raw_bytes = Vec::with_capacity(
        usize::try_from(hint_len)
            .unwrap_or(0)
            .min(MAX_EDIT_FILE_BYTES),
    );
    let mut chunk = [0u8; EDIT_READ_CHUNK_BYTES];
    loop {
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        let n = match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) => {
                return Ok(BoundedReadOutcome::ErrorOutput(err_text(format!(
                    "读取文件 `{}` 失败: {err}",
                    display_path.display()
                ))));
            }
        };
        if raw_bytes.len().saturating_add(n) > MAX_EDIT_FILE_BYTES {
            return Ok(BoundedReadOutcome::ErrorOutput(err_text(format!(
                "目标文件实际内容超过 2 MiB（{} 字节）上限，已拒绝编辑",
                MAX_EDIT_FILE_BYTES
            ))));
        }
        raw_bytes.extend_from_slice(&chunk[..n]);
    }
    Ok(BoundedReadOutcome::Bytes(raw_bytes))
}

#[cfg(test)]
mod tests {
    use std::io::{self, Read};
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use agent_core::{CancelSource, CancelToken, CoreError};

    use super::{
        BoundedReadOutcome, EDIT_READ_CHUNK_BYTES, MAX_EDIT_FILE_BYTES, read_bounded_edit_bytes,
    };

    struct CancellingEditReader {
        total_chunks: usize,
        cancel_after_chunk: Option<usize>,
        chunks_read: Arc<AtomicUsize>,
        cancel_source: CancelSource,
    }

    impl Read for CancellingEditReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let current = self.chunks_read.fetch_add(1, Ordering::SeqCst) + 1;
            if current > self.total_chunks {
                return Ok(0);
            }
            let n = buf.len().min(EDIT_READ_CHUNK_BYTES);
            buf[..n].fill(b'x');
            if self.cancel_after_chunk == Some(current) {
                self.cancel_source.cancel();
            }
            Ok(n)
        }
    }

    #[test]
    fn read_bounded_edit_bytes_cancels_mid_loop_after_first_chunk() {
        let cancel_source = CancelSource::new();
        let chunks_read = Arc::new(AtomicUsize::new(0));
        let mut reader = CancellingEditReader {
            total_chunks: 10,
            cancel_after_chunk: Some(1),
            chunks_read: Arc::clone(&chunks_read),
            cancel_source: cancel_source.clone(),
        };

        let result = read_bounded_edit_bytes(
            &mut reader,
            Path::new("edit_large.txt"),
            0,
            &cancel_source.token(),
        );
        assert!(matches!(result, Err(CoreError::Cancelled)));
        let observed = chunks_read.load(Ordering::SeqCst);
        assert_eq!(
            observed, 1,
            "首块触发取消后 file_edit 读取循环必须立即中断，不得继续读完"
        );
        assert!(observed < 10);
    }

    #[test]
    fn read_bounded_edit_bytes_rejects_growing_stream_over_2mib_without_unbounded_read() {
        let chunks_read = Arc::new(AtomicUsize::new(0));
        let chunks_needed_for_2mib = MAX_EDIT_FILE_BYTES / EDIT_READ_CHUNK_BYTES;
        let mut reader = CancellingEditReader {
            total_chunks: chunks_needed_for_2mib + 50,
            cancel_after_chunk: None,
            chunks_read: Arc::clone(&chunks_read),
            cancel_source: CancelSource::new(),
        };

        let outcome = read_bounded_edit_bytes(
            &mut reader,
            Path::new("growing.txt"),
            0,
            &CancelToken::default(),
        )
        .expect("超限应返回业务 ErrorOutput 而非 CoreError");
        match outcome {
            BoundedReadOutcome::ErrorOutput(out) => assert!(out.is_error),
            BoundedReadOutcome::Bytes(_) => panic!("超过 2 MiB 的流不得放行"),
        }
        assert_eq!(
            chunks_read.load(Ordering::SeqCst),
            chunks_needed_for_2mib + 1,
            "超过 2 MiB 当块必须立刻停止读取"
        );
    }
}
