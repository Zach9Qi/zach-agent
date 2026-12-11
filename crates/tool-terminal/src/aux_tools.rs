//! 用户终端面板按需只读观测工具（ADR-0026 第 4 节）：
//! - `terminal_list`：按需列举用户当前在终端面板中打开的全部全局终端元数据；
//! - `terminal_read`：按需读取指定用户终端最近输出的脱敏纯文本与运行态（只读、默认放行、支持用户在设置中改为询问或拒绝）。

use std::sync::Arc;

use agent_core::{
    BoxFuture, CancelToken, CoreError, SessionAlwaysScope, Tool, ToolCallContext, ToolDefinition,
    ToolOutput, ToolPolicyMetadata, ToolProgress, ToolResultContent,
};
use serde_json::{Value, json};
use terminal_pty::{
    CommandState, CwdTrust, DEFAULT_READ_LINES, MAX_READ_LINES, PtyManager, TerminalSessionMeta,
};

use crate::error_output;
use crate::output::{MAX_OUTPUT_BYTES, truncate_formatted_text};

/// 按需列举用户当前打开的全部终端元数据的工具标准名。
pub const TOOL_TERMINAL_LIST: &str = "terminal_list";
/// 按需读取指定用户终端脱敏纯文本输出的工具标准名。
pub const TOOL_TERMINAL_READ: &str = "terminal_read";

/// 返回 2 项辅助只读终端工具的 `(工具名, 声明式策略元数据)`。
#[must_use]
pub fn builtin_terminal_aux_metadata() -> [(&'static str, ToolPolicyMetadata); 2] {
    [
        (TOOL_TERMINAL_LIST, TerminalListTool::policy_metadata_spec()),
        (TOOL_TERMINAL_READ, TerminalReadTool::policy_metadata_spec()),
    ]
}

/// 构造 2 项共享同一 `Arc<PtyManager>` 的内置用户终端只读观测工具。
#[must_use]
pub fn builtin_terminal_aux_tools(pty: Arc<PtyManager>) -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(TerminalListTool::new(Arc::clone(&pty))),
        Arc::new(TerminalReadTool::new(pty)),
    ]
}

fn ok_text(text: String) -> ToolOutput {
    ToolOutput {
        content: vec![ToolResultContent::Text(text)],
        is_error: false,
        display_text: None,
    }
}

fn parse_terminal_id(arguments: &Value) -> Result<String, String> {
    let Some(map) = arguments.as_object() else {
        return Err("工具入参必须为 JSON 对象".to_owned());
    };
    let Some(val) = map.get("terminal_id") else {
        return Err("缺少必需参数 `terminal_id`".to_owned());
    };
    let Some(raw) = val.as_str() else {
        return Err("参数 `terminal_id` 必须为字符串".to_owned());
    };
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(char::is_whitespace)
        || trimmed.chars().any(char::is_control)
    {
        return Err("参数 `terminal_id` 不能为空且不得包含空白或控制字符".to_owned());
    }
    Ok(trimmed.to_owned())
}

pub(crate) fn parse_read_args(arguments: &Value) -> Result<(String, usize), String> {
    let terminal_id = parse_terminal_id(arguments)?;
    let map = arguments.as_object().expect("已由 parse_terminal_id 校验");
    for key in map.keys() {
        if key != "terminal_id" && key != "lines" {
            return Err(format!("不支持的未知参数 `{key}`"));
        }
    }
    let lines = match map.get("lines") {
        None | Some(Value::Null) => DEFAULT_READ_LINES,
        Some(val) => {
            let Some(raw_n) = val.as_i64() else {
                return Err("参数 `lines` 必须为正整数".to_owned());
            };
            if raw_n <= 0 {
                return Err("参数 `lines` 必须大于 0".to_owned());
            }
            usize::try_from(raw_n)
                .unwrap_or(MAX_READ_LINES)
                .min(MAX_READ_LINES)
        }
    };
    Ok((terminal_id, lines))
}

fn format_command_state(state: &CommandState) -> String {
    match state {
        CommandState::Idle => "idle".to_owned(),
        CommandState::Running { .. } => "running".to_owned(),
        CommandState::Exited { exit_code } => format!("exited({exit_code})"),
    }
}

fn format_cwd_trust(trust: CwdTrust) -> &'static str {
    match trust {
        CwdTrust::Verified => "verified",
        CwdTrust::Untrusted => "untrusted",
    }
}

fn format_read_output(meta: &TerminalSessionMeta, plain_text: &str) -> String {
    let header = format!(
        "terminal_id: {}\nstate: {}\ncwd: {}\ncwd_trust: {}\nalternate_screen: {}\nawaiting_input: {}",
        meta.terminal_id,
        format_command_state(&meta.command_state),
        meta.cwd.display(),
        format_cwd_trust(meta.cwd_trust),
        meta.alternate_screen,
        meta.awaiting_input,
    );
    if plain_text.is_empty() {
        return header;
    }
    let raw = format!("{header}\noutput:\n{plain_text}");
    truncate_formatted_text(&raw, 0, MAX_OUTPUT_BYTES)
}

/// `terminal_list`：按需只读列举用户终端面板中全部全局终端元数据。
#[derive(Debug, Clone)]
pub struct TerminalListTool {
    pty: Arc<PtyManager>,
}

impl TerminalListTool {
    #[must_use]
    pub fn new(pty: Arc<PtyManager>) -> Self {
        Self { pty }
    }

    #[must_use]
    pub fn policy_metadata_spec() -> ToolPolicyMetadata {
        ToolPolicyMetadata::pure(SessionAlwaysScope::ToolName)
    }
}

impl Tool for TerminalListTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: TOOL_TERMINAL_LIST.to_owned(),
            description: "按需列举用户在终端面板中当前打开的全部终端（全局可见，返回 terminal_id、shell、cwd 与运行态）。仅在需要查看用户终端里的服务日志、构建输出或报错时调用，不要盲目轮询。".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {},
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
            let Some(map) = call.arguments.as_object() else {
                return Ok(error_output("工具入参必须为 JSON 对象".to_owned()));
            };
            if let Some(unknown) = map.keys().next() {
                return Ok(error_output(format!("不支持的未知参数 `{unknown}`")));
            }
            let metas = self.pty.list_sessions();
            let items: Vec<Value> = metas
                .into_iter()
                .map(|m| {
                    json!({
                        "terminal_id": m.terminal_id,
                        "shell": m.shell_kind.display_name(),
                        "cwd": m.cwd.to_string_lossy(),
                        "cwd_trust": format_cwd_trust(m.cwd_trust),
                        "state": format_command_state(&m.command_state),
                        "alternate_screen": m.alternate_screen,
                        "awaiting_input": m.awaiting_input,
                    })
                })
                .collect();
            let serialized = serde_json::to_string_pretty(&json!({ "terminals": items }))
                .unwrap_or_else(|_| r#"{"terminals":[]}"#.to_owned());
            Ok(ok_text(truncate_formatted_text(
                &serialized,
                0,
                MAX_OUTPUT_BYTES,
            )))
        })
    }
}

/// `terminal_read`：按需只读观测用户在终端面板中打开的指定终端（全量脱敏纯文本，禁止任何写入）。
#[derive(Debug, Clone)]
pub struct TerminalReadTool {
    pty: Arc<PtyManager>,
}

impl TerminalReadTool {
    #[must_use]
    pub fn new(pty: Arc<PtyManager>) -> Self {
        Self { pty }
    }

    #[must_use]
    pub fn policy_metadata_spec() -> ToolPolicyMetadata {
        ToolPolicyMetadata::pure(SessionAlwaysScope::ToolName)
    }
}

impl Tool for TerminalReadTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: TOOL_TERMINAL_READ.to_owned(),
            description: "按需读取用户终端面板中指定终端最近输出的脱敏纯文本与运行态（全局只读，不向终端发送输入）。请先调用 terminal_list 获取 terminal_id。".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "terminal_id": {
                        "type": "string",
                        "description": "要读取的用户终端 ID（来自 terminal_list）"
                    },
                    "lines": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MAX_READ_LINES,
                        "description": "可选：返回最近行数，默认 80，上限 400"
                    }
                },
                "required": ["terminal_id"],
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
            let (terminal_id, lines) = match parse_read_args(&call.arguments) {
                Ok(args) => args,
                Err(msg) => return Ok(error_output(msg)),
            };
            let meta = match self.pty.get_session_meta(&terminal_id) {
                Ok(meta) => meta,
                Err(err) => return Ok(error_output(err.to_string())),
            };
            match self.pty.read_plain_text(&terminal_id, Some(lines)) {
                Ok(plain) => Ok(ok_text(format_read_output(&meta, &plain))),
                Err(err) => Ok(error_output(err.to_string())),
            }
        })
    }
}
