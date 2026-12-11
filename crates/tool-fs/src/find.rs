use std::cmp::Reverse;
use std::fs;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use agent_core::{
    CancelToken, CoreError, PathArgAccess, PathArgSpec, SessionAlwaysScope, Tool, ToolCallContext,
    ToolDefinition, ToolOutput, ToolPolicyMetadata, ToolProgress, tokens_from_char_counts,
};
use serde_json::json;

use crate::helpers::{
    count_char_classes, err_text, ok_text, optional_positive_usize, optional_string, parse_object,
    reject_unknown_keys, run_blocking_cancellable,
};
use crate::read::{DEFAULT_READ_MAX_BYTES, DEFAULT_READ_MAX_TOKENS};
use crate::sandbox::FsSandbox;
use crate::walk::{GlobFilter, build_safe_walker, output_path_for_entry};
use crate::{FsSandboxConfig, SandboxError, TOOL_FIND};

/// `find` 目录树模式默认递归深度。
pub const DEFAULT_FIND_DEPTH: usize = 2;
/// `find` 目录树模式允许的最大深度。
pub const MAX_FIND_DEPTH: usize = 8;
/// `find` 默认最大返回条目数。
pub const DEFAULT_FIND_LIMIT: usize = 200;
/// `find` 单次允许的最大返回条目数。
pub const MAX_FIND_LIMIT: usize = 500;

const BUDGET_RESERVE_FOOTER_BYTES: usize = 96;

/// 目录列举与 Glob 文件查找工具（合并缩进目录树与按 `mtime` 降序文件搜索）。
pub struct FindTool {
    sandbox: Arc<FsSandbox>,
}

impl std::fmt::Debug for FindTool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FindTool").finish_non_exhaustive()
    }
}

impl FindTool {
    pub fn new(config: FsSandboxConfig) -> Result<Self, SandboxError> {
        Ok(Self::with_sandbox(Arc::new(FsSandbox::new(config)?)))
    }

    #[must_use]
    pub(crate) fn with_sandbox(sandbox: Arc<FsSandbox>) -> Self {
        Self { sandbox }
    }
}

impl Tool for FindTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: TOOL_FIND.to_owned(),
            description: "List directory tree (omit pattern) or find files by glob sorted by mtime (respects .gitignore)."
                .to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Base directory to list or search (default \".\")."
                    },
                    "pattern": {
                        "type": "string",
                        "description": "Glob pattern such as \"**/*.ts\". Omit to return a 2-space indented directory tree."
                    },
                    "depth": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MAX_FIND_DEPTH,
                        "description": "Max directory tree depth when pattern is omitted (default 2, max 8)."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MAX_FIND_LIMIT,
                        "description": "Max entries to return (default 200, max 500)."
                    }
                },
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
            let obj = match parse_object(&call.arguments) {
                Ok(obj) => obj,
                Err(msg) => return Ok(err_text(msg)),
            };
            if let Err(msg) =
                reject_unknown_keys(obj, &["path", "pattern", "depth", "limit"], TOOL_FIND)
            {
                return Ok(err_text(msg));
            }

            let raw_path = match optional_string(obj, "path") {
                Ok(Some(p)) if p.is_empty() => {
                    return Ok(err_text("parameter `path` cannot be empty"));
                }
                Ok(Some(p)) => p,
                Ok(None) => ".".to_owned(),
                Err(msg) => return Ok(err_text(msg)),
            };
            let glob = match optional_string(obj, "pattern") {
                Ok(Some(p)) => match GlobFilter::compile(&p) {
                    Ok(compiled) => Some(compiled),
                    Err(msg) => return Ok(err_text(msg)),
                },
                Ok(None) => None,
                Err(msg) => return Ok(err_text(msg)),
            };
            let explicit_depth = obj.get("depth").is_some_and(|v| !v.is_null());
            let depth_val = match optional_positive_usize(obj, "depth", DEFAULT_FIND_DEPTH) {
                Ok(d) => d.min(MAX_FIND_DEPTH),
                Err(msg) => return Ok(err_text(msg)),
            };
            let limit = match optional_positive_usize(obj, "limit", DEFAULT_FIND_LIMIT) {
                Ok(l) => l.min(MAX_FIND_LIMIT),
                Err(msg) => return Ok(err_text(msg)),
            };

            let max_depth = if glob.is_some() && !explicit_depth {
                None
            } else {
                Some(depth_val)
            };

            run_blocking_cancellable(cancel, move |worker_cancel| {
                execute_find_sync(
                    sandbox,
                    &raw_path,
                    glob.as_ref(),
                    max_depth,
                    limit,
                    &worker_cancel,
                )
            })
            .await
        })
    }
}

fn execute_find_sync(
    sandbox: Arc<FsSandbox>,
    raw_path: &str,
    glob: Option<&GlobFilter>,
    max_depth: Option<usize>,
    limit: usize,
    cancel: &CancelToken,
) -> Result<ToolOutput, CoreError> {
    let target = match sandbox.resolve_path(raw_path) {
        Ok(t) => t,
        Err(msg) => return Ok(err_text(msg)),
    };
    let canon_dir = match sandbox.verify_existing_dir(&target) {
        Ok(d) => d,
        Err(msg) => return Ok(err_text(msg)),
    };

    if let Some(filter) = glob {
        return run_glob_mode(
            sandbox, &target, &canon_dir, filter, max_depth, limit, cancel,
        );
    }
    run_tree_mode(sandbox, &target, &canon_dir, max_depth, limit, cancel)
}

fn run_tree_mode(
    sandbox: Arc<FsSandbox>,
    target: &crate::sandbox::ResolvedTarget,
    canon_dir: &std::path::Path,
    max_depth: Option<usize>,
    limit: usize,
    cancel: &CancelToken,
) -> Result<ToolOutput, CoreError> {
    let walker = build_safe_walker(sandbox, target, canon_dir.to_path_buf(), max_depth);
    let mut lines = Vec::new();
    let mut total_bytes = 0usize;
    let mut ascii_chars = 0u64;
    let mut non_ascii_chars = 0u64;
    let mut truncated = false;

    for entry_res in walker {
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        let Ok(entry) = entry_res else {
            continue;
        };
        if entry.depth() == 0 {
            continue;
        }
        if lines.len() >= limit {
            truncated = true;
            break;
        }
        let indent = "  ".repeat(entry.depth().saturating_sub(1));
        let name = entry.file_name().to_string_lossy();
        let is_dir = entry.file_type().is_some_and(|ft| ft.is_dir());
        let formatted = if is_dir {
            format!("{indent}{name}/")
        } else {
            format!("{indent}{name}")
        };
        if !try_append_budgeted_line(
            &formatted,
            &mut lines,
            &mut total_bytes,
            &mut ascii_chars,
            &mut non_ascii_chars,
        ) {
            truncated = true;
            break;
        }
    }

    if lines.is_empty() && !truncated {
        return Ok(ok_text("[empty directory]".to_owned()));
    }
    let mut out = lines.join("\n");
    if truncated {
        out.push_str(&format!(
            "\n[truncated: showing {} entries; narrow path or depth]",
            lines.len()
        ));
    }
    Ok(ok_text(out))
}

struct MatchedFile {
    rel_path: String,
    modified: SystemTime,
}

fn run_glob_mode(
    sandbox: Arc<FsSandbox>,
    target: &crate::sandbox::ResolvedTarget,
    canon_dir: &std::path::Path,
    glob: &GlobFilter,
    max_depth: Option<usize>,
    limit: usize,
    cancel: &CancelToken,
) -> Result<ToolOutput, CoreError> {
    let walker = build_safe_walker(sandbox, target, canon_dir.to_path_buf(), max_depth);
    let mut matches = Vec::new();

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
        let display_path = output_path_for_entry(target, canon_dir, entry.path());
        let file_name = entry.file_name().to_string_lossy();
        if !glob.matches(&display_path, &file_name) {
            continue;
        }
        let modified = fs::symlink_metadata(entry.path())
            .and_then(|m| m.modified())
            .unwrap_or(UNIX_EPOCH);
        matches.push(MatchedFile {
            rel_path: display_path,
            modified,
        });
    }

    if matches.is_empty() {
        return Ok(ok_text("[no matching files]".to_owned()));
    }

    matches.sort_by(|a, b| {
        Reverse(a.modified)
            .cmp(&Reverse(b.modified))
            .then_with(|| a.rel_path.cmp(&b.rel_path))
    });

    let total = matches.len();
    let mut lines = Vec::new();
    let mut total_bytes = 0usize;
    let mut ascii_chars = 0u64;
    let mut non_ascii_chars = 0u64;

    for item in matches.into_iter().take(limit) {
        if !try_append_budgeted_line(
            &item.rel_path,
            &mut lines,
            &mut total_bytes,
            &mut ascii_chars,
            &mut non_ascii_chars,
        ) {
            break;
        }
    }

    let shown = lines.len();
    let mut out = lines.join("\n");
    if shown < total {
        out.push_str(&format!(
            "\n[truncated: showing {shown} of {total} matches; refine path or pattern]"
        ));
    }
    Ok(ok_text(out))
}

fn try_append_budgeted_line(
    line: &str,
    lines: &mut Vec<String>,
    total_bytes: &mut usize,
    ascii_chars: &mut u64,
    non_ascii_chars: &mut u64,
) -> bool {
    let sep = usize::from(!lines.is_empty());
    let next_bytes = *total_bytes + sep + line.len() + BUDGET_RESERVE_FOOTER_BYTES;
    if next_bytes > DEFAULT_READ_MAX_BYTES {
        return false;
    }
    let (raw_ascii, line_non_ascii) = count_char_classes(line);
    let line_ascii = raw_ascii + u64::from(!lines.is_empty());
    if tokens_from_char_counts(
        *ascii_chars + line_ascii + BUDGET_RESERVE_FOOTER_BYTES as u64,
        *non_ascii_chars + line_non_ascii,
    ) > DEFAULT_READ_MAX_TOKENS
    {
        return false;
    }
    *total_bytes += sep + line.len();
    *ascii_chars += line_ascii;
    *non_ascii_chars += line_non_ascii;
    lines.push(line.to_owned());
    true
}
