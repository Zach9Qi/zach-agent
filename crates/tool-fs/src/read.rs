use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use agent_core::{
    CancelToken, CapturedLocalImage, CoreError, ExtractedPathArg, ImageFormat, PathAccessKind,
    Tool, ToolCallContext, ToolCapability, ToolDefinition, ToolImageRef, ToolOutput, ToolProgress,
    ToolResultContent, inspect_image_bytes, tokens_from_char_counts,
};
use serde_json::{Value, json};

use crate::helpers::{
    count_char_classes, display_rel_or_abs, err_text, extract_path_arg, ok_text,
    optional_positive_usize, parse_object, reject_unknown_keys, required_string,
    run_blocking_cancellable, truncate_single_line_chars,
};
use crate::sandbox::FsSandbox;
use crate::{FsSandboxConfig, SandboxError, TOOL_READ};

/// `read` 单次默认最大行数。
pub const DEFAULT_READ_MAX_LINES: usize = 2000;
/// `read` 单次文本返回最大字节上限（32 KiB）。
pub const DEFAULT_READ_MAX_BYTES: usize = 32 * 1024;
/// `read` 单次文本返回最大估算 Token 上限（与 `exec` 及 `micro_prune` 对齐）。
pub const DEFAULT_READ_MAX_TOKENS: u64 = 10_000;
/// 单行最大保留字符数，超出截断并提示省略字符数。
pub const READ_MAX_LINE_CHARS: usize = 2000;
/// 支持读取的图片最大字节数（5 MiB，唯一真相源见 `agent_core::MAX_IMAGE_FILE_BYTES`）。
pub use agent_core::MAX_IMAGE_FILE_BYTES;

const READ_CHUNK_BYTES: usize = 16 * 1024;

/// 读取工作区文本文件（带行号、分页与双上限）或常见图片（PNG/JPEG/WebP/GIF）。
pub struct ReadTool {
    sandbox: Arc<FsSandbox>,
}

impl std::fmt::Debug for ReadTool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReadTool").finish_non_exhaustive()
    }
}

impl ReadTool {
    pub fn new(config: FsSandboxConfig) -> Result<Self, SandboxError> {
        Ok(Self::with_sandbox(Arc::new(FsSandbox::new(config)?)))
    }

    #[must_use]
    pub(crate) fn with_sandbox(sandbox: Arc<FsSandbox>) -> Self {
        Self { sandbox }
    }
}

impl Tool for ReadTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: TOOL_READ.to_owned(),
            description: "Read a UTF-8 text file (line-numbered) or image (PNG/JPEG/WebP/GIF, <=5 MiB). Capped at 2000 lines / 32 KiB / 10k tokens.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "File path (workspace-relative or absolute)."
                    },
                    "offset": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "1-based start line (default 1)."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": DEFAULT_READ_MAX_LINES,
                        "description": "Max lines to read (default 2000)."
                    }
                },
                "required": ["path"],
                "additionalProperties": false
            }),
            strict: None,
        }
    }

    fn capability(&self) -> ToolCapability {
        ToolCapability::ReadOnly
    }

    fn extract_paths(&self, arguments: &Value) -> Vec<ExtractedPathArg> {
        extract_path_arg(arguments, PathAccessKind::Read)
    }

    fn execute(
        &self,
        call: ToolCallContext,
        cancel: CancelToken,
        _progress: ToolProgress,
    ) -> agent_core::BoxFuture<'_, Result<ToolOutput, CoreError>> {
        let sandbox = Arc::clone(&self.sandbox);
        Box::pin(async move {
            let obj = match parse_object(&call.arguments) {
                Ok(obj) => obj,
                Err(msg) => return Ok(err_text(msg)),
            };
            if let Err(msg) = reject_unknown_keys(obj, &["path", "offset", "limit"], TOOL_READ) {
                return Ok(err_text(msg));
            }
            let raw_path = match required_string(obj, "path") {
                Ok(v) => v.to_owned(),
                Err(msg) => return Ok(err_text(msg)),
            };
            let has_explicit_range = obj.get("offset").is_some_and(|v| !v.is_null())
                || obj.get("limit").is_some_and(|v| !v.is_null());
            let offset = match optional_positive_usize(obj, "offset", 1) {
                Ok(v) => v,
                Err(msg) => return Ok(err_text(msg)),
            };
            let limit = match optional_positive_usize(obj, "limit", DEFAULT_READ_MAX_LINES) {
                Ok(v) => v.min(DEFAULT_READ_MAX_LINES),
                Err(msg) => return Ok(err_text(msg)),
            };

            run_blocking_cancellable(cancel, move |worker_cancel| {
                let target = match sandbox.resolve_path(&raw_path) {
                    Ok(t) => t,
                    Err(msg) => return Ok(err_text(msg)),
                };
                let (file_path, meta) = match sandbox.verify_existing_file(&target) {
                    Ok(v) => v,
                    Err(msg) => return Ok(err_text(msg)),
                };
                let display_path =
                    display_rel_or_abs(target.relative_path.as_deref(), &target.path);

                if let Some(expected_format) = detect_image_extension_format(&file_path) {
                    if has_explicit_range {
                        return Ok(err_text("offset and limit cannot be used with image files"));
                    }
                    return execute_read_image(
                        &sandbox,
                        &call.tool_use_id,
                        &file_path,
                        meta.len(),
                        expected_format,
                        &display_path,
                        &worker_cancel,
                    );
                }

                execute_read_text(&file_path, &display_path, offset, limit, &worker_cancel)
            })
            .await
        })
    }
}

fn detect_image_extension_format(path: &Path) -> Option<ImageFormat> {
    let ext = path.extension()?.to_str()?;
    ImageFormat::from_extension(ext)
}

fn execute_read_image(
    sandbox: &FsSandbox,
    tool_use_id: &str,
    path: &Path,
    expected_len: u64,
    expected_format: ImageFormat,
    display_path: &str,
    cancel: &CancelToken,
) -> Result<ToolOutput, CoreError> {
    if expected_len > MAX_IMAGE_FILE_BYTES as u64 {
        return Ok(err_text(format!(
            "image file exceeds {MAX_IMAGE_FILE_BYTES}B limit ({expected_len}B): {display_path}"
        )));
    }
    let bytes = match read_image_bytes_cancellable(path, MAX_IMAGE_FILE_BYTES, cancel) {
        Ok(Ok(data)) => data,
        Ok(Err(msg)) => return Ok(err_text(format!("{msg}: {display_path}"))),
        Err(core_err) => return Err(core_err),
    };
    if bytes.is_empty() {
        return Ok(err_text(format!("image file is empty: {display_path}")));
    }
    let inspected = match inspect_image_bytes(&bytes) {
        Ok(info) => info,
        Err(err) => {
            return Ok(err_text(format!(
                "invalid image file {display_path}: {err}"
            )));
        }
    };
    if inspected.format != expected_format {
        return Ok(err_text(format!(
            "image extension does not match file content ({display_path}: expected {}, detected {})",
            expected_format.media_type(),
            inspected.format.media_type()
        )));
    }
    if inspected.width == 0 || inspected.height == 0 {
        return Ok(err_text(format!(
            "image file has invalid zero dimensions {display_path}: {}x{}",
            inspected.width, inspected.height
        )));
    }
    let byte_size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    let canonical_path = path.to_string_lossy().into_owned();
    sandbox.record_local_image(CapturedLocalImage {
        tool_use_id: tool_use_id.to_owned(),
        canonical_path: canonical_path.clone(),
        display_path: display_path.to_owned(),
        format: inspected.format,
        width: inspected.width,
        height: inspected.height,
        bytes,
    });
    Ok(ToolOutput {
        content: vec![
            ToolResultContent::Text(format!(
                "[image {display_path} {}x{} {byte_size}B]",
                inspected.width, inspected.height
            )),
            ToolResultContent::ImageRef(ToolImageRef::LocalFile {
                path: canonical_path,
                display_path: display_path.to_owned(),
                media_type: inspected.format.media_type().to_owned(),
                width: inspected.width,
                height: inspected.height,
                byte_size,
            }),
        ],
        is_error: false,
        display_text: None,
    })
}

fn read_image_bytes_cancellable(
    path: &Path,
    max_bytes: usize,
    cancel: &CancelToken,
) -> Result<Result<Vec<u8>, String>, CoreError> {
    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(err) => return Ok(Err(format!("failed to open image: {err}"))),
    };
    let mut bytes = Vec::new();
    let mut chunk = [0u8; READ_CHUNK_BYTES];
    loop {
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        let n = match file.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) => return Ok(Err(format!("failed to read image: {err}"))),
        };
        if bytes.len().saturating_add(n) > max_bytes {
            return Ok(Err(format!("image file exceeds {max_bytes}B limit")));
        }
        bytes.extend_from_slice(&chunk[..n]);
    }
    Ok(Ok(bytes))
}

fn execute_read_text(
    path: &Path,
    display_path: &str,
    offset: usize,
    limit: usize,
    cancel: &CancelToken,
) -> Result<ToolOutput, CoreError> {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(err) => {
            return Ok(err_text(format!(
                "failed to open file {display_path}: {err}"
            )));
        }
    };
    let scanned = match read_stream_chunks(file, offset, limit, cancel) {
        Ok(Ok(res)) => res,
        Ok(Err(msg)) => return Ok(err_text(format!("{msg}: {display_path}"))),
        Err(core_err) => return Err(core_err),
    };

    if scanned.total_lines == 0 {
        return Ok(ok_text("[empty file]".to_owned()));
    }
    if offset > scanned.total_lines {
        return Ok(err_text(format!(
            "[offset {offset} out of range: file has {} lines]",
            scanned.total_lines
        )));
    }

    Ok(ok_text(assemble_read_output(offset, &scanned)))
}

struct CapturedLine {
    line_no: usize,
    formatted: String,
    ascii_chars: u64,
    non_ascii_chars: u64,
}

struct ScannedText {
    total_lines: usize,
    captured: Vec<CapturedLine>,
}

struct LineStreamState {
    offset: usize,
    limit: usize,
    total_lines: usize,
    captured: Vec<CapturedLine>,
    captured_bytes: usize,
    stop_capturing: bool,
    at_stream_start: bool,
    in_line: bool,
    pending_cr: bool,
    current_chars: usize,
    current_preview: String,
}

impl LineStreamState {
    fn new(offset: usize, limit: usize) -> Self {
        Self {
            offset,
            limit,
            total_lines: 0,
            captured: Vec::new(),
            captured_bytes: 0,
            stop_capturing: false,
            at_stream_start: true,
            in_line: false,
            pending_cr: false,
            current_chars: 0,
            current_preview: String::new(),
        }
    }

    fn current_line_no(&self) -> usize {
        self.total_lines + 1
    }

    fn should_capture_current(&self) -> bool {
        !self.stop_capturing && self.current_line_no() >= self.offset
    }

    fn push_char_to_current(&mut self, ch: char) {
        self.in_line = true;
        if self.should_capture_current() && self.current_chars < READ_MAX_LINE_CHARS {
            self.current_preview.push(ch);
        }
        self.current_chars += 1;
    }

    fn finish_current_line(&mut self) {
        self.total_lines += 1;
        let line_no = self.total_lines;
        if !self.stop_capturing && line_no >= self.offset {
            let truncated = if self.current_chars > READ_MAX_LINE_CHARS {
                let omitted = self.current_chars - READ_MAX_LINE_CHARS;
                format!("{}...[+{omitted} chars]", self.current_preview)
            } else {
                truncate_single_line_chars(&self.current_preview, READ_MAX_LINE_CHARS)
            };
            let formatted = format!("{line_no}| {truncated}");
            let (ascii_chars, non_ascii_chars) = count_char_classes(&formatted);
            self.captured_bytes = self.captured_bytes.saturating_add(formatted.len() + 1);
            self.captured.push(CapturedLine {
                line_no,
                formatted,
                ascii_chars,
                non_ascii_chars,
            });
            if self.captured.len() >= self.limit
                || self.captured_bytes > DEFAULT_READ_MAX_BYTES.saturating_add(4096)
            {
                self.stop_capturing = true;
            }
        }
        self.in_line = false;
        self.current_chars = 0;
        self.current_preview.clear();
    }

    fn push_str(&mut self, mut text: &str) {
        if self.at_stream_start {
            self.at_stream_start = false;
            text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
        }
        for ch in text.chars() {
            if self.pending_cr {
                self.pending_cr = false;
                if ch == '\n' {
                    self.finish_current_line();
                    continue;
                }
                self.push_char_to_current('\r');
            }
            if ch == '\r' {
                self.in_line = true;
                self.pending_cr = true;
            } else if ch == '\n' {
                self.finish_current_line();
            } else {
                self.push_char_to_current(ch);
            }
        }
    }

    fn finish(mut self) -> ScannedText {
        if self.pending_cr {
            self.pending_cr = false;
            self.push_char_to_current('\r');
        }
        if self.in_line {
            self.finish_current_line();
        }
        ScannedText {
            total_lines: self.total_lines,
            captured: self.captured,
        }
    }
}

fn read_stream_chunks<R: Read>(
    mut reader: R,
    offset: usize,
    limit: usize,
    cancel: &CancelToken,
) -> Result<Result<ScannedText, String>, CoreError> {
    let mut state = LineStreamState::new(offset, limit);
    let mut chunk = [0u8; READ_CHUNK_BYTES];
    let mut work = Vec::with_capacity(READ_CHUNK_BYTES + 4);
    let mut pending = [0u8; 4];
    let mut pending_len = 0usize;

    loop {
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        let n = match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) => return Ok(Err(format!("failed to read file: {err}"))),
        };
        if chunk[..n].contains(&0) {
            return Ok(Err("file appears to be binary".to_owned()));
        }
        work.clear();
        work.extend_from_slice(&pending[..pending_len]);
        work.extend_from_slice(&chunk[..n]);
        pending_len = 0;

        match std::str::from_utf8(&work) {
            Ok(valid) => state.push_str(valid),
            Err(err) => {
                if err.error_len().is_some() {
                    return Ok(Err("file is not valid UTF-8".to_owned()));
                }
                let valid_up_to = err.valid_up_to();
                if valid_up_to > 0 {
                    // `valid_up_to` 由 `from_utf8` 验证为合法 UTF-8 边界。
                    let valid = std::str::from_utf8(&work[..valid_up_to]).map_err(|_| {
                        CoreError::Internal {
                            message: "UTF-8 boundary invariant broken".to_owned(),
                        }
                    })?;
                    state.push_str(valid);
                }
                pending_len = work.len() - valid_up_to;
                pending[..pending_len].copy_from_slice(&work[valid_up_to..]);
            }
        }
    }

    if pending_len > 0 {
        return Ok(Err("file is not valid UTF-8".to_owned()));
    }

    Ok(Ok(state.finish()))
}

fn assemble_read_output(offset: usize, scanned: &ScannedText) -> String {
    let mut body = String::new();
    let mut body_ascii = 0u64;
    let mut body_non_ascii = 0u64;
    let mut included_count = 0usize;

    for line in &scanned.captured {
        let sep_len = usize::from(included_count > 0);
        let next_bytes = body.len() + sep_len + line.formatted.len();
        let next_ascii = body_ascii + u64::from(included_count > 0) + line.ascii_chars;
        let next_non_ascii = body_non_ascii + line.non_ascii_chars;
        let end_line = line.line_no;

        let footer = (end_line < scanned.total_lines).then(|| {
            format!(
                "\n[truncated: showing lines {offset}-{end_line} of {}; use offset={} to continue]",
                scanned.total_lines,
                end_line + 1
            )
        });
        let (footer_bytes, footer_ascii, footer_non_ascii) = match &footer {
            Some(f) => {
                let (fa, fna) = count_char_classes(f);
                (f.len(), fa, fna)
            }
            None => (0, 0, 0),
        };

        let within_bytes = next_bytes + footer_bytes <= DEFAULT_READ_MAX_BYTES;
        let within_tokens =
            tokens_from_char_counts(next_ascii + footer_ascii, next_non_ascii + footer_non_ascii)
                <= DEFAULT_READ_MAX_TOKENS;

        if !(within_bytes && within_tokens) {
            break;
        }
        if included_count > 0 {
            body.push('\n');
        }
        body.push_str(&line.formatted);
        body_ascii = next_ascii;
        body_non_ascii = next_non_ascii;
        included_count += 1;
    }

    let last_line = scanned
        .captured
        .get(included_count.saturating_sub(1))
        .map_or(offset.saturating_sub(1), |l| l.line_no);
    if included_count > 0 && last_line < scanned.total_lines {
        body.push_str(&format!(
            "\n[truncated: showing lines {offset}-{last_line} of {}; use offset={} to continue]",
            scanned.total_lines,
            last_line + 1
        ));
    }
    body
}

#[cfg(test)]
mod tests {
    use std::io::{self, Read};

    use agent_core::{CancelSource, CoreError, estimate_text_tokens};

    use super::{
        DEFAULT_READ_MAX_BYTES, DEFAULT_READ_MAX_TOKENS, READ_MAX_LINE_CHARS, assemble_read_output,
        read_stream_chunks,
    };

    struct CancelAfterFirstChunkReader {
        source: CancelSource,
        calls: usize,
    }

    impl Read for CancelAfterFirstChunkReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.calls += 1;
            let text = b"line one\n";
            let n = text.len().min(buf.len());
            buf[..n].copy_from_slice(&text[..n]);
            if self.calls == 1 {
                self.source.cancel();
            }
            Ok(n)
        }
    }

    #[test]
    fn read_stream_chunks_aborts_when_cancelled_mid_stream() {
        let cancel = CancelSource::new();
        let reader = CancelAfterFirstChunkReader {
            source: cancel.clone(),
            calls: 0,
        };
        let err = read_stream_chunks(reader, 1, 100, &cancel.token())
            .err()
            .expect("must abort on cancel");
        assert!(matches!(err, CoreError::Cancelled));
    }

    #[test]
    fn read_stream_chunks_handles_bom_crlf_and_long_line_truncation() {
        let cancel = CancelSource::new();
        let long_line = "x".repeat(READ_MAX_LINE_CHARS + 123);
        let raw = format!("\u{FEFF}first\r\n{long_line}\r\n");
        let scanned = read_stream_chunks(raw.as_bytes(), 1, 100, &cancel.token())
            .expect("no cancel")
            .expect("valid utf8");
        assert_eq!(scanned.total_lines, 2);
        let out = assemble_read_output(1, &scanned);
        assert!(out.starts_with("1| first\n2| "));
        assert!(out.contains("...[+123 chars]"));
    }

    #[test]
    fn read_output_enforces_token_cap_on_cjk_lines() {
        let cancel = CancelSource::new();
        // 每行 1000 个中文字符（约 3000B、2000 tokens）；8 行约 24 KiB < 32 KiB，但 ~16,000 tokens > 10k tokens。
        let line = "中".repeat(1000);
        let content = std::iter::repeat_n(line.as_str(), 8)
            .collect::<Vec<_>>()
            .join("\n");
        let scanned = read_stream_chunks(content.as_bytes(), 1, 2000, &cancel.token())
            .expect("no cancel")
            .expect("valid utf8");
        let out = assemble_read_output(1, &scanned);
        assert!(out.len() <= DEFAULT_READ_MAX_BYTES);
        assert!(estimate_text_tokens(&out) <= DEFAULT_READ_MAX_TOKENS);
        assert!(out.contains("use offset="));
    }
}
