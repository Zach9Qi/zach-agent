//! 用户全局终端面板的合并观测工具（`terminals`）：
//! - 省略 `id`：以单行紧凑格式列举用户当前打开的全部终端面板；
//! - 传入 `id`：读取指定终端最近 `lines` 行脱敏纯文本输出与运行态（只读、默认放行、支持用户改为询问或拒绝）。

use std::sync::Arc;

use agent_core::{
    BoxFuture, CancelToken, CoreError, SessionAlwaysScope, Tool, ToolCallContext, ToolDefinition,
    ToolOutput, ToolPolicyMetadata, ToolProgress, ToolResultContent, estimate_text_tokens,
};
use serde_json::{Value, json};
use terminal_pty::{
    CommandState, CwdTrust, DEFAULT_READ_LINES, MAX_READ_LINES, PtyManager, TerminalSessionMeta,
};

use crate::error_output;
use crate::output::{
    MAX_OUTPUT_BYTES, MAX_OUTPUT_TOKENS, format_terminals_read_output, take_prefix_within_budget,
};

/// 按需列举或读取用户终端面板的工具标准名。
pub const TOOL_TERMINALS: &str = "terminals";

/// 返回用户终端观测工具的 `(工具名, 声明式策略元数据)`。
#[must_use]
pub fn builtin_terminal_aux_metadata() -> [(&'static str, ToolPolicyMetadata); 1] {
    [(TOOL_TERMINALS, TerminalsTool::policy_metadata_spec())]
}

/// 构造共享同一 `Arc<PtyManager>` 的内置用户终端只读观测工具。
#[must_use]
pub fn builtin_terminal_aux_tools(pty: Arc<PtyManager>) -> Vec<Arc<dyn Tool>> {
    vec![Arc::new(TerminalsTool::new(pty))]
}

fn ok_text(text: String) -> ToolOutput {
    ToolOutput {
        content: vec![ToolResultContent::Text(text)],
        is_error: false,
        display_text: None,
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TerminalsAction {
    List,
    Read { id: String, lines: usize },
}

pub(crate) fn parse_terminals_args(args: &Value) -> Result<TerminalsAction, String> {
    let Some(map) = args.as_object() else {
        return Err("tool arguments must be a JSON object".to_owned());
    };
    if let Some(unknown) = map.keys().find(|k| !matches!(k.as_str(), "id" | "lines")) {
        return Err(format!("unknown argument `{unknown}`"));
    }

    let id = match map.get("id") {
        None | Some(Value::Null) => None,
        Some(val) => {
            let Some(s) = val.as_str() else {
                return Err("argument `id` must be a string".to_owned());
            };
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Err("argument `id` cannot be empty".to_owned());
            }
            if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
                return Err("argument `id` cannot contain whitespace or control chars".to_owned());
            }
            Some(trimmed.to_owned())
        }
    };

    let Some(id) = id else {
        if map.get("lines").is_some_and(|v| !v.is_null()) {
            return Err("argument `lines` requires `id`".to_owned());
        }
        return Ok(TerminalsAction::List);
    };

    let lines = match map.get("lines") {
        None | Some(Value::Null) => DEFAULT_READ_LINES,
        Some(val) => {
            let Some(raw_n) = val.as_i64() else {
                return Err("argument `lines` must be a positive integer".to_owned());
            };
            if raw_n <= 0 {
                return Err("argument `lines` must be > 0".to_owned());
            }
            usize::try_from(raw_n)
                .unwrap_or(MAX_READ_LINES)
                .min(MAX_READ_LINES)
        }
    };

    Ok(TerminalsAction::Read { id, lines })
}

fn format_command_state(state: &CommandState) -> String {
    match state {
        CommandState::Idle => "idle".to_owned(),
        CommandState::Running { .. } => "running".to_owned(),
        CommandState::Exited { exit_code } => format!("exited({exit_code})"),
    }
}

fn collect_abnormal_flags(meta: &TerminalSessionMeta) -> Vec<&'static str> {
    let mut flags = Vec::new();
    if meta.awaiting_input {
        flags.push("awaiting_input");
    }
    if meta.alternate_screen {
        flags.push("alternate_screen");
    }
    if matches!(meta.cwd_trust, CwdTrust::Untrusted) {
        flags.push("untrusted_cwd");
    }
    flags
}

fn format_terminal_list(metas: &[TerminalSessionMeta]) -> String {
    if metas.is_empty() {
        return "[no open terminals]".to_owned();
    }
    let lines: Vec<String> = metas
        .iter()
        .map(|m| {
            let flags = collect_abnormal_flags(m);
            let suffix = if flags.is_empty() {
                String::new()
            } else {
                format!(" ({})", flags.join(", "))
            };
            format!(
                "{} | {} | {} | {}{}",
                m.terminal_id,
                m.shell_kind.display_name(),
                format_command_state(&m.command_state),
                m.cwd.display(),
                suffix
            )
        })
        .collect();
    let joined = lines.join("\n");
    if joined.len() <= MAX_OUTPUT_BYTES && estimate_text_tokens(&joined) <= MAX_OUTPUT_TOKENS {
        return joined;
    }
    let reserved = 48;
    let body = take_prefix_within_budget(
        &joined,
        MAX_OUTPUT_BYTES.saturating_sub(reserved),
        MAX_OUTPUT_TOKENS.saturating_sub(24),
    );
    format!("{body}\n[truncated: terminal list truncated]")
}

fn format_terminal_detail(meta: &TerminalSessionMeta, plain_text: &str) -> String {
    let flags = collect_abnormal_flags(meta);
    let suffix = if flags.is_empty() {
        String::new()
    } else {
        format!(" [{}]", flags.join(", "))
    };
    let header = format!(
        "id={} state={} cwd={}{}",
        meta.terminal_id,
        format_command_state(&meta.command_state),
        meta.cwd.display(),
        suffix
    );
    format_terminals_read_output(&header, plain_text)
}

/// `terminals`：按需只读列举或读取用户终端面板输出。
#[derive(Debug, Clone)]
pub struct TerminalsTool {
    pty: Arc<PtyManager>,
}

impl TerminalsTool {
    #[must_use]
    pub fn new(pty: Arc<PtyManager>) -> Self {
        Self { pty }
    }

    #[must_use]
    pub fn policy_metadata_spec() -> ToolPolicyMetadata {
        ToolPolicyMetadata::pure(SessionAlwaysScope::ToolName)
    }
}

impl Tool for TerminalsTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: TOOL_TERMINALS.to_owned(),
            description:
                "Inspect user terminal panels: omit id to list all; pass id to read recent lines."
                    .to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "id": {
                        "type": "string",
                        "description": "Terminal ID to read; omit to list all open panels."
                    },
                    "lines": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MAX_READ_LINES,
                        "description": "Recent screen lines to return when id is given (default 80)."
                    }
                },
                "additionalProperties": false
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
        _progress: ToolProgress,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(CoreError::Cancelled);
            }
            let action = match parse_terminals_args(&call.arguments) {
                Ok(action) => action,
                Err(msg) => return Ok(error_output(msg)),
            };

            match action {
                TerminalsAction::List => {
                    let metas = self.pty.list_sessions();
                    Ok(ok_text(format_terminal_list(&metas)))
                }
                TerminalsAction::Read { id, lines } => {
                    let meta = match self.pty.get_session_meta(&id) {
                        Ok(meta) => meta,
                        Err(err) => return Ok(error_output(err.to_string())),
                    };
                    match self.pty.read_plain_text(&id, Some(lines)) {
                        Ok(plain) => Ok(ok_text(format_terminal_detail(&meta, &plain))),
                        Err(err) => Ok(error_output(err.to_string())),
                    }
                }
            }
        })
    }
}
