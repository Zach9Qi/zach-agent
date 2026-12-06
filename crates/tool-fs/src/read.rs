//! `file_read` 内置工具：有界分块流式读取文本文件，拒绝目录与二进制/非 UTF-8 文件，
//! 严格保证含行号前缀与截断提示的最终输出 ≤ 65536 字节（64 KiB）。

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use agent_core::{
    BoxFuture, CancelToken, CoreError, PathArgAccess, PathArgSpec, SessionAlwaysScope, Tool,
    ToolCallContext, ToolDefinition, ToolOutput, ToolPolicyMetadata,
};
use serde_json::json;
use workspace_sandbox::SandboxError;

use crate::sandbox::{
    FsSandbox, FsSandboxConfig, err_text, ok_text, optional_positive_usize, parse_object,
    required_string, run_blocking_cancellable,
};
use crate::{DEFAULT_READ_LIMIT, MAX_READ_LIMIT, MAX_READ_OUTPUT_BYTES, TOOL_FILE_READ};

/// 流式分块读取使用的固定缓冲大小（8 KiB），杜绝无界 `BufRead::read_line` 导致的超长单行 OOM。
const READ_CHUNK_BYTES: usize = 8 * 1024;
/// UTF-8 单字符最长为 4 字节，保留最多 3 字节跨块残片空间。
const UTF8_MAX_CARRY_BYTES: usize = 4;

/// 读取工作区文本文件的内置工具。
#[derive(Debug, Clone)]
pub struct FileReadTool {
    sandbox: Arc<FsSandbox>,
}

impl FileReadTool {
    /// 以独立配置构造 `file_read` 工具实例。
    pub fn new(config: FsSandboxConfig) -> Result<Self, SandboxError> {
        Ok(Self {
            sandbox: Arc::new(FsSandbox::new(config)?),
        })
    }

    pub(crate) fn from_sandbox(sandbox: Arc<FsSandbox>) -> Self {
        Self { sandbox }
    }

    /// 返回 `file_read` 的声明式审批策略元数据。
    #[must_use]
    pub fn policy_metadata_spec() -> ToolPolicyMetadata {
        ToolPolicyMetadata::declared(
            vec![PathArgSpec::required("path", PathArgAccess::Read)],
            Vec::new(),
            SessionAlwaysScope::WorkspacePath,
        )
    }
}

impl Tool for FileReadTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: TOOL_FILE_READ.to_owned(),
            description: "按行号范围读取工作区内的 UTF-8 文本文件（返回带行号内容，自动拦截目录与二进制文件，单次输出上限 64 KiB）".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "相对于工作区根目录的文件路径或工作区内绝对路径"
                    },
                    "offset": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "起始行号（从 1 开始，默认 1）"
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MAX_READ_LIMIT,
                        "description": "最多读取行数（默认 200，上限 1000）"
                    }
                },
                "required": ["path"]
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

            let (raw_path, offset, limit) = match parse_read_args(&call.arguments) {
                Ok(parsed) => parsed,
                Err(msg) => return Ok(err_text(msg)),
            };

            run_blocking_cancellable(cancel, move |token| {
                execute_read_sync(&sandbox, &raw_path, offset, limit, &token)
            })
            .await
        })
    }
}

fn parse_read_args(args: &serde_json::Value) -> Result<(String, usize, usize), String> {
    let obj = parse_object(args)?;
    let path = required_string(obj, "path")?.to_owned();
    let offset = optional_positive_usize(obj, "offset", 1)?;
    let raw_limit = optional_positive_usize(obj, "limit", DEFAULT_READ_LIMIT)?;
    let limit = raw_limit.min(MAX_READ_LIMIT);
    Ok((path, offset, limit))
}

fn execute_read_sync(
    sandbox: &FsSandbox,
    raw_path: &str,
    offset: usize,
    limit: usize,
    cancel: &CancelToken,
) -> Result<ToolOutput, CoreError> {
    if cancel.is_cancelled() {
        return Err(CoreError::Cancelled);
    }

    let target = match sandbox.resolve_path(raw_path) {
        Ok(t) => t,
        Err(reason) => return Ok(err_text(reason)),
    };

    let (canon, _meta) = match sandbox.verify_existing_file(&target) {
        Ok(ok) => ok,
        Err(reason) => return Ok(err_text(reason)),
    };

    let mut file = match File::open(&canon) {
        Ok(f) => f,
        Err(err) => {
            return Ok(err_text(format!(
                "无法打开文件 `{}`: {err}",
                target.path.display()
            )));
        }
    };

    read_stream_chunks(&mut file, &target.path, offset, limit, cancel)
}

fn read_stream_chunks<R: Read>(
    reader: &mut R,
    display_path: &Path,
    offset: usize,
    limit: usize,
    cancel: &CancelToken,
) -> Result<ToolOutput, CoreError> {
    let mut buf = vec![0u8; READ_CHUNK_BYTES + UTF8_MAX_CARRY_BYTES];
    let mut carry_len = 0usize;
    let mut scanner = StreamLineScanner::new(offset, limit);

    loop {
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }

        let read_end = carry_len + READ_CHUNK_BYTES;
        let bytes_read = match reader.read(&mut buf[carry_len..read_end]) {
            Ok(n) => n,
            Err(err) => {
                return Ok(err_text(format!(
                    "读取文件 `{}` 失败: {err}",
                    display_path.display()
                )));
            }
        };

        if bytes_read == 0 {
            if carry_len > 0 {
                return Ok(err_text(format!(
                    "文件 `{}` 包含不完整的 UTF-8 字节序列，已拒绝按文本读取",
                    display_path.display()
                )));
            }
            break;
        }

        let total = carry_len + bytes_read;
        let slice = &buf[..total];

        if slice.contains(&0) {
            return Ok(err_text(format!(
                "文件 `{}` 包含空字节 (\\0)，判定为二进制文件并拒绝读取",
                display_path.display()
            )));
        }

        match std::str::from_utf8(slice) {
            Ok(valid_text) => {
                scanner.feed_text(valid_text);
                carry_len = 0;
            }
            Err(utf8_err) => {
                if utf8_err.error_len().is_some() {
                    return Ok(err_text(format!(
                        "文件 `{}` 不是有效的 UTF-8 文本文件，已拒绝读取",
                        display_path.display()
                    )));
                }
                // 仅当末尾 1..=3 字节是被分块截断的多字节 UTF-8 前缀时保留到下一块拼接
                let valid_up_to = utf8_err.valid_up_to();
                if valid_up_to > 0 {
                    let valid_prefix = std::str::from_utf8(&slice[..valid_up_to]).map_err(|e| {
                        CoreError::Internal {
                            message: format!("UTF-8 前缀内部不变量破坏: {e}"),
                        }
                    })?;
                    scanner.feed_text(valid_prefix);
                }
                let rem = total - valid_up_to;
                if rem > UTF8_MAX_CARRY_BYTES {
                    return Ok(err_text(format!(
                        "文件 `{}` 包含非法 UTF-8 字节序列，已拒绝读取",
                        display_path.display()
                    )));
                }
                buf.copy_within(valid_up_to..total, 0);
                carry_len = rem;
            }
        }
    }

    if cancel.is_cancelled() {
        return Err(CoreError::Cancelled);
    }

    Ok(ok_text(scanner.finish()))
}

/// 有界内存流式行扫描器：单块处理任意长度行，总输出严格不超过 `MAX_READ_OUTPUT_BYTES`。
struct StreamLineScanner {
    offset: usize,
    limit: usize,
    total_lines: usize,
    at_line_start: bool,
    pending_cr: bool,
    output: String,
    first_shown_line: Option<usize>,
    last_shown_line: Option<usize>,
    byte_truncated: bool,
}

impl StreamLineScanner {
    fn new(offset: usize, limit: usize) -> Self {
        Self {
            offset,
            limit,
            total_lines: 0,
            at_line_start: true,
            pending_cr: false,
            output: String::new(),
            first_shown_line: None,
            last_shown_line: None,
            byte_truncated: false,
        }
    }

    fn in_window(&self) -> bool {
        self.total_lines >= self.offset && self.total_lines < self.offset.saturating_add(self.limit)
    }

    fn ensure_line_started(&mut self) {
        if !self.at_line_start {
            return;
        }
        self.total_lines = self.total_lines.saturating_add(1);
        self.at_line_start = false;

        if !self.in_window() || self.byte_truncated {
            return;
        }

        let prefix = format!("{}| ", self.total_lines);
        let sep_len = usize::from(self.first_shown_line.is_some());
        if self.output.len().saturating_add(sep_len + prefix.len()) <= MAX_READ_OUTPUT_BYTES {
            if self.first_shown_line.is_some() {
                self.output.push('\n');
            } else {
                self.first_shown_line = Some(self.total_lines);
            }
            self.output.push_str(&prefix);
            self.last_shown_line = Some(self.total_lines);
        } else {
            self.byte_truncated = true;
        }
    }

    fn append_content(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.ensure_line_started();
        if !self.in_window() || self.byte_truncated {
            return;
        }

        let remaining = MAX_READ_OUTPUT_BYTES.saturating_sub(self.output.len());
        if text.len() <= remaining {
            self.output.push_str(text);
        } else {
            let cut = text.floor_char_boundary(remaining);
            self.output.push_str(&text[..cut]);
            self.byte_truncated = true;
        }
    }

    fn feed_text(&mut self, mut text: &str) {
        while !text.is_empty() {
            if self.pending_cr {
                self.pending_cr = false;
                if let Some(rest) = text.strip_prefix('\n') {
                    self.at_line_start = true;
                    text = rest;
                    continue;
                }
                self.append_content("\r");
            }

            if let Some(nl_idx) = text.find('\n') {
                let segment = &text[..nl_idx];
                let line_part = segment.strip_suffix('\r').unwrap_or(segment);
                self.ensure_line_started();
                self.append_content(line_part);
                self.at_line_start = true;
                text = &text[nl_idx + 1..];
            } else if let Some(before_cr) = text.strip_suffix('\r') {
                self.ensure_line_started();
                self.append_content(before_cr);
                self.pending_cr = true;
                break;
            } else {
                self.append_content(text);
                break;
            }
        }
    }

    fn finish(mut self) -> String {
        if self.pending_cr {
            self.pending_cr = false;
            self.append_content("\r");
        }

        if self.total_lines == 0 {
            return String::new();
        }
        if self.offset > self.total_lines {
            return format!(
                "[偏移超出范围：共 {} 行，请求起始行 {}]",
                self.total_lines, self.offset
            );
        }

        let first = self.first_shown_line.unwrap_or(self.offset);
        let mut last = self.last_shown_line.unwrap_or(first);
        let truncated = self.byte_truncated || last < self.total_lines;

        if truncated {
            let format_notice = |total: usize, a: usize, b: usize| {
                format!(
                    "\n[已截断：共 {total} 行，当前展示第 {a}-{b} 行；可使用 offset/limit 继续读取]"
                )
            };
            let mut notice = format_notice(self.total_lines, first, last);
            if self.output.len().saturating_add(notice.len()) > MAX_READ_OUTPUT_BYTES {
                let budget = MAX_READ_OUTPUT_BYTES.saturating_sub(notice.len());
                let cut = self.output.floor_char_boundary(budget);
                self.output.truncate(cut);
                while self.output.ends_with('\n') {
                    self.output.pop();
                }
                // 若截断落在末行行号前缀中间（不含 `| `），回退到上一行末尾保持输出可读
                if let Some(last_nl) = self.output.rfind('\n') {
                    let tail = &self.output[last_nl + 1..];
                    if !tail.contains("| ") {
                        self.output.truncate(last_nl);
                    }
                }
                let shown_lines = if self.output.is_empty() {
                    0
                } else {
                    1 + self.output.bytes().filter(|&b| b == b'\n').count()
                };
                last = if shown_lines == 0 {
                    first
                } else {
                    first.saturating_add(shown_lines - 1)
                };
                notice = format_notice(self.total_lines, first, last);
                if self.output.len().saturating_add(notice.len()) > MAX_READ_OUTPUT_BYTES {
                    let final_budget = MAX_READ_OUTPUT_BYTES.saturating_sub(notice.len());
                    let final_cut = self.output.floor_char_boundary(final_budget);
                    self.output.truncate(final_cut);
                }
            }
            self.output.push_str(&notice);
        }

        self.output
    }
}

#[cfg(test)]
mod tests {
    use std::io::{self, Read};
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use agent_core::{CancelSource, CoreError};

    use super::{READ_CHUNK_BYTES, read_stream_chunks};

    struct CancellingChunkReader {
        total_chunks: usize,
        cancel_after_chunk: usize,
        chunks_read: Arc<AtomicUsize>,
        cancel_source: CancelSource,
    }

    impl Read for CancellingChunkReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let current = self.chunks_read.fetch_add(1, Ordering::SeqCst) + 1;
            if current > self.total_chunks {
                return Ok(0);
            }
            let n = buf.len().min(READ_CHUNK_BYTES);
            buf[..n].fill(b'a');
            if n > 0 {
                buf[n - 1] = b'\n';
            }
            if current == self.cancel_after_chunk {
                self.cancel_source.cancel();
            }
            Ok(n)
        }
    }

    #[test]
    fn read_stream_chunks_cancels_mid_loop_after_first_chunk() {
        let cancel_source = CancelSource::new();
        let chunks_read = Arc::new(AtomicUsize::new(0));
        let mut reader = CancellingChunkReader {
            total_chunks: 10,
            cancel_after_chunk: 1,
            chunks_read: Arc::clone(&chunks_read),
            cancel_source: cancel_source.clone(),
        };

        let result = read_stream_chunks(
            &mut reader,
            Path::new("stream_large.txt"),
            1,
            200,
            &cancel_source.token(),
        );
        assert_eq!(result, Err(CoreError::Cancelled));
        let observed = chunks_read.load(Ordering::SeqCst);
        assert_eq!(
            observed, 1,
            "首块触发取消后循环必须立即中断，不得继续读取剩余数据块"
        );
        assert!(observed < 10);
    }
}
