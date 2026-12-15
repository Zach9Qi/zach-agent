#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]
//! `provider-common`：多协议模型适配器共享的传输、重试、错误脱敏与 SSE 切行基础设施（见 ADR-0020 第 2 节）。
//!
//! 职责边界：
//! - 重导出 `agent-core` 的模型标识归一化（`MAX_MODEL_ID_CHARS` / `normalize_model_id` / `DEFAULT_API_PATH_PREFIX`）；
//! - 统一 HTTP 客户端构造、指数退避、`Retry-After`、有界响应体读取与重试循环；
//! - 统一多态错误信封映射（兼容 Anthropic 与 OpenAI 字符串/数值 `code`）、瞬态状态码白名单与基于 `security-redact` 的错误脱敏；
//! - 统一 `SseLineFramer` 切行/EOF 断流语义与 `spawn_sse_stream` / `ChannelEventStream`（带 `Drop` 任务中止与 `active_secret` 透传擦除）。

mod client;
mod encode;
mod error;
mod http;
mod retry_after;
mod sse;
#[cfg(feature = "test-support")]
pub mod test_support;
mod wire;

use std::time::Duration;

pub use agent_core::{DEFAULT_API_PATH_PREFIX, MAX_MODEL_ID_CHARS, normalize_model_id};

pub use crate::client::{
    ProviderRequestContext, ResettableHttpClient, StreamRequestContext, build_bearer_headers,
    fetch_openai_models, open_json_sse_stream, prepare_authenticated_headers,
};
pub use crate::encode::{
    OpenAiCacheRetentionDirective, OpenAiWirePromptCacheOptions, encode_image_url,
    normalize_tool_use_input_value, openai_retention_wire_fields, render_tool_result_text,
    resolve_openai_cache_retention, serialize_tool_use_arguments, unhydrated_image_ref_error,
    unhydrated_tool_image_ref_error, validate_request_basics,
};
pub use crate::error::{
    CONNECT_TIMEOUT_CODE, CONTEXT_LENGTH_EXCEEDED_CODE, HttpErrorDetail, HttpErrorEnvelope,
    INSUFFICIENT_QUOTA_CODE, STREAM_IDLE_TIMEOUT_CODE, build_normalized_provider_error,
    classify_http_status, connect_timeout_error, is_context_window_exceeded_error,
    is_retryable_status, map_http_error, map_http_error_with_retry_after, map_transport_error,
    models_timeout_error, redact_message, stream_idle_timeout_error, value_to_code_string,
};
pub use crate::http::{
    BoundedGetOptions, DEFAULT_STREAM_CONNECT_HEADERS_TIMEOUT_MS,
    DEFAULT_STREAM_FIRST_EVENT_TIMEOUT_MS, DEFAULT_STREAM_IDLE_TIMEOUT_MS, MAX_ERROR_BODY_BYTES,
    MAX_PARSED_RETRY_AFTER_MS, MAX_RETRY_AFTER_SECS, RetryConfig, StreamTimeoutConfig,
    active_secret_from_credential, apply_extra_headers, backoff_delay, build_default_client,
    cancellable_sleep, cancellable_sleep_until, fetch_get_bounded_with_retry,
    insert_bearer_auth_header, insert_x_api_key_auth_header, load_required_secret,
    parse_retry_after, parse_retry_after_ms, read_bounded_body, read_error_body,
    read_error_body_with_deadline, send_post_stream, validate_base_url_non_empty,
};
pub use crate::sse::{
    ChannelEventStream, InvalidUtf8Error, SseEventDecoder, SseFrame, SseLineFramer,
    invalid_sse_json_error, invalid_utf8_error, spawn_sse_stream, stream_disconnected_error,
};
pub use crate::wire::{
    OpenAiModelItem, OpenAiModelsResponse, classify_sse_error_code, deserialize_null_default,
    is_openai_error_context_overflow, is_retryable_error_code, parse_openai_models_response,
    parse_sse_error, parse_sse_json_frame,
};

/// 拉取模型列表单次响应体字节上限（2 MiB）。
pub const DEFAULT_MAX_MODELS_BODY_BYTES: usize = 2 * 1024 * 1024;

/// 拉取模型列表默认单页超时（15 秒）。
pub const DEFAULT_LIST_MODELS_PAGE_TIMEOUT: Duration = Duration::from_secs(15);

/// 拉取模型列表默认总超时（30 秒）。
pub const DEFAULT_LIST_MODELS_TOTAL_TIMEOUT: Duration = Duration::from_secs(30);

/// SSE 事件通道默认容量。
pub const DEFAULT_STREAM_CHANNEL_CAPACITY: usize = 32;

#[cfg(test)]
mod tests {
    use super::{DEFAULT_API_PATH_PREFIX, MAX_MODEL_ID_CHARS, normalize_model_id};

    #[test]
    fn reexports_agent_core_model_id_primitives() {
        assert_eq!(MAX_MODEL_ID_CHARS, agent_core::MAX_MODEL_ID_CHARS);
        assert_eq!(DEFAULT_API_PATH_PREFIX, agent_core::DEFAULT_API_PATH_PREFIX);
        assert_eq!(
            normalize_model_id("  claude-sonnet-4-5  ").as_deref(),
            Some("claude-sonnet-4-5")
        );
        assert_eq!(
            normalize_model_id(&"m".repeat(MAX_MODEL_ID_CHARS + 1)),
            None
        );
    }
}
