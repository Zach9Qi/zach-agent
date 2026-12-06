//! `file_list` 内置工具：按字典序稳定遍历目录，严禁跟随目录符号链接与 Windows Directory Junction，
//! 遍历期过滤命中 `denied_path_patterns` 的文件或目录，并支持中途响应 `CancelToken`。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use agent_core::{
    BoxFuture, CancelToken, CoreError, PathArgAccess, PathArgSpec, SessionAlwaysScope, Tool,
    ToolCallContext, ToolDefinition, ToolOutput, ToolPolicyMetadata,
};
use serde_json::json;
use workspace_sandbox::SandboxError;

use crate::sandbox::{
    FsSandbox, FsSandboxConfig, err_text, is_symlink_or_reparse_link, ok_text,
    optional_positive_usize, parse_object, required_string, run_blocking_cancellable,
    strip_display_path,
};
use crate::{
    DEFAULT_LIST_LIMIT, DEFAULT_LIST_MAX_DEPTH, MAX_LIST_DEPTH, MAX_LIST_LIMIT, TOOL_FILE_LIST,
};

/// 列出工作区目录结构的内置工具。
#[derive(Debug, Clone)]
pub struct FileListTool {
    sandbox: Arc<FsSandbox>,
}

impl FileListTool {
    /// 以独立配置构造 `file_list` 工具实例。
    pub fn new(config: FsSandboxConfig) -> Result<Self, SandboxError> {
        Ok(Self {
            sandbox: Arc::new(FsSandbox::new(config)?),
        })
    }

    pub(crate) fn from_sandbox(sandbox: Arc<FsSandbox>) -> Self {
        Self { sandbox }
    }

    /// 返回 `file_list` 的声明式审批策略元数据。
    #[must_use]
    pub fn policy_metadata_spec() -> ToolPolicyMetadata {
        ToolPolicyMetadata::declared(
            vec![PathArgSpec::required("path", PathArgAccess::Read)],
            Vec::new(),
            SessionAlwaysScope::WorkspacePath,
        )
    }
}

impl Tool for FileListTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: TOOL_FILE_LIST.to_owned(),
            description: "按字典序枚举工作区目录内容（工作区根目录传 \".\"，绝不跟随符号链接与目录联接，自动跳过禁用路径）".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "目录路径（枚举工作区根目录请传 \".\"）"
                    },
                    "max_depth": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MAX_LIST_DEPTH,
                        "description": "最大递归深度（默认 2，上限 5）"
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MAX_LIST_LIMIT,
                        "description": "最多返回条目数（默认 200，上限 500）"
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

            let (raw_path, max_depth, limit) = match parse_list_args(&call.arguments) {
                Ok(parsed) => parsed,
                Err(msg) => return Ok(err_text(msg)),
            };

            run_blocking_cancellable(cancel, move |token| {
                execute_list_sync(&sandbox, &raw_path, max_depth, limit, &token)
            })
            .await
        })
    }
}

fn parse_list_args(args: &serde_json::Value) -> Result<(String, usize, usize), String> {
    let obj = parse_object(args)?;
    let path = required_string(obj, "path")?.to_owned();
    let max_depth =
        optional_positive_usize(obj, "max_depth", DEFAULT_LIST_MAX_DEPTH)?.min(MAX_LIST_DEPTH);
    let limit = optional_positive_usize(obj, "limit", DEFAULT_LIST_LIMIT)?.min(MAX_LIST_LIMIT);
    Ok((path, max_depth, limit))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryKind {
    Dir,
    File,
    Symlink,
}

struct WalkContext<'a> {
    sandbox: &'a FsSandbox,
    inside_workspace: bool,
    base_workspace_rel: &'a str,
    max_depth: usize,
    limit: usize,
    cancel: &'a CancelToken,
    entries: Vec<String>,
    truncated: bool,
}

fn execute_list_sync(
    sandbox: &FsSandbox,
    raw_path: &str,
    max_depth: usize,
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

    let canon_root = match sandbox.verify_existing_dir(&target) {
        Ok(p) => p,
        Err(reason) => return Ok(err_text(reason)),
    };

    let base_rel = target.relative_path.as_deref().unwrap_or("");
    let mut ctx = WalkContext {
        sandbox,
        inside_workspace: target.inside_workspace,
        base_workspace_rel: base_rel,
        max_depth,
        limit,
        cancel,
        entries: Vec::new(),
        truncated: false,
    };

    if let Err(err) = walk_dir_with_hook(&mut ctx, &canon_root, "", 1, &mut |_| {}) {
        return match err {
            WalkError::Cancelled => Err(CoreError::Cancelled),
            WalkError::Io(msg) => Ok(err_text(msg)),
        };
    }

    if ctx.entries.is_empty() {
        return Ok(ok_text("(空目录)".to_owned()));
    }

    let mut out = ctx.entries.join("\n");
    if ctx.truncated {
        out.push_str(&format!("\n[已截断：仅显示前 {} 项]", ctx.entries.len()));
    }
    Ok(ok_text(out))
}

#[derive(Debug, PartialEq, Eq)]
enum WalkError {
    Cancelled,
    Io(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WalkStep {
    ReadDirEntry,
    ProcessChild,
    EnterSubdir,
}

fn walk_dir_with_hook<F>(
    ctx: &mut WalkContext<'_>,
    dir_path: &Path,
    rel_prefix: &str,
    depth: usize,
    on_step: &mut F,
) -> Result<(), WalkError>
where
    F: FnMut(WalkStep),
{
    if ctx.cancel.is_cancelled() {
        return Err(WalkError::Cancelled);
    }

    let read_dir = match fs::read_dir(dir_path) {
        Ok(rd) => rd,
        Err(err) => {
            if depth == 1 {
                return Err(WalkError::Io(format!(
                    "无法读取目录 `{}`: {err}",
                    strip_display_path(dir_path).display()
                )));
            }
            // 深层子目录遇到权限不足时跳过继续，避免单目录权限阻断整体列举
            return Ok(());
        }
    };

    let mut children: Vec<(String, PathBuf)> = Vec::new();
    for item in read_dir {
        if ctx.cancel.is_cancelled() {
            return Err(WalkError::Cancelled);
        }
        let Ok(entry) = item else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        children.push((name, entry.path()));
        on_step(WalkStep::ReadDirEntry);
    }
    children.sort_by(|a, b| a.0.cmp(&b.0));

    for (name, child_path) in children {
        if ctx.cancel.is_cancelled() {
            return Err(WalkError::Cancelled);
        }

        let display_rel = if rel_prefix.is_empty() {
            name.clone()
        } else {
            format!("{rel_prefix}/{name}")
        };

        let workspace_rel = if ctx.inside_workspace {
            Some(if ctx.base_workspace_rel.is_empty() {
                display_rel.clone()
            } else {
                format!("{}/{display_rel}", ctx.base_workspace_rel)
            })
        } else {
            None
        };

        let resolved_display = strip_display_path(&child_path);
        let resolved_str = resolved_display.to_string_lossy();
        if ctx.sandbox.is_denied_path(
            ctx.inside_workspace,
            workspace_rel.as_deref(),
            &resolved_str,
        ) {
            continue;
        }

        // 严格使用 symlink_metadata，严禁跟随符号链接或 Windows Directory Junction
        let Ok(meta) = fs::symlink_metadata(&child_path) else {
            continue;
        };
        let kind = classify_entry(&child_path, &meta);

        if ctx.entries.len() >= ctx.limit {
            ctx.truncated = true;
            return Ok(());
        }

        match kind {
            EntryKind::Symlink => {
                ctx.entries.push(format!("{display_rel} [symlink]"));
                on_step(WalkStep::ProcessChild);
            }
            EntryKind::Dir => {
                ctx.entries.push(format!("{display_rel}/"));
                on_step(WalkStep::ProcessChild);
                if depth < ctx.max_depth {
                    on_step(WalkStep::EnterSubdir);
                    walk_dir_with_hook(ctx, &child_path, &display_rel, depth + 1, on_step)?;
                    if ctx.truncated {
                        return Ok(());
                    }
                }
            }
            EntryKind::File => {
                ctx.entries.push(display_rel);
                on_step(WalkStep::ProcessChild);
            }
        }
    }

    Ok(())
}

fn classify_entry(path: &Path, meta: &fs::Metadata) -> EntryKind {
    if is_symlink_or_reparse_link(path, meta) {
        EntryKind::Symlink
    } else if meta.file_type().is_dir() {
        EntryKind::Dir
    } else {
        EntryKind::File
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use agent_core::CancelSource;
    use tempfile::TempDir;

    use super::{WalkContext, WalkError, WalkStep, walk_dir_with_hook};
    use crate::sandbox::{FsSandbox, FsSandboxConfig};

    #[test]
    fn walk_dir_cancels_mid_read_dir_loop_without_scanning_all_entries() {
        let temp = TempDir::new().expect("创建临时目录失败");
        for i in 0..20 {
            fs::write(temp.path().join(format!("f_{i:02}.txt")), "x").expect("写入测试文件失败");
        }
        let sandbox = FsSandbox::new(FsSandboxConfig::new(temp.path())).expect("初始化沙箱失败");
        let cancel_source = CancelSource::new();
        let token = cancel_source.token();
        let mut ctx = WalkContext {
            sandbox: &sandbox,
            inside_workspace: true,
            base_workspace_rel: "",
            max_depth: 5,
            limit: 500,
            cancel: &token,
            entries: Vec::new(),
            truncated: false,
        };

        let mut scanned = 0usize;
        let res = walk_dir_with_hook(&mut ctx, temp.path(), "", 1, &mut |step| {
            if step == WalkStep::ReadDirEntry {
                scanned += 1;
                if scanned == 1 {
                    cancel_source.cancel();
                }
            }
        });

        assert_eq!(res, Err(WalkError::Cancelled));
        assert_eq!(scanned, 1, "read_dir 首项触发取消后必须立刻中断");
        assert!(ctx.entries.is_empty());
    }

    #[test]
    fn walk_dir_cancels_mid_children_loop_and_on_subdir_recursion() {
        let temp = TempDir::new().expect("创建临时目录失败");
        fs::create_dir_all(temp.path().join("a_dir")).expect("创建子目录失败");
        for i in 0..10 {
            fs::write(
                temp.path().join("a_dir").join(format!("sub_{i:02}.txt")),
                "x",
            )
            .expect("写入子目录文件失败");
            fs::write(temp.path().join(format!("root_{i:02}.txt")), "x")
                .expect("写入根目录文件失败");
        }
        let sandbox = FsSandbox::new(FsSandboxConfig::new(temp.path())).expect("初始化沙箱失败");

        // 1. 递归进入首个子目录前取消：应在 walk_dir 入口检查处立刻返回 Cancelled
        let cancel_subdir = CancelSource::new();
        let token_subdir = cancel_subdir.token();
        let mut ctx_subdir = WalkContext {
            sandbox: &sandbox,
            inside_workspace: true,
            base_workspace_rel: "",
            max_depth: 5,
            limit: 500,
            cancel: &token_subdir,
            entries: Vec::new(),
            truncated: false,
        };
        let res_subdir = walk_dir_with_hook(&mut ctx_subdir, temp.path(), "", 1, &mut |step| {
            if step == WalkStep::EnterSubdir {
                cancel_subdir.cancel();
            }
        });
        assert_eq!(res_subdir, Err(WalkError::Cancelled));
        assert_eq!(ctx_subdir.entries, vec!["a_dir/"]);

        // 2. 处理根目录第 1 个普通条目后取消：children 遍历循环应立刻中断，不处理剩余条目
        let cancel_child = CancelSource::new();
        let token_child = cancel_child.token();
        let mut ctx_child = WalkContext {
            sandbox: &sandbox,
            inside_workspace: true,
            base_workspace_rel: "",
            max_depth: 1,
            limit: 500,
            cancel: &token_child,
            entries: Vec::new(),
            truncated: false,
        };
        let mut processed = 0usize;
        let res_child = walk_dir_with_hook(&mut ctx_child, temp.path(), "", 1, &mut |step| {
            if step == WalkStep::ProcessChild {
                processed += 1;
                if processed == 1 {
                    cancel_child.cancel();
                }
            }
        });
        assert_eq!(res_child, Err(WalkError::Cancelled));
        assert_eq!(processed, 1, "处理首个子项后触发取消必须立刻中止遍历");
        assert_eq!(ctx_child.entries.len(), 1);
    }
}
