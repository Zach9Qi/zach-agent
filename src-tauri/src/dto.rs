//! IPC 传输 DTO、事件脱敏投影与结构化错误映射（契约见 ADR-0010 第 2 节）。

use std::fmt;

use agent_core::{
    AgentEvent, CoreError, ModelStreamEvent, SecretString, StreamBlockDelta, TokenUsage,
};
use provider_anthropic::AuthMode;
use serde::{Deserialize, Serialize};

/// 宿主机平台标识，前端据此切换 macOS 原生交通灯留白与 Windows/Linux 自绘三键。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlatformDto {
    Macos,
    Windows,
    Linux,
}

impl PlatformDto {
    /// 返回当前编译目标对应的宿主机平台。
    #[must_use]
    pub const fn current() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self::Macos
        }
        #[cfg(target_os = "windows")]
        {
            Self::Windows
        }
        #[cfg(target_os = "linux")]
        {
            Self::Linux
        }
    }
}

/// 上游认证头模式 DTO（与 `provider_anthropic::AuthMode` 一一对应）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthModeDto {
    #[default]
    ApiKey,
    Bearer,
}

impl From<AuthModeDto> for AuthMode {
    fn from(value: AuthModeDto) -> Self {
        match value {
            AuthModeDto::ApiKey => Self::ApiKey,
            AuthModeDto::Bearer => Self::Bearer,
        }
    }
}

impl From<AuthMode> for AuthModeDto {
    fn from(value: AuthMode) -> Self {
        match value {
            AuthMode::ApiKey => Self::ApiKey,
            AuthMode::Bearer => Self::Bearer,
        }
    }
}

/// 运行时非敏感状态摘要，绝不含任何密钥明文。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeStatusDto {
    pub platform: PlatformDto,
    pub provider: String,
    pub model: String,
    pub base_url: String,
    pub auth_mode: AuthModeDto,
    pub api_key_configured: bool,
}

/// 保存连接配置与凭据的入参。
///
/// `api_key` 直接反序列化为 `SecretString` 并在析构时清零；手写 `Debug` 强制输出 `[REDACTED]`。
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveConnectionConfigInput {
    pub model: String,
    pub base_url: String,
    pub auth_mode: AuthModeDto,
    #[serde(default)]
    pub api_key: Option<SecretString>,
    #[serde(default)]
    pub clear_api_key: bool,
}

impl fmt::Debug for SaveConnectionConfigInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SaveConnectionConfigInput")
            .field("model", &self.model)
            .field("base_url", &self.base_url)
            .field("auth_mode", &self.auth_mode)
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .field("clear_api_key", &self.clear_api_key)
            .finish()
    }
}

/// 发起单轮对话的入参。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SendMessageInput {
    #[serde(default)]
    pub session_id: Option<String>,
    pub content: String,
}

/// `send_message` 立即返回的启动确认。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartRunAck {
    pub session_id: String,
    pub run_id: String,
}

/// 取消指定会话当前运行的入参。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelRunInput {
    pub session_id: String,
    #[serde(default)]
    pub run_id: Option<String>,
}

/// `cancel_run` 的幂等应答。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CancelRunAck {
    pub accepted: bool,
}

/// 面向前端的稳定错误码枚举。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum IpcErrorCode {
    InvalidInput,
    MissingApiKey,
    CredentialError,
    RunAlreadyActive,
    ProviderError,
    StorageError,
    InternalError,
}

/// 经脱敏的结构化 IPC 错误。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IpcError {
    pub code: IpcErrorCode,
    pub message: String,
    pub retryable: bool,
}

impl IpcError {
    #[must_use]
    pub fn invalid_input(message: impl Into<String>) -> Self {
        Self {
            code: IpcErrorCode::InvalidInput,
            message: redact_sensitive_text(&message.into()),
            retryable: false,
        }
    }

    #[must_use]
    pub fn missing_api_key(message: impl Into<String>) -> Self {
        Self {
            code: IpcErrorCode::MissingApiKey,
            message: redact_sensitive_text(&message.into()),
            retryable: false,
        }
    }

    #[must_use]
    pub fn run_already_active(message: impl Into<String>) -> Self {
        Self {
            code: IpcErrorCode::RunAlreadyActive,
            message: redact_sensitive_text(&message.into()),
            retryable: false,
        }
    }

    #[must_use]
    pub fn storage_error(message: impl Into<String>) -> Self {
        Self {
            code: IpcErrorCode::StorageError,
            message: redact_sensitive_text(&message.into()),
            retryable: false,
        }
    }

    #[must_use]
    pub fn internal_error(message: impl Into<String>) -> Self {
        Self {
            code: IpcErrorCode::InternalError,
            message: redact_sensitive_text(&message.into()),
            retryable: false,
        }
    }
}

/// 归一化 Token 用量 DTO。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenUsageDto {
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_creation_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u64>,
}

impl From<TokenUsage> for TokenUsageDto {
    fn from(usage: TokenUsage) -> Self {
        Self {
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cache_read_tokens: usage.cache_read_tokens,
            cache_creation_tokens: usage.cache_creation_tokens,
            reasoning_tokens: usage.reasoning_tokens,
            total_tokens: usage.total_tokens,
        }
    }
}

/// 单轮运行的终态分类 DTO。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunFinishedOutcomeDto {
    Completed,
    Cancelled,
    MaxStepsExceeded,
    Failed,
}

/// 经脱敏投影后的对话流事件体（不包含任何 `ReasoningOpaque` 或 `ModelCompleted`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ChatStreamEvent {
    RunStarted,
    StepStarted {
        step_index: u32,
    },
    TextDelta {
        step_index: u32,
        block_index: u32,
        delta: String,
    },
    ThinkingDelta {
        step_index: u32,
        block_index: u32,
        delta: String,
    },
    StepFinished {
        step_index: u32,
    },
    RunFinished {
        outcome: RunFinishedOutcomeDto,
        usage: TokenUsageDto,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<IpcError>,
    },
}

/// 通过 `tauri::ipc::Channel` 下发的对话流事件信封。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatStreamEnvelope {
    pub session_id: String,
    pub run_id: String,
    pub seq: u64,
    #[serde(flatten)]
    pub event: ChatStreamEvent,
}

/// 将内核 `AgentEvent` 投影为可安全下发前端的 `ChatStreamEvent`。
///
/// 显式过滤：
/// - `AgentEvent::RunFinished`：由后台任务在释放 `RunRegistry` 锁后统一构造并发送唯一终态；
/// - `AgentEvent::ModelCompleted`、`ThinkingOpaque` 与 `RedactedThinking`：包含协议签名/密文，严禁出 Rust。
#[must_use]
pub fn project_agent_event(event: &AgentEvent) -> Option<ChatStreamEvent> {
    match event {
        AgentEvent::RunStarted { .. } => Some(ChatStreamEvent::RunStarted),
        AgentEvent::StepStarted { step_index, .. } => Some(ChatStreamEvent::StepStarted {
            step_index: *step_index,
        }),
        AgentEvent::ModelStream {
            step_index,
            event:
                ModelStreamEvent::BlockDelta {
                    index,
                    delta: StreamBlockDelta::Text(text),
                },
            ..
        } => Some(ChatStreamEvent::TextDelta {
            step_index: *step_index,
            block_index: *index,
            delta: text.clone(),
        }),
        AgentEvent::ModelStream {
            step_index,
            event:
                ModelStreamEvent::BlockDelta {
                    index,
                    delta: StreamBlockDelta::Thinking(text),
                },
            ..
        } => Some(ChatStreamEvent::ThinkingDelta {
            step_index: *step_index,
            block_index: *index,
            delta: text.clone(),
        }),
        AgentEvent::StepFinished { step_index, .. } => Some(ChatStreamEvent::StepFinished {
            step_index: *step_index,
        }),
        AgentEvent::ModelStream { .. }
        | AgentEvent::ModelCompleted { .. }
        | AgentEvent::ToolCallStarted { .. }
        | AgentEvent::ApprovalRequested { .. }
        | AgentEvent::ApprovalResolved { .. }
        | AgentEvent::ToolCallFinished { .. }
        | AgentEvent::RunFinished { .. } => None,
    }
}

/// 将 `CoreError` 映射为结构化 `IpcError`，并在传输边界执行二次密钥擦除。
#[must_use]
pub fn to_ipc_error(err: &CoreError) -> IpcError {
    match err {
        CoreError::InvalidInput { message } => IpcError {
            code: IpcErrorCode::InvalidInput,
            message: redact_sensitive_text(message),
            retryable: false,
        },
        CoreError::Credential { message } => IpcError {
            code: IpcErrorCode::CredentialError,
            message: redact_sensitive_text(message),
            retryable: false,
        },
        CoreError::Provider { retryable, .. } => IpcError {
            code: IpcErrorCode::ProviderError,
            message: redact_sensitive_text(&err.to_string()),
            retryable: *retryable,
        },
        CoreError::Storage { message } => IpcError {
            code: IpcErrorCode::StorageError,
            message: redact_sensitive_text(message),
            retryable: false,
        },
        CoreError::Tool { .. }
        | CoreError::Context { .. }
        | CoreError::PolicyDenied { .. }
        | CoreError::Cancelled
        | CoreError::MaxStepsExceeded { .. }
        | CoreError::Internal { .. } => IpcError {
            code: IpcErrorCode::InternalError,
            message: redact_sensitive_text(&err.to_string()),
            retryable: false,
        },
    }
}

/// 二次擦除文本中可能残留的 `sk-`、`Bearer `、`x-api-key`、`authorization` 等敏感片段。
#[must_use]
pub fn redact_sensitive_text(input: &str) -> String {
    let mut result = redact_sk_tokens(input);
    // 先擦除带键值前缀（允许引号包裹键名与冒号/等号间带空白，以及 `Authorization: Bearer/Basic "..."`），
    // 再擦除独立 `Bearer <token>` / `Bearer "<token>"`。
    result = redact_key_value_secret(&result, "authorization", true);
    result = redact_key_value_secret(&result, "x-api-key", false);
    result = redact_bearer_secret(&result);
    result
}

fn is_sk_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')
}

fn redact_sk_tokens(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        let boundary_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        if boundary_ok && bytes[i..].starts_with(b"sk-") {
            let mut end = i + 3;
            while end < bytes.len() && is_sk_token_char(bytes[end]) {
                end += 1;
            }
            if end - (i + 3) >= 6 {
                out.push_str("[REDACTED]");
                i = end;
                continue;
            }
        }
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// 擦除位于 `i` 处的带引号值或非引号令牌，返回消费后的新字节位置。
fn consume_secret_value(bytes: &[u8], mut i: usize, out: &mut String) -> usize {
    if i < bytes.len() && matches!(bytes[i], b'"' | b'\'') {
        let quote = bytes[i];
        out.push(quote as char);
        i += 1;
        let start = i;
        while i < bytes.len() && bytes[i] != quote {
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                i += 2;
            } else {
                i += 1;
            }
        }
        if i > start {
            out.push_str("[REDACTED]");
        }
        if i < bytes.len() && bytes[i] == quote {
            out.push(quote as char);
            i += 1;
        }
        return i;
    }

    let start = i;
    while i < bytes.len()
        && !bytes[i].is_ascii_whitespace()
        && !matches!(bytes[i], b'"' | b'\'' | b',' | b'}' | b')' | b']' | b';')
    {
        i += 1;
    }
    if i > start {
        out.push_str("[REDACTED]");
    }
    i
}

/// 匹配 `<key> <ws>* (:|=)` 或 `("<key>"|'<key>') <ws>* (:|=)` 并返回分隔符后的字节位置。
fn match_key_separator(lower_bytes: &[u8], i: usize, key_lower: &[u8]) -> Option<usize> {
    let mut cursor = i;
    if matches!(lower_bytes.get(cursor), Some(b'"' | b'\'')) {
        let quote = lower_bytes[cursor];
        cursor += 1;
        if !lower_bytes[cursor..].starts_with(key_lower) {
            return None;
        }
        cursor += key_lower.len();
        if lower_bytes.get(cursor) != Some(&quote) {
            return None;
        }
        cursor += 1;
    } else {
        let boundary_ok = i == 0 || !lower_bytes[i - 1].is_ascii_alphanumeric();
        if !boundary_ok || !lower_bytes[cursor..].starts_with(key_lower) {
            return None;
        }
        cursor += key_lower.len();
    }

    while cursor < lower_bytes.len() && matches!(lower_bytes[cursor], b' ' | b'\t') {
        cursor += 1;
    }
    if matches!(lower_bytes.get(cursor), Some(b':' | b'=')) {
        Some(cursor + 1)
    } else {
        None
    }
}

fn redact_key_value_secret(input: &str, key_lower: &str, is_auth_header: bool) -> String {
    // 仅转换 ASCII 大小写，保证与原串字节长度和 UTF-8 字符边界严格一致。
    let lower = input.to_ascii_lowercase();
    let lower_bytes = lower.as_bytes();
    let bytes = input.as_bytes();
    let key_bytes = key_lower.as_bytes();

    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if let Some(after_sep) = match_key_separator(lower_bytes, i, key_bytes) {
            out.push_str(&input[i..after_sep]);
            i = after_sep;
            while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
                out.push(bytes[i] as char);
                i += 1;
            }

            // `authorization: Bearer <val>` / `authorization: Basic <val>`（含引号包裹值）跳过方案名后再擦除值段。
            if is_auth_header
                && (lower_bytes[i..].starts_with(b"bearer ")
                    || lower_bytes[i..].starts_with(b"bearer\t")
                    || lower_bytes[i..].starts_with(b"basic ")
                    || lower_bytes[i..].starts_with(b"basic\t"))
            {
                let scheme_len = if lower_bytes[i..].starts_with(b"bearer") {
                    7
                } else {
                    6
                };
                i += scheme_len;
                while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
                    i += 1;
                }
            }

            i = consume_secret_value(bytes, i, &mut out);
            continue;
        }
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn redact_bearer_secret(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let lower_bytes = lower.as_bytes();
    let bytes = input.as_bytes();

    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        let boundary_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        if boundary_ok
            && (lower_bytes[i..].starts_with(b"bearer ")
                || lower_bytes[i..].starts_with(b"bearer\t"))
        {
            out.push_str(&input[i..i + 7]);
            i += 7;
            while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
                out.push(bytes[i] as char);
                i += 1;
            }
            i = consume_secret_value(bytes, i, &mut out);
            continue;
        }
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}
