use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;

use agent_core::{
    CancelToken, CoreError, FileSnapshotPreState, PathArgAccess, PathArgSpec, SessionAlwaysScope,
    Tool, ToolCallContext, ToolDefinition, ToolOutput, ToolPolicyMetadata, ToolProgress,
    ToolResultContent,
};
use serde_json::{Value, json};
use similar::TextDiff;

use crate::diff::{build_display_diff_json, format_edit_model_output};
use crate::helpers::{
    count_lines, display_rel_or_abs, err_text, normalize_to_lf, optional_bool, parse_object,
    reject_unknown_keys, required_string, run_blocking_cancellable, truncate_single_line_chars,
};
use crate::sandbox::FsSandbox;
use crate::{FsSandboxConfig, SandboxError, TOOL_EDIT};

/// `edit` 支持编辑的最大单文件字节数（2 MiB）。
pub const MAX_EDIT_FILE_BYTES: usize = 2 * 1024 * 1024;
/// `edit` 返回给模型的紧凑 Diff 最大字节数（8 KiB）。
pub const MAX_EDIT_MODEL_DIFF_BYTES: usize = 8 * 1024;

#[derive(Debug, Clone)]
struct EditOperation {
    old: String,
    new: String,
    all: bool,
}

/// 原子性执行单文件多段 `edits[]` 替换，内置 BOM/CRLF 保留与行尾空白容错匹配。
pub struct EditTool {
    sandbox: Arc<FsSandbox>,
}

impl std::fmt::Debug for EditTool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EditTool").finish_non_exhaustive()
    }
}

impl EditTool {
    pub fn new(config: FsSandboxConfig) -> Result<Self, SandboxError> {
        Ok(Self::with_sandbox(Arc::new(FsSandbox::new(config)?)))
    }

    #[must_use]
    pub(crate) fn with_sandbox(sandbox: Arc<FsSandbox>) -> Self {
        Self { sandbox }
    }
}

impl Tool for EditTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: TOOL_EDIT.to_owned(),
            description: "Replace exact text in a UTF-8 file. Supports multiple sequential edits[] atomically."
                .to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "File path (workspace-relative or absolute)."
                    },
                    "edits": {
                        "type": "array",
                        "minItems": 1,
                        "description": "Sequential edits applied in order.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "old": {
                                    "type": "string",
                                    "minLength": 1,
                                    "description": "Text to locate in the file."
                                },
                                "new": {
                                    "type": "string",
                                    "description": "Replacement text."
                                },
                                "all": {
                                    "type": "boolean",
                                    "description": "Replace all occurrences instead of requiring a unique match."
                                }
                            },
                            "required": ["old", "new"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["path", "edits"],
                "additionalProperties": false
            }),
            strict: None,
        }
    }

    fn policy_metadata(&self) -> ToolPolicyMetadata {
        ToolPolicyMetadata::declared(
            vec![PathArgSpec::required("path", PathArgAccess::Write)],
            Vec::new(),
            SessionAlwaysScope::WorkspacePath,
        )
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
            if let Err(msg) = reject_unknown_keys(obj, &["path", "edits"], TOOL_EDIT) {
                return Ok(err_text(msg));
            }
            let raw_path = match required_string(obj, "path") {
                Ok(v) => v.to_owned(),
                Err(msg) => return Ok(err_text(msg)),
            };
            let edits = match parse_edit_operations(obj.get("edits")) {
                Ok(ops) => ops,
                Err(msg) => return Ok(err_text(msg)),
            };

            run_blocking_cancellable(cancel, move |worker_cancel| {
                execute_edit_sync(&sandbox, &raw_path, &edits, &worker_cancel)
            })
            .await
        })
    }
}

fn parse_edit_operations(raw: Option<&Value>) -> Result<Vec<EditOperation>, String> {
    let Some(arr) = raw.and_then(Value::as_array) else {
        return Err("missing or invalid array parameter `edits`".to_owned());
    };
    if arr.is_empty() {
        return Err("parameter `edits` must contain at least 1 edit".to_owned());
    }
    let mut ops = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            return Err(format!("edits[{idx}] must be an object"));
        };
        reject_unknown_keys(obj, &["old", "new", "all"], TOOL_EDIT)
            .map_err(|msg| format!("edits[{idx}]: {msg}"))?;
        let old = required_string(obj, "old").map_err(|msg| format!("edits[{idx}]: {msg}"))?;
        if old.is_empty() {
            return Err(format!("edits[{idx}]: `old` cannot be empty"));
        }
        let new = required_string(obj, "new").map_err(|msg| format!("edits[{idx}]: {msg}"))?;
        let all = optional_bool(obj, "all", false).map_err(|msg| format!("edits[{idx}]: {msg}"))?;
        ops.push(EditOperation {
            old: old.to_owned(),
            new: new.to_owned(),
            all,
        });
    }
    Ok(ops)
}

fn execute_edit_sync(
    sandbox: &FsSandbox,
    raw_path: &str,
    edits: &[EditOperation],
    cancel: &CancelToken,
) -> Result<ToolOutput, CoreError> {
    let target = match sandbox.resolve_path(raw_path) {
        Ok(t) => t,
        Err(msg) => return Ok(err_text(msg)),
    };
    if let Err(msg) = sandbox.verify_writable(&target) {
        return Ok(err_text(msg));
    }
    let (file_path, meta) = match sandbox.verify_existing_file(&target) {
        Ok(v) => v,
        Err(msg) => return Ok(err_text(msg)),
    };
    let rel = display_rel_or_abs(target.relative_path.as_deref(), &file_path);

    if meta.len() > MAX_EDIT_FILE_BYTES as u64 {
        return Ok(err_text(format!(
            "file exceeds {MAX_EDIT_FILE_BYTES}B edit limit ({}B): {rel}",
            meta.len()
        )));
    }

    let raw_bytes = match read_file_bytes_limited(&file_path, MAX_EDIT_FILE_BYTES, cancel)? {
        Ok(b) => b,
        Err(msg) => return Ok(err_text(format!("{msg}: {rel}"))),
    };
    let raw_text = match std::str::from_utf8(&raw_bytes) {
        Ok(s) => s,
        Err(_) => return Ok(err_text(format!("file is not valid UTF-8: {rel}"))),
    };

    let has_bom = raw_text.starts_with('\u{FEFF}');
    let without_bom = raw_text.strip_prefix('\u{FEFF}').unwrap_or(raw_text);
    let uses_crlf = detect_uses_crlf(without_bom);
    let before_lf = normalize_to_lf(without_bom);

    let mut working_lf = before_lf.clone();
    for (idx, op) in edits.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        let old_lf = normalize_to_lf(&op.old);
        let new_lf = normalize_to_lf(&op.new);
        match apply_single_edit(&working_lf, &old_lf, &new_lf, op.all) {
            Ok(updated) => working_lf = updated,
            Err(reason) => {
                return Ok(err_text(format!("edits[{idx}] failed in {rel}: {reason}")));
            }
        }
    }

    if cancel.is_cancelled() {
        return Err(CoreError::Cancelled);
    }

    let final_body = if uses_crlf {
        working_lf.replace('\n', "\r\n")
    } else {
        working_lf.clone()
    };
    let final_text = if has_bom {
        format!("\u{FEFF}{final_body}")
    } else {
        final_body
    };

    if let Err(msg) = write_file_atomic(&file_path, final_text.as_bytes()) {
        return Ok(err_text(msg));
    }

    sandbox.record_snapshot(&target, FileSnapshotPreState::Bytes(raw_bytes), Vec::new())?;

    let model_text =
        format_edit_model_output(&rel, &before_lf, &working_lf, MAX_EDIT_MODEL_DIFF_BYTES);
    let display_text = build_display_diff_json(&before_lf, &working_lf).and_then(|(_, _, d)| d);
    Ok(ToolOutput {
        content: vec![ToolResultContent::Text(model_text)],
        is_error: false,
        display_text,
    })
}

fn read_file_bytes_limited(
    path: &Path,
    max_bytes: usize,
    cancel: &CancelToken,
) -> Result<Result<Vec<u8>, String>, CoreError> {
    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(err) => return Ok(Err(format!("failed to open file: {err}"))),
    };
    let mut out = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    loop {
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        let n = match file.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) => return Ok(Err(format!("failed to read file: {err}"))),
        };
        if out.len().saturating_add(n) > max_bytes {
            return Ok(Err(format!("file exceeds {max_bytes}B edit limit")));
        }
        out.extend_from_slice(&chunk[..n]);
    }
    Ok(Ok(out))
}

fn write_file_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file =
        fs::File::create(path).map_err(|err| format!("failed to open file for write: {err}"))?;
    file.write_all(bytes)
        .map_err(|err| format!("failed to write edited file: {err}"))?;
    file.flush()
        .map_err(|err| format!("failed to flush edited file: {err}"))?;
    Ok(())
}

fn detect_uses_crlf(text: &str) -> bool {
    let crlf_count = text.matches("\r\n").count();
    if crlf_count == 0 {
        return false;
    }
    let lf_count = text.matches('\n').count();
    crlf_count.saturating_mul(2) >= lf_count
}

fn apply_single_edit(
    haystack: &str,
    old_lf: &str,
    new_lf: &str,
    all: bool,
) -> Result<String, String> {
    let exact_spans: Vec<(usize, usize)> = haystack
        .match_indices(old_lf)
        .map(|(start, slice)| (start, start + slice.len()))
        .collect();
    if !exact_spans.is_empty() {
        return replace_spans(haystack, &exact_spans, new_lf, all);
    }

    let tolerant_spans = find_trailing_ws_tolerant_spans(haystack, old_lf);
    if !tolerant_spans.is_empty() {
        return replace_spans(haystack, &tolerant_spans, new_lf, all);
    }

    Err(format_not_found_hint(haystack, old_lf))
}

fn replace_spans(
    haystack: &str,
    spans: &[(usize, usize)],
    replacement: &str,
    all: bool,
) -> Result<String, String> {
    if spans.len() > 1 && !all {
        let lines = format_match_lines(haystack, spans);
        return Err(format!(
            "old matched {} times at lines {lines}; add context or set all: true",
            spans.len()
        ));
    }
    let mut out = String::with_capacity(haystack.len() + replacement.len());
    let mut cursor = 0usize;
    for &(start, end) in spans {
        out.push_str(&haystack[cursor..start]);
        out.push_str(replacement);
        cursor = end;
    }
    out.push_str(&haystack[cursor..]);
    Ok(out)
}

fn format_match_lines(haystack: &str, spans: &[(usize, usize)]) -> String {
    let max_display = 10;
    let mut nums: Vec<String> = spans
        .iter()
        .take(max_display)
        .map(|&(start, _)| byte_offset_to_1based_line(haystack, start).to_string())
        .collect();
    if spans.len() > max_display {
        nums.push(format!("...(+{} more)", spans.len() - max_display));
    }
    nums.join(", ")
}

fn byte_offset_to_1based_line(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())]
        .bytes()
        .filter(|&b| b == b'\n')
        .count()
        + 1
}

struct LineSpan<'a> {
    start: usize,
    text_end: usize,
    line_end: usize,
    has_newline: bool,
    trimmed_end: &'a str,
}

fn split_line_spans(text: &str) -> Vec<LineSpan<'_>> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut spans = Vec::new();
    let mut start = 0usize;
    for (idx, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            spans.push(LineSpan {
                start,
                text_end: idx,
                line_end: idx + 1,
                has_newline: true,
                trimmed_end: text[start..idx].trim_end_matches([' ', '\t']),
            });
            start = idx + 1;
        }
    }
    if start < text.len() {
        spans.push(LineSpan {
            start,
            text_end: text.len(),
            line_end: text.len(),
            has_newline: false,
            trimmed_end: text[start..].trim_end_matches([' ', '\t']),
        });
    }
    spans
}

fn find_trailing_ws_tolerant_spans(haystack: &str, old_lf: &str) -> Vec<(usize, usize)> {
    let trailing_newline = old_lf.ends_with('\n');
    let old_body = old_lf.strip_suffix('\n').unwrap_or(old_lf);
    let old_lines: Vec<&str> = old_body
        .split('\n')
        .map(|l| l.trim_end_matches([' ', '\t']))
        .collect();
    if old_lines.is_empty() {
        return Vec::new();
    }

    let hay_lines = split_line_spans(haystack);
    if hay_lines.len() < old_lines.len() {
        return Vec::new();
    }

    let mut matched = Vec::new();
    let mut i = 0usize;
    let width = old_lines.len();
    while i + width <= hay_lines.len() {
        let all_match = (0..width).all(|k| hay_lines[i + k].trimmed_end == old_lines[k]);
        if all_match {
            let last = &hay_lines[i + width - 1];
            if trailing_newline && !last.has_newline {
                i += 1;
                continue;
            }
            let start = hay_lines[i].start;
            let end = if trailing_newline {
                last.line_end
            } else {
                last.text_end
            };
            matched.push((start, end));
            i += width;
        } else {
            i += 1;
        }
    }
    matched
}

fn format_not_found_hint(haystack: &str, old_lf: &str) -> String {
    let total_lines = count_lines(haystack);
    let hay_lines: Vec<&str> = haystack.lines().collect();
    let old_body = old_lf.strip_suffix('\n').unwrap_or(old_lf);
    let old_lines: Vec<&str> = old_body.split('\n').collect();
    let window = old_lines.len().clamp(1, 20);

    if hay_lines.is_empty() {
        return "old text not found (file is empty, 0 lines)".to_owned();
    }

    let target_norm = old_lines
        .iter()
        .take(20)
        .map(|l| l.trim())
        .collect::<Vec<_>>()
        .join("\n");

    let mut best_score = 0.0f32;
    let mut best_range = (0usize, 0usize);

    let max_scan_windows = 1500usize;
    if hay_lines.len() <= max_scan_windows {
        let win_len = window.min(hay_lines.len());
        for start in 0..=hay_lines.len() - win_len {
            let candidate = hay_lines[start..start + win_len]
                .iter()
                .map(|l| l.trim())
                .collect::<Vec<_>>()
                .join("\n");
            let score = TextDiff::from_chars(&target_norm, &candidate).ratio();
            if score > best_score {
                best_score = score;
                best_range = (start, start + win_len);
            }
        }
    } else if let Some(anchor) = old_lines
        .iter()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .max_by_key(|l| l.len())
    {
        for (idx, line) in hay_lines.iter().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if trimmed.contains(anchor) || anchor.contains(trimmed) {
                let end = (idx + window).min(hay_lines.len());
                best_score = 0.8;
                best_range = (idx, end);
                break;
            }
        }
    }

    if best_score < 0.35 || best_range.1 <= best_range.0 {
        return format!("old text not found (file has {total_lines} lines)");
    }

    let start_line = best_range.0 + 1;
    let end_line = best_range.1;
    let snippet = hay_lines[best_range.0..best_range.1]
        .iter()
        .take(12)
        .enumerate()
        .map(|(offset, text)| {
            format!(
                "{}| {}",
                start_line + offset,
                truncate_single_line_chars(text, 200)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "old text not found (file has {total_lines} lines); closest match at lines {start_line}-{end_line}:\n{snippet}"
    )
}
