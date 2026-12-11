//! 按安全语义拆分的 4 项内置终端只读/中断工具（ADR-0026 第 4 节）：
//! - `terminal_list`：列举当前会话 Agent 终端及当前会话关联/全局 User 终端；
//! - `terminal_read`：读取当前会话 Agent 终端脱敏纯文本（默认放行、`SessionAlwaysScope::ToolName`）；
//! - `terminal_read_user`：读取当前会话关联/全局 User 终端脱敏纯文本（默认 `Ask` 且 `SessionAlwaysScope::Disabled` 禁升级始终允许）；
//! - `terminal_interrupt`：中断当前会话 Agent 终端（`force = false` 发 Ctrl+C，`force = true` 强杀并关闭）。

use std::sync::Arc;

use agent_core::{
    BoxFuture, CancelToken, CoreError, SessionAlwaysScope, Tool, ToolCallContext, ToolDefinition,
    ToolOutput, ToolPolicyMetadata, ToolProgress, ToolResultContent,
};
use serde_json::{Value, json};
use terminal_pty::{
    CommandState, CwdTrust, DEFAULT_READ_LINES, MAX_READ_LINES, PtyError, PtyManager, TerminalRole,
    TerminalSessionMeta,
};

use crate::error_output;
use crate::output::{MAX_OUTPUT_BYTES, truncate_formatted_text};

/// 列举当前会话可见终端元数据的工具标准名。
pub const TOOL_TERMINAL_LIST: &str = "terminal_list";
/// 读取当前会话 `Agent` 托管终端输出的工具标准名。
pub const TOOL_TERMINAL_READ: &str = "terminal_read";
/// 读取当前会话关联或全局 `User` 交互终端输出的工具标准名（默认 `Ask` 且禁止升级“始终允许”）。
pub const TOOL_TERMINAL_READ_USER: &str = "terminal_read_user";
/// 中断当前会话 `Agent` 托管终端的工具标准名。
pub const TOOL_TERMINAL_INTERRUPT: &str = "terminal_interrupt";

/// 返回 4 项辅助终端工具的 `(工具名, 声明式策略元数据)`。
#[must_use]
pub fn builtin_terminal_aux_metadata() -> [(&'static str, ToolPolicyMetadata); 4] {
    [
        (TOOL_TERMINAL_LIST, TerminalListTool::policy_metadata_spec()),
        (TOOL_TERMINAL_READ, TerminalReadTool::policy_metadata_spec()),
        (
            TOOL_TERMINAL_READ_USER,
            TerminalReadUserTool::policy_metadata_spec(),
        ),
        (
            TOOL_TERMINAL_INTERRUPT,
            TerminalInterruptTool::policy_metadata_spec(),
        ),
    ]
}

/// 构造 4 项共享同一 `Arc<PtyManager>` 的内置终端只读/中断工具。
#[must_use]
pub fn builtin_terminal_aux_tools(pty: Arc<PtyManager>) -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(TerminalListTool::new(Arc::clone(&pty))),
        Arc::new(TerminalReadTool::new(Arc::clone(&pty))),
        Arc::new(TerminalReadUserTool::new(Arc::clone(&pty))),
        Arc::new(TerminalInterruptTool::new(pty)),
    ]
}

fn ok_text(text: String) -> ToolOutput {
    ToolOutput {
        content: vec![ToolResultContent::Text(text)],
        is_error: false,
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

fn format_role(role: TerminalRole) -> &'static str {
    match role {
        TerminalRole::Agent => "agent",
        TerminalRole::User => "user",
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
        "terminal_id: {}\nrole: {}\nstate: {}\ncwd: {}\ncwd_trust: {}\nalternate_screen: {}\nawaiting_input: {}",
        meta.terminal_id,
        format_role(meta.role),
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

/// `terminal_list`：只读列举当前会话可见的终端元数据。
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
            description: "列举当前对话会话可见的内置终端列表（包含本会话 Agent 终端与本会话关联/全局用户终端元数据），不暴露其他会话终端。".to_owned(),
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
            if !call.arguments.is_object() {
                return Ok(error_output("工具入参必须为 JSON 对象".to_owned()));
            }
            let metas = self.pty.list_sessions(Some(&call.session_id));
            let items: Vec<Value> = metas
                .into_iter()
                .map(|m| {
                    let scope = if m.session_id.is_some() {
                        "session"
                    } else {
                        "global"
                    };
                    json!({
                        "terminal_id": m.terminal_id,
                        "role": format_role(m.role),
                        "scope": scope,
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

/// `terminal_read`：只读观测当前会话 `Agent` 托管终端的脱敏纯文本与运行态。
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
            description: "读取当前对话会话下指定 Agent 托管终端的脱敏纯文本输出与运行态（仅限 Agent 终端；读取用户终端请使用 terminal_read_user）。".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "terminal_id": {
                        "type": "string",
                        "description": "要读取的当前会话 Agent 托管终端 ID"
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
            if meta.role != TerminalRole::Agent {
                return Ok(error_output(
                    "terminal_read 仅允许读取当前会话的 Agent 托管终端；读取用户终端请使用 terminal_read_user"
                        .to_owned(),
                ));
            }
            if meta.session_id.as_deref() != Some(call.session_id.as_str()) {
                return Ok(error_output(
                    "拒绝跨会话读取终端：目标终端不属于当前对话会话".to_owned(),
                ));
            }
            match self.pty.read_plain_text(&terminal_id, Some(lines)) {
                Ok(plain) => Ok(ok_text(format_read_output(&meta, &plain))),
                Err(err) => Ok(error_output(err.to_string())),
            }
        })
    }
}

/// `terminal_read_user`：只读观测当前会话关联或全局 `User` 交互终端（默认 `Ask` 且禁止升级为会话“始终允许”）。
#[derive(Debug, Clone)]
pub struct TerminalReadUserTool {
    pty: Arc<PtyManager>,
}

impl TerminalReadUserTool {
    #[must_use]
    pub fn new(pty: Arc<PtyManager>) -> Self {
        Self { pty }
    }

    #[must_use]
    pub fn policy_metadata_spec() -> ToolPolicyMetadata {
        ToolPolicyMetadata::pure(SessionAlwaysScope::Disabled)
    }
}

impl Tool for TerminalReadUserTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: TOOL_TERMINAL_READ_USER.to_owned(),
            description: "在人工确认后读取当前会话关联或全局用户交互终端的脱敏纯文本输出（禁止跨其他会话读取，且严禁升级为始终允许）。".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "terminal_id": {
                        "type": "string",
                        "description": "要读取的当前会话关联或全局用户终端 ID"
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
            if meta.role != TerminalRole::User {
                return Ok(error_output(
                    "terminal_read_user 仅允许读取用户终端；读取 Agent 托管终端请使用 terminal_read"
                        .to_owned(),
                ));
            }
            if let Some(bound_sid) = meta.session_id.as_deref()
                && bound_sid != call.session_id
            {
                return Ok(error_output(
                    "拒绝跨会话读取终端：目标用户终端绑定在其他对话会话".to_owned(),
                ));
            }
            match self.pty.read_plain_text(&terminal_id, Some(lines)) {
                Ok(plain) => Ok(ok_text(format_read_output(&meta, &plain))),
                Err(err) => Ok(error_output(err.to_string())),
            }
        })
    }
}

/// `terminal_interrupt`：中断当前会话 `Agent` 托管终端中的运行任务（`force = false` 发 Ctrl+C，`force = true` 强杀并关闭）。
#[derive(Debug, Clone)]
pub struct TerminalInterruptTool {
    pty: Arc<PtyManager>,
}

impl TerminalInterruptTool {
    #[must_use]
    pub fn new(pty: Arc<PtyManager>) -> Self {
        Self { pty }
    }

    #[must_use]
    pub fn policy_metadata_spec() -> ToolPolicyMetadata {
        ToolPolicyMetadata::pure(SessionAlwaysScope::ToolName)
    }
}

impl Tool for TerminalInterruptTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: TOOL_TERMINAL_INTERRUPT.to_owned(),
            description: "中断当前对话会话的 Agent 托管终端（force=false 发送 Ctrl+C，force=true 强制终止进程树并关闭该终端；严禁操作用户终端或跨会话终端）。".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "terminal_id": {
                        "type": "string",
                        "description": "要中断的当前会话 Agent 托管终端 ID"
                    },
                    "force": {
                        "type": "boolean",
                        "description": "可选：默认 false 发送 Ctrl+C；为 true 时强制终止进程树并关闭终端"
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
            let terminal_id = match parse_terminal_id(&call.arguments) {
                Ok(id) => id,
                Err(msg) => return Ok(error_output(msg)),
            };
            let force = match call.arguments.as_object().and_then(|m| m.get("force")) {
                None | Some(Value::Null) => false,
                Some(Value::Bool(b)) => *b,
                Some(_) => return Ok(error_output("参数 `force` 必须为布尔值".to_owned())),
            };
            let meta = match self.pty.get_session_meta(&terminal_id) {
                Ok(meta) => meta,
                Err(err) => return Ok(error_output(err.to_string())),
            };
            if meta.role != TerminalRole::Agent {
                return Ok(error_output(
                    "拒绝中断用户交互终端：terminal_interrupt 仅允许操作当前会话的 Agent 托管终端"
                        .to_owned(),
                ));
            }
            if meta.session_id.as_deref() != Some(call.session_id.as_str()) {
                return Ok(error_output(
                    "拒绝跨会话中断终端：目标终端不属于当前对话会话".to_owned(),
                ));
            }
            let pty = Arc::clone(&self.pty);
            let tid_owned = terminal_id.clone();
            let res = tokio::task::spawn_blocking(move || pty.interrupt(&tid_owned, force))
                .await
                .map_err(|err| CoreError::Tool {
                    tool_name: TOOL_TERMINAL_INTERRUPT.to_owned(),
                    message: format!("中断终端后台任务异常中止: {err}"),
                })?;

            match res {
                Ok(()) => {
                    let msg = if force {
                        format!("已强制终止进程树并关闭 Agent 终端 `{terminal_id}`")
                    } else {
                        format!("已向 Agent 终端 `{terminal_id}` 发送中断信号（Ctrl+C）")
                    };
                    Ok(ok_text(msg))
                }
                Err(
                    PtyError::NotFound(m)
                    | PtyError::Exited(m)
                    | PtyError::InvalidInput(m)
                    | PtyError::RoleMismatch(m)
                    | PtyError::Busy(m)
                    | PtyError::LimitExceeded(m),
                ) => Ok(error_output(m)),
                Err(PtyError::Io(m)) => Err(CoreError::Tool {
                    tool_name: TOOL_TERMINAL_INTERRUPT.to_owned(),
                    message: m,
                }),
            }
        })
    }
}
