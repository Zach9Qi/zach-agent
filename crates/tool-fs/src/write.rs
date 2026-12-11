use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use agent_core::{
    CancelToken, CoreError, FileSnapshotPreState, PathArgAccess, PathArgSpec, SessionAlwaysScope,
    Tool, ToolCallContext, ToolDefinition, ToolOutput, ToolPolicyMetadata, ToolProgress,
    ToolResultContent,
};
use serde_json::json;

use crate::diff::build_display_diff_json;
use crate::helpers::{
    capture_file_pre_state, count_lines, display_rel_or_abs, err_text, normalize_to_lf,
    parse_object, reject_unknown_keys, required_string, run_blocking_cancellable,
};
use crate::sandbox::FsSandbox;
use crate::{FsSandboxConfig, SandboxError, TOOL_WRITE};

/// `write` 单次允许写入的最大内容字节数（2 MiB）。
pub const MAX_WRITE_CONTENT_BYTES: usize = 2 * 1024 * 1024;
/// 变更前文件快照保留上限（2 MiB，超出登记 `Oversized`）。
pub const MAX_SNAPSHOT_FILE_BYTES: usize = 2 * 1024 * 1024;
/// 覆写生成 UI 结构化 Diff 的单文件大小上限（256 KiB）。
pub const MAX_WRITE_DIFF_BYTES: usize = 256 * 1024;

/// 创建或覆写工作区 UTF-8 文件（自动创建缺失父目录、写入前记录回退快照）。
pub struct WriteTool {
    sandbox: Arc<FsSandbox>,
}

impl std::fmt::Debug for WriteTool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WriteTool").finish_non_exhaustive()
    }
}

impl WriteTool {
    pub fn new(config: FsSandboxConfig) -> Result<Self, SandboxError> {
        Ok(Self::with_sandbox(Arc::new(FsSandbox::new(config)?)))
    }

    #[must_use]
    pub(crate) fn with_sandbox(sandbox: Arc<FsSandbox>) -> Self {
        Self { sandbox }
    }
}

impl Tool for WriteTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: TOOL_WRITE.to_owned(),
            description: "Create or overwrite a UTF-8 file (creates parent dirs, max 2 MiB)."
                .to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "File path (workspace-relative or absolute)."
                    },
                    "content": {
                        "type": "string",
                        "description": "Full UTF-8 content to write."
                    }
                },
                "required": ["path", "content"],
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
            if let Err(msg) = reject_unknown_keys(obj, &["path", "content"], TOOL_WRITE) {
                return Ok(err_text(msg));
            }
            let raw_path = match required_string(obj, "path") {
                Ok(v) => v.to_owned(),
                Err(msg) => return Ok(err_text(msg)),
            };
            let content = match required_string(obj, "content") {
                Ok(v) => v.to_owned(),
                Err(msg) => return Ok(err_text(msg)),
            };
            if content.len() > MAX_WRITE_CONTENT_BYTES {
                return Ok(err_text(format!(
                    "content exceeds {MAX_WRITE_CONTENT_BYTES}B limit ({}B)",
                    content.len()
                )));
            }

            run_blocking_cancellable(cancel, move |worker_cancel| {
                execute_write_sync(&sandbox, &raw_path, &content, &worker_cancel)
            })
            .await
        })
    }
}

fn execute_write_sync(
    sandbox: &FsSandbox,
    raw_path: &str,
    content: &str,
    cancel: &CancelToken,
) -> Result<ToolOutput, CoreError> {
    let target = match sandbox.resolve_path(raw_path) {
        Ok(t) => t,
        Err(msg) => return Ok(err_text(msg)),
    };
    if let Err(msg) = sandbox.verify_writable(&target) {
        return Ok(err_text(msg));
    }
    let created_parents = match sandbox.create_missing_parents_safely(&target) {
        Ok(parents) => parents,
        Err(msg) => return Ok(err_text(msg)),
    };
    let write_path = match sandbox.verify_before_write(&target) {
        Ok(p) => p,
        Err(msg) => return Ok(err_text(msg)),
    };

    let capture_limit = if sandbox.has_snapshot_recorder() {
        MAX_SNAPSHOT_FILE_BYTES
    } else {
        MAX_WRITE_DIFF_BYTES
    };
    let pre_state = match capture_file_pre_state(&write_path, capture_limit, cancel)? {
        Ok(state) => state,
        Err(msg) => return Ok(err_text(msg)),
    };

    if cancel.is_cancelled() {
        return Err(CoreError::Cancelled);
    }

    if let Err(msg) = write_file_bytes(&write_path, content.as_bytes()) {
        return Ok(err_text(msg));
    }

    let rel = display_rel_or_abs(target.relative_path.as_deref(), &write_path);
    let after_lf = normalize_to_lf(content);
    let lines = count_lines(&after_lf);
    let bytes = content.len();

    let (model_text, display_text) = match &pre_state {
        FileSnapshotPreState::Absent => (format!("created {rel} ({lines}L, {bytes}B)"), None),
        FileSnapshotPreState::Bytes(prev_bytes)
            if prev_bytes.len() <= MAX_WRITE_DIFF_BYTES
                && content.len() <= MAX_WRITE_DIFF_BYTES =>
        {
            if let Ok(prev_str) = std::str::from_utf8(prev_bytes)
                && let Some((added, removed, diff_json)) =
                    build_display_diff_json(&normalize_to_lf(prev_str), &after_lf)
            {
                (
                    format!("wrote {rel} ({lines}L, {bytes}B, +{added}/-{removed})"),
                    diff_json,
                )
            } else {
                (format!("wrote {rel} ({lines}L, {bytes}B)"), None)
            }
        }
        _ => (format!("wrote {rel} ({lines}L, {bytes}B)"), None),
    };

    sandbox.record_snapshot(&target, pre_state, created_parents)?;

    Ok(ToolOutput {
        content: vec![ToolResultContent::Text(model_text)],
        is_error: false,
        display_text,
    })
}

fn write_file_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file = File::create(path).map_err(|err| format!("failed to write file: {err}"))?;
    file.write_all(bytes)
        .map_err(|err| format!("failed to write file bytes: {err}"))?;
    file.flush()
        .map_err(|err| format!("failed to flush file: {err}"))?;
    Ok(())
}
