use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use agent_core::{
    CancelToken, CoreError, PathArgAccess, PathArgSpec, SessionAlwaysScope, Tool, ToolCallContext,
    ToolDefinition, ToolOutput, ToolPolicyMetadata, ToolProgress, tokens_from_char_counts,
};
use regex::{Regex, RegexBuilder};
use serde_json::json;

use crate::helpers::{
    count_char_classes, display_rel_or_abs, err_text, is_symlink_or_reparse_link, ok_text,
    optional_bool, optional_non_negative_usize, optional_positive_usize, optional_string,
    parse_object, reject_unknown_keys, required_string, run_blocking_cancellable,
    truncate_single_line_chars,
};
use crate::read::{DEFAULT_READ_MAX_BYTES, DEFAULT_READ_MAX_TOKENS};
use crate::sandbox::FsSandbox;
use crate::walk::{GlobFilter, build_safe_walker, output_path_for_entry};
use crate::{FsSandboxConfig, SandboxError, TOOL_GREP};

/// `grep` 默认返回的匹配文件数/行数上限。
pub const DEFAULT_GREP_LIMIT: usize = 50;
/// `grep` 单次允许的最大 `limit`。
pub const MAX_GREP_LIMIT: usize = 200;
/// `grep` 在 `content` 模式下允许的最大上下文行数。
pub const MAX_GREP_CONTEXT: usize = 10;
/// `grep` 在 `content` 模式下单行最大保留字符数。
pub const GREP_MAX_LINE_CHARS: usize = 400;

const MAX_GREP_FILE_BYTES: u64 = 8 * 1024 * 1024;
const BUDGET_RESERVE_FOOTER_BYTES: usize = 96;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GrepMode {
    Files,
    Content,
    Count,
}

impl GrepMode {
    fn parse(raw: Option<&str>) -> Result<Self, String> {
        match raw {
            None | Some("files") => Ok(Self::Files),
            Some("content") => Ok(Self::Content),
            Some("count") => Ok(Self::Count),
            Some(other) => Err(format!(
                "invalid `mode` `{other}`; expected one of: files, content, count"
            )),
        }
    }
}

struct GrepArgs {
    raw_path: String,
    regex: Regex,
    glob: Option<GlobFilter>,
    mode: GrepMode,
    context: usize,
    limit: usize,
}

struct GrepAccumulator {
    mode: GrepMode,
    context: usize,
    limit: usize,
    joined_buf: String,
    ascii_chars: u64,
    non_ascii_chars: u64,
    line_count: usize,
    match_count: usize,
    truncated: bool,
}

impl GrepAccumulator {
    fn new(mode: GrepMode, context: usize, limit: usize) -> Self {
        Self {
            mode,
            context,
            limit,
            joined_buf: String::new(),
            ascii_chars: 0,
            non_ascii_chars: 0,
            line_count: 0,
            match_count: 0,
            truncated: false,
        }
    }

    fn push_line(&mut self, line: &str) -> bool {
        let sep = usize::from(!self.joined_buf.is_empty());
        let next_bytes = self.joined_buf.len() + sep + line.len() + BUDGET_RESERVE_FOOTER_BYTES;
        if next_bytes > DEFAULT_READ_MAX_BYTES {
            self.truncated = true;
            return false;
        }
        let (raw_ascii, line_non_ascii) = count_char_classes(line);
        let line_ascii = raw_ascii + u64::from(!self.joined_buf.is_empty());
        let total_tokens = tokens_from_char_counts(
            self.ascii_chars + line_ascii + BUDGET_RESERVE_FOOTER_BYTES as u64,
            self.non_ascii_chars + line_non_ascii,
        );
        if total_tokens > DEFAULT_READ_MAX_TOKENS {
            self.truncated = true;
            return false;
        }
        if !self.joined_buf.is_empty() {
            self.joined_buf.push('\n');
        }
        self.joined_buf.push_str(line);
        self.ascii_chars += line_ascii;
        self.non_ascii_chars += line_non_ascii;
        self.line_count += 1;
        true
    }

    fn finish(self) -> String {
        if self.line_count == 0 && !self.truncated {
            return "[no matches]".to_owned();
        }
        let mut out = self.joined_buf;
        if self.truncated {
            let notice = match self.mode {
                GrepMode::Files | GrepMode::Count => format!(
                    "[truncated: showing {} files; refine pattern/glob or increase limit]",
                    self.match_count
                ),
                GrepMode::Content => format!(
                    "[truncated: showing {} matches; refine pattern/glob or use offset read]",
                    self.match_count
                ),
            };
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&notice);
        }
        out
    }
}

/// 原生高速工作区文本与正则搜索工具（自动遵守 `.gitignore` 与敏感路径规则）。
pub struct GrepTool {
    sandbox: Arc<FsSandbox>,
}

impl std::fmt::Debug for GrepTool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GrepTool").finish_non_exhaustive()
    }
}

impl GrepTool {
    pub fn new(config: FsSandboxConfig) -> Result<Self, SandboxError> {
        Ok(Self::with_sandbox(Arc::new(FsSandbox::new(config)?)))
    }

    #[must_use]
    pub(crate) fn with_sandbox(sandbox: Arc<FsSandbox>) -> Self {
        Self { sandbox }
    }
}

impl Tool for GrepTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: TOOL_GREP.to_owned(),
            description: "Search text/regex in files (respects .gitignore). Default mode returns matching file paths."
                .to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pattern": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Regex pattern or literal text to search."
                    },
                    "path": {
                        "type": "string",
                        "description": "Directory or file to search (default \".\")."
                    },
                    "glob": {
                        "type": "string",
                        "description": "Glob filter on filename or relative path, e.g. \"*.rs\"."
                    },
                    "mode": {
                        "type": "string",
                        "enum": ["files", "content", "count"],
                        "description": "Output mode: files (default), content, or count."
                    },
                    "context": {
                        "type": "integer",
                        "minimum": 0,
                        "maximum": MAX_GREP_CONTEXT,
                        "description": "Context lines before and after matches in content mode (default 0)."
                    },
                    "ignore_case": {
                        "type": "boolean",
                        "description": "Case-insensitive matching (default false)."
                    },
                    "literal": {
                        "type": "boolean",
                        "description": "Treat pattern as fixed literal string instead of regex (default false)."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MAX_GREP_LIMIT,
                        "description": "Max matching files or lines to return (default 50)."
                    }
                },
                "required": ["pattern"],
                "additionalProperties": false
            }),
            strict: None,
        }
    }

    fn policy_metadata(&self) -> ToolPolicyMetadata {
        ToolPolicyMetadata::declared(
            vec![PathArgSpec::optional_with_default(
                "path",
                PathArgAccess::Read,
                ".",
            )],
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
            let args = match parse_grep_args(&call.arguments) {
                Ok(parsed) => parsed,
                Err(msg) => return Ok(err_text(msg)),
            };
            run_blocking_cancellable(cancel, move |worker_cancel| {
                execute_grep_sync(sandbox, &args, &worker_cancel)
            })
            .await
        })
    }
}

fn parse_grep_args(raw: &serde_json::Value) -> Result<GrepArgs, String> {
    let obj = parse_object(raw)?;
    reject_unknown_keys(
        obj,
        &[
            "pattern",
            "path",
            "glob",
            "mode",
            "context",
            "ignore_case",
            "literal",
            "limit",
        ],
        TOOL_GREP,
    )?;

    let pattern = required_string(obj, "pattern")?;
    if pattern.is_empty() {
        return Err("parameter `pattern` cannot be empty".to_owned());
    }
    let raw_path = match optional_string(obj, "path")? {
        Some(p) if p.is_empty() => return Err("parameter `path` cannot be empty".to_owned()),
        Some(p) => p,
        None => ".".to_owned(),
    };
    let glob = optional_string(obj, "glob")?
        .map(|g| GlobFilter::compile(&g))
        .transpose()?;
    let mode_raw = optional_string(obj, "mode")?;
    let mode = GrepMode::parse(mode_raw.as_deref())?;
    let context = optional_non_negative_usize(obj, "context", 0)?.min(MAX_GREP_CONTEXT);
    let ignore_case = optional_bool(obj, "ignore_case", false)?;
    let literal = optional_bool(obj, "literal", false)?;
    let limit = optional_positive_usize(obj, "limit", DEFAULT_GREP_LIMIT)?.min(MAX_GREP_LIMIT);

    let regex_src = if literal {
        regex::escape(pattern)
    } else {
        pattern.to_owned()
    };
    let regex = RegexBuilder::new(&regex_src)
        .case_insensitive(ignore_case)
        .build()
        .map_err(|err| format!("invalid regex pattern `{pattern}`: {err}"))?;

    Ok(GrepArgs {
        raw_path,
        regex,
        glob,
        mode,
        context,
        limit,
    })
}

fn execute_grep_sync(
    sandbox: Arc<FsSandbox>,
    args: &GrepArgs,
    cancel: &CancelToken,
) -> Result<ToolOutput, CoreError> {
    let target = match sandbox.resolve_path(&args.raw_path) {
        Ok(t) => t,
        Err(msg) => return Ok(err_text(msg)),
    };
    let meta = match fs::symlink_metadata(&target.path) {
        Ok(m) => m,
        Err(err) => {
            return Ok(err_text(format!(
                "failed to stat `{}`: {err}",
                args.raw_path
            )));
        }
    };
    if is_symlink_or_reparse_link(&target.path, &meta) {
        return Ok(err_text(format!(
            "cannot search symlink or junction `{}`",
            args.raw_path
        )));
    }

    let mut acc = GrepAccumulator::new(args.mode, args.context, args.limit);

    if meta.is_file() {
        let (file_path, file_meta) = match sandbox.verify_existing_file(&target) {
            Ok(v) => v,
            Err(msg) => return Ok(err_text(msg)),
        };
        if file_meta.len() <= MAX_GREP_FILE_BYTES {
            let display_path = display_rel_or_abs(target.relative_path.as_deref(), &file_path);
            let file_name = file_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&display_path);
            let glob_ok = args
                .glob
                .as_ref()
                .is_none_or(|g| g.matches(&display_path, file_name));
            if glob_ok {
                search_single_file(&file_path, &display_path, &args.regex, &mut acc, cancel)?;
            }
        }
        return Ok(ok_text(acc.finish()));
    }

    let canon_dir = match sandbox.verify_existing_dir(&target) {
        Ok(d) => d,
        Err(msg) => return Ok(err_text(msg)),
    };

    let walker = build_safe_walker(Arc::clone(&sandbox), &target, canon_dir.clone(), None);
    for entry_res in walker {
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        let Ok(entry) = entry_res else {
            continue;
        };
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }
        let path = entry.path();
        let Ok(entry_meta) = fs::symlink_metadata(path) else {
            continue;
        };
        if is_symlink_or_reparse_link(path, &entry_meta) || entry_meta.len() > MAX_GREP_FILE_BYTES {
            continue;
        }
        let display_path = output_path_for_entry(&target, &canon_dir, path);
        let file_name = entry.file_name().to_string_lossy();
        if let Some(glob) = &args.glob
            && !glob.matches(&display_path, &file_name)
        {
            continue;
        }
        search_single_file(path, &display_path, &args.regex, &mut acc, cancel)?;
        if acc.truncated {
            break;
        }
    }

    Ok(ok_text(acc.finish()))
}

fn search_single_file(
    path: &Path,
    display_path: &str,
    regex: &Regex,
    acc: &mut GrepAccumulator,
    cancel: &CancelToken,
) -> Result<(), CoreError> {
    let Some(text) = read_utf8_text_file(path, cancel)? else {
        return Ok(());
    };
    let clean = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
    let lines: Vec<&str> = clean.lines().collect();
    if lines.is_empty() {
        return Ok(());
    }

    match acc.mode {
        GrepMode::Files => {
            if lines.iter().any(|l| regex.is_match(l)) {
                if acc.match_count >= acc.limit {
                    acc.truncated = true;
                    return Ok(());
                }
                if acc.push_line(display_path) {
                    acc.match_count += 1;
                }
            }
        }
        GrepMode::Count => {
            let count = lines.iter().filter(|l| regex.is_match(l)).count();
            if count > 0 {
                if acc.match_count >= acc.limit {
                    acc.truncated = true;
                    return Ok(());
                }
                if acc.push_line(&format!("{display_path}:{count}")) {
                    acc.match_count += 1;
                }
            }
        }
        GrepMode::Content => emit_content_matches(&lines, display_path, regex, acc),
    }

    Ok(())
}

fn emit_content_matches(
    lines: &[&str],
    display_path: &str,
    regex: &Regex,
    acc: &mut GrepAccumulator,
) {
    let mut match_indices = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        if regex.is_match(line) {
            match_indices.push(idx);
        }
    }
    if match_indices.is_empty() {
        return;
    }

    let remaining = acc.limit.saturating_sub(acc.match_count);
    if remaining == 0 {
        acc.truncated = true;
        return;
    }

    let mut match_set = BTreeSet::new();
    let mut emit_indices = BTreeSet::new();
    for &idx in &match_indices {
        if match_set.len() >= remaining {
            acc.truncated = true;
            break;
        }
        match_set.insert(idx);
        let start = idx.saturating_sub(acc.context);
        let end = (idx + acc.context).min(lines.len().saturating_sub(1));
        for pos in start..=end {
            emit_indices.insert(pos);
        }
    }

    let mut prev_emitted: Option<usize> = None;
    for pos in emit_indices {
        if let Some(prev) = prev_emitted
            && acc.context > 0
            && pos > prev + 1
            && !acc.push_line("--")
        {
            return;
        }
        let line_no = pos + 1;
        let snippet = truncate_single_line_chars(lines[pos], GREP_MAX_LINE_CHARS);
        let is_match = match_set.contains(&pos);
        let formatted = if is_match {
            format!("{display_path}:{line_no}:{snippet}")
        } else {
            format!("{display_path}-{line_no}-{snippet}")
        };
        if !acc.push_line(&formatted) {
            return;
        }
        if is_match {
            acc.match_count += 1;
        }
        prev_emitted = Some(pos);
    }
}

fn read_utf8_text_file(path: &Path, cancel: &CancelToken) -> Result<Option<String>, CoreError> {
    let Ok(mut file) = File::open(path) else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    loop {
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        let Ok(n) = file.read(&mut chunk) else {
            return Ok(None);
        };
        if n == 0 {
            break;
        }
        if chunk[..n].contains(&0) {
            return Ok(None);
        }
        if bytes.len() as u64 + n as u64 > MAX_GREP_FILE_BYTES {
            return Ok(None);
        }
        bytes.extend_from_slice(&chunk[..n]);
    }
    Ok(String::from_utf8(bytes).ok())
}
