#![forbid(unsafe_code)]
//! `provider-common`：多协议模型适配器共享的传输、重试、错误脱敏与 SSE 切行基础设施（见 ADR-0020 第 2 节）。
//!
//! 职责边界：
//! - 统一模型标识归一化（`MAX_MODEL_ID_CHARS` / `normalize_model_id`）；
//! - 统一 HTTP 客户端构造、指数退避、`Retry-After`、有界响应体读取与重试循环；
//! - 统一多态错误信封映射（兼容 Anthropic 与 OpenAI 字符串/数值 `code`）、瞬态状态码白名单与基于 `security-redact` 的错误脱敏；
//! - 统一 `SseLineFramer` 切行/EOF 断流语义与 `spawn_sse_stream` / `ChannelEventStream`（带 `Drop` 任务中止与 `active_secret` 透传擦除）。

mod client;
mod encode;
mod error;
mod http;
mod sse;
#[cfg(feature = "test-support")]
pub mod test_support;
mod wire;

use std::time::Duration;

pub use crate::client::{
    ProviderRequestContext, build_bearer_headers, fetch_openai_models, open_json_sse_stream,
    prepare_authenticated_headers,
};
pub use crate::encode::{
    encode_image_url, normalize_tool_use_input_value, render_tool_result_text,
    serialize_tool_use_arguments, validate_request_basics,
};
pub use crate::error::{
    CONTEXT_LENGTH_EXCEEDED_CODE, HttpErrorDetail, HttpErrorEnvelope,
    build_normalized_provider_error, is_context_window_exceeded_error, is_retryable_status,
    map_http_error, map_transport_error, models_timeout_error, redact_message,
    value_to_code_string,
};
pub use crate::http::{
    BoundedGetOptions, MAX_ERROR_BODY_BYTES, MAX_RETRY_AFTER_SECS, RetryConfig,
    active_secret_from_credential, apply_extra_headers, backoff_delay, build_default_client,
    cancellable_sleep, cancellable_sleep_until, fetch_get_bounded_with_retry,
    insert_bearer_auth_header, insert_x_api_key_auth_header, load_required_secret,
    parse_retry_after, read_bounded_body, read_error_body, read_error_body_with_deadline,
    send_post_stream_with_retry, validate_base_url_non_empty,
};
pub use crate::sse::{
    ChannelEventStream, InvalidUtf8Error, SseEventDecoder, SseFrame, SseLineFramer,
    invalid_sse_json_error, invalid_utf8_error, spawn_sse_stream, stream_disconnected_error,
};
pub use crate::wire::{
    OpenAiModelItem, OpenAiModelsResponse, deserialize_null_default,
    is_openai_error_context_overflow, is_retryable_error_code, parse_openai_models_response,
    parse_openai_sse_error, parse_sse_json_frame,
};

/// 模型标识统一最大字符数（与宿主 `validate_model` 及三协议 `list_models` 口径完全一致，ADR-0013 第 1 节）。
pub const MAX_MODEL_ID_CHARS: usize = 128;

/// 拉取模型列表单次响应体字节上限（2 MiB）。
pub const DEFAULT_MAX_MODELS_BODY_BYTES: usize = 2 * 1024 * 1024;

/// 拉取模型列表默认单页超时（15 秒）。
pub const DEFAULT_LIST_MODELS_PAGE_TIMEOUT: Duration = Duration::from_secs(15);

/// 拉取模型列表默认总超时（30 秒）。
pub const DEFAULT_LIST_MODELS_TOTAL_TIMEOUT: Duration = Duration::from_secs(30);

/// SSE 事件通道默认容量。
pub const DEFAULT_STREAM_CHANNEL_CAPACITY: usize = 32;

/// 按 ADR-0013 统一口径归一化模型标识：先 `trim()`，过滤空串、控制字符与超长条目。
#[must_use]
pub fn normalize_model_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(char::is_control)
        || trimmed.chars().count() > MAX_MODEL_ID_CHARS
    {
        return None;
    }
    Some(trimmed.to_owned())
}

#[cfg(test)]
mod tests {
    use super::{MAX_MODEL_ID_CHARS, normalize_model_id};

    #[test]
    fn normalizes_model_ids_consistently() {
        assert_eq!(
            normalize_model_id("  claude-sonnet-4-5  ").as_deref(),
            Some("claude-sonnet-4-5")
        );
        assert_eq!(normalize_model_id(""), None);
        assert_eq!(normalize_model_id("   "), None);
        assert_eq!(normalize_model_id("bad\nid"), None);
        assert_eq!(normalize_model_id("bad\tid"), None);
        assert_eq!(
            normalize_model_id(&"m".repeat(MAX_MODEL_ID_CHARS)).as_deref(),
            Some("m".repeat(MAX_MODEL_ID_CHARS).as_str())
        );
        assert_eq!(
            normalize_model_id(&"m".repeat(MAX_MODEL_ID_CHARS + 1)),
            None
        );
    }
}
