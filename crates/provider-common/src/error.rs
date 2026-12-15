//! 统一 HTTP / 传输错误映射、瞬态状态码白名单与基于 `security-redact` 的错误脱敏。

use std::time::Duration;

use agent_core::{CoreError, ProviderRecoveryAction, SecretString};
use serde::Deserialize;
use serde_json::Value;

/// 上下文超窗错误归一化后的统一 `CoreError::Provider.code`。
pub const CONTEXT_LENGTH_EXCEEDED_CODE: &str = "context_length_exceeded";

/// 计费/配额耗尽（伪 `429`）归一化后的默认 `CoreError::Provider.code`。
pub const INSUFFICIENT_QUOTA_CODE: &str = "insufficient_quota";

/// SSE 首事件 TTFB 与帧间空闲超时统一错误码。
pub const STREAM_IDLE_TIMEOUT_CODE: &str = "stream_idle_timeout";

/// 流式 POST 建连与等待 HTTP 响应头超时错误码。
pub const CONNECT_TIMEOUT_CODE: &str = "connect_timeout";

/// 上游 JSON 错误信封（同时兼容 Anthropic `{type, error:{type, message}}` 与 OpenAI `{error:{code, type, message}}`）。
#[derive(Debug, Deserialize)]
pub struct HttpErrorEnvelope {
    pub error: HttpErrorDetail,
}

/// 上游 JSON 错误详情；`code` 支持字符串与数值并在缺失时回退 `type`。
#[derive(Debug, Default, Deserialize)]
pub struct HttpErrorDetail {
    #[serde(default)]
    pub code: Option<Value>,
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
}

/// 按 HTTP 状态码归类四态恢复动作（`429/529` 限流过载、`500/502/503/504` 瞬态传输、其余 `Fatal`）。
#[must_use]
pub const fn classify_http_status(status: u16) -> ProviderRecoveryAction {
    match status {
        429 | 529 => ProviderRecoveryAction::RateLimitedOrOverloaded,
        500 | 502 | 503 | 504 => ProviderRecoveryAction::TransientTransport,
        _ => ProviderRecoveryAction::Fatal,
    }
}

/// 判断 HTTP 状态码是否属于可安全重试的瞬态服务端/限流故障。
///
/// 统一收敛为 `429 | 500 | 502 | 503 | 504 | 529`，拒绝重试 `501`/`505` 等非瞬态 5xx。
#[must_use]
pub const fn is_retryable_status(status: u16) -> bool {
    classify_http_status(status).is_retryable()
}

/// 识别计费/配额耗尽（欠费伪 `429`）并返回规范化错误码；优先级高于 HTTP `429` 与 `rate_limit_error`。
fn normalize_billing_quota_code(
    code: Option<&str>,
    kind: Option<&str>,
    message: &str,
) -> Option<&'static str> {
    for raw in [code, kind].into_iter().flatten() {
        match raw.trim().to_ascii_lowercase().as_str() {
            "insufficient_quota" => return Some("insufficient_quota"),
            "quota_exceeded" => return Some("quota_exceeded"),
            "billing_hard_limit_reached" => return Some("billing_hard_limit_reached"),
            _ => {}
        }
    }
    let msg = message.to_ascii_lowercase();
    if msg.contains("billing_hard_limit_reached") {
        return Some("billing_hard_limit_reached");
    }
    if msg.contains("quota_exceeded") {
        return Some("quota_exceeded");
    }
    if msg.contains("insufficient_quota")
        || msg.contains("quota exceeded")
        || msg.contains("exceeded your current quota")
        || msg.contains("check your plan and billing")
        || msg.contains("credit balance is too low")
    {
        return Some(INSUFFICIENT_QUOTA_CODE);
    }
    None
}

/// 提取多态错误码字段（支持非空字符串与数值型 JSON `code`）。
#[must_use]
pub fn value_to_code_string(value: &Value) -> Option<String> {
    match value {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// 统一错误消息脱敏：先按当前活跃密钥精确擦除（覆盖无固定前缀的自定义网关密钥），
/// 再委托全仓唯一的 `security_redact::redact_text` 清洗常见凭据模式且保留多字节中文边界。
#[must_use]
pub fn redact_message(input: &str, active_secret: Option<&SecretString>) -> String {
    let exact_scrubbed = match active_secret.map(|s| s.expose().trim()) {
        Some(secret) if secret.len() >= 4 && input.contains(secret) => {
            input.replace(secret, security_redact::REDACTED_PLACEHOLDER)
        }
        _ => input.to_owned(),
    };
    security_redact::redact_text(&exact_scrubbed)
}

fn is_auth_or_rate_code(val: &str) -> bool {
    matches!(
        val,
        "rate_limit_exceeded"
            | "rate_limit_error"
            | "too_many_requests"
            | "insufficient_quota"
            | "quota_exceeded"
            | "billing_hard_limit_reached"
            | "authentication_error"
            | "invalid_api_key"
            | "permission_denied"
    )
}

fn is_explicit_non_overflow_code(val: &str) -> bool {
    is_auth_or_rate_code(val)
        || matches!(
            val,
            "not_found_error"
                | "model_not_found"
                | "overloaded_error"
                | "overloaded"
                | "model_overloaded"
                | "content_filter"
                | "string_above_max_length"
        )
}

fn is_explicit_overflow_code(val: &str) -> bool {
    matches!(
        val,
        "context_length_exceeded"
            | "model_context_window_exceeded"
            | "context_window_exceeded"
            | "context_length_too_long"
            | "context_limit_exceeded"
            | "max_context_length_exceeded"
            | "max_context_length"
            | "prompt_too_long"
            | "input_too_long"
    )
}

fn is_non_overflow_limit_message(msg: &str) -> bool {
    const RATE_OR_QUOTA_MARKERS: &[&str] = &[
        "tokens per min",
        "requests per min",
        "tokens per sec",
        "tokens per day",
        "requests per day",
        "(tpm)",
        "(rpm)",
        "(tpd)",
        "tpm:",
        "rpm:",
        "rate limit",
        "rate_limit",
        "too many requests",
        "quota",
        "billing",
        "credits",
        "每分钟",
        "速率限制",
        "限流",
        "配额",
        "余额",
    ];
    if RATE_OR_QUOTA_MARKERS.iter().any(|m| msg.contains(m)) {
        return true;
    }

    let mentions_output_param = msg.contains("max_tokens")
        || msg.contains("max_output_tokens")
        || msg.contains("max_completion_tokens")
        || msg.contains("completion tokens")
        || msg.contains("output tokens");
    let mentions_context_or_input = msg.contains("context")
        || msg.contains("prompt")
        || msg.contains("input")
        || msg.contains("messages")
        || msg.contains("sequence length")
        || msg.contains("n_ctx")
        || msg.contains("max_model_len");
    mentions_output_param && !mentions_context_or_input
}

fn matches_context_overflow_message(msg: &str) -> bool {
    const DIRECT_PATTERNS: &[&str] = &[
        "context_length_exceeded",
        "context_window_exceeded",
        "model_context_window_exceeded",
        "maximum context length",
        "max context length",
        "maximum context size",
        "context window limit",
        "context length exceeded",
        "context window exceeded",
        "context size exceeded",
        "context limit exceeded",
        "prompt is too long",
        "prompt too long",
        "prompt is too large",
        "prompt too large",
        "input is too long",
        "input too long",
        "messages are too long",
        "maximum prompt length",
        "reduce the length of the messages",
        "reduce the length of your prompt",
        "reduce your prompt",
        "reduce input length",
        "request exceeds context",
        "exceeds the maximum number of tokens",
        "exceed the maximum number of tokens",
        "too many input tokens",
        "上下文长度超限",
        "上下文超长",
        "超出上下文",
        "超出最大上下文",
        "超出模型上下文",
        "超过最大上下文",
        "输入过长",
        "输入内容过长",
        "提示词过长",
        "输入长度超过",
    ];
    if DIRECT_PATTERNS.iter().any(|p| msg.contains(p)) {
        return true;
    }

    let has_overflow_verb = msg.contains("exceed")
        || msg.contains("too long")
        || msg.contains("too large")
        || msg.contains("longer than")
        || msg.contains("greater than")
        || msg.contains("more than")
        || msg.contains("over the limit");

    if (msg.contains("context window")
        || msg.contains("context length")
        || msg.contains("context size")
        || msg.contains("max_model_len")
        || msg.contains("n_ctx")
        || msg.contains("maximum sequence length")
        || msg.contains("prompt length")
        || (msg.contains("input length") && !msg.contains("character")))
        && has_overflow_verb
    {
        return true;
    }

    if (msg.contains("input token count") || msg.contains("model token limit"))
        && msg.contains("exceed")
    {
        return true;
    }

    if (msg.contains("input tokens") || msg.contains("prompt tokens")) && msg.contains("exceed") {
        return true;
    }

    if (msg.contains("inputs tokens")
        || msg.contains("`inputs` tokens")
        || msg.contains("input tokens"))
        && msg.contains("must be <=")
    {
        return true;
    }

    msg.contains("too many tokens")
        && !msg.contains("per sec")
        && !msg.contains("per min")
        && !msg.contains("per hour")
        && !msg.contains("per day")
}

/// 判断上游错误状态码、错误码/类型与错误文本是否指示请求超出模型上下文窗口。
///
/// 仅在 `status` 为 `None` 或 `400 | 413 | 422 | 500` 时判定，
/// 并显式排除限流（TPM/RPM/配额）、鉴权及纯输出上限参数校验错误，避免误触发上下文压缩。
#[must_use]
pub fn is_context_window_exceeded_error(
    status: Option<u16>,
    code: Option<&str>,
    kind: Option<&str>,
    message: &str,
) -> bool {
    if let Some(code_num) = status
        && !matches!(code_num, 400 | 413 | 422 | 500)
    {
        return false;
    }

    let norm_code = code
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    let norm_kind = kind
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);

    if norm_code.as_deref().is_some_and(is_auth_or_rate_code)
        || norm_kind.as_deref().is_some_and(is_auth_or_rate_code)
    {
        return false;
    }

    if norm_code.as_deref().is_some_and(is_explicit_overflow_code)
        || norm_kind.as_deref().is_some_and(is_explicit_overflow_code)
    {
        return true;
    }

    if norm_code
        .as_deref()
        .is_some_and(is_explicit_non_overflow_code)
        || norm_kind
            .as_deref()
            .is_some_and(is_explicit_non_overflow_code)
    {
        return false;
    }

    let msg = message.trim().to_ascii_lowercase();
    if msg.is_empty() || is_non_overflow_limit_message(&msg) {
        return false;
    }
    matches_context_overflow_message(&msg)
}

/// 构造已脱敏的 `CoreError::Provider`：
/// 1. 欠费/配额耗尽信号（`insufficient_quota`/`quota_exceeded`/`billing_hard_limit_reached`/`quota exceeded`）
///    优先级高于 HTTP `429` 与 `rate_limit_error`，一律判 `Fatal` 并规范化错误码；
/// 2. 命中上下文超窗时归一化为 `context_length_exceeded` + `ContextOverflow`；
/// 3. 其余按 `default_recovery` 保留 `code` 与上游 `retry_after_ms`（非可重试分类清零 `retry_after_ms`）。
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn build_normalized_provider_error(
    status_code: Option<u16>,
    code: Option<String>,
    kind: Option<String>,
    default_code: Option<&str>,
    raw_message: &str,
    default_recovery: ProviderRecoveryAction,
    retry_after_ms: Option<u64>,
    active_secret: Option<&SecretString>,
) -> CoreError {
    let message = redact_message(raw_message, active_secret);
    if let Some(billing_code) =
        normalize_billing_quota_code(code.as_deref(), kind.as_deref(), &message)
    {
        return CoreError::Provider {
            code: Some(billing_code.to_owned()),
            message,
            recovery: ProviderRecoveryAction::Fatal,
            retry_after_ms: None,
            status_code,
        };
    }
    if is_context_window_exceeded_error(status_code, code.as_deref(), kind.as_deref(), &message) {
        return CoreError::Provider {
            code: Some(CONTEXT_LENGTH_EXCEEDED_CODE.to_owned()),
            message,
            recovery: ProviderRecoveryAction::ContextOverflow,
            retry_after_ms: None,
            status_code,
        };
    }
    let effective_retry_after = if default_recovery.is_retryable() {
        retry_after_ms
    } else {
        None
    };
    CoreError::Provider {
        code: code.or(kind).or_else(|| default_code.map(str::to_owned)),
        message,
        recovery: default_recovery,
        retry_after_ms: effective_retry_after,
        status_code,
    }
}

/// 将非 2xx HTTP 响应体映射为已脱敏的 `CoreError::Provider`（不附带 `retry_after_ms`）。
#[must_use]
pub fn map_http_error(status: u16, body: &[u8], active_secret: Option<&SecretString>) -> CoreError {
    map_http_error_with_retry_after(status, body, None, active_secret)
}

/// 将非 2xx HTTP 响应体与解析出的完整 `retry_after_ms` 映射为已脱敏的 `CoreError::Provider`。
#[must_use]
pub fn map_http_error_with_retry_after(
    status: u16,
    body: &[u8],
    retry_after_ms: Option<u64>,
    active_secret: Option<&SecretString>,
) -> CoreError {
    let default_recovery = classify_http_status(status);
    if let Ok(parsed) = serde_json::from_slice::<HttpErrorEnvelope>(body) {
        let code_str = parsed.error.code.as_ref().and_then(value_to_code_string);
        let kind_str = parsed.error.kind.filter(|s| !s.is_empty());
        let raw_msg = parsed
            .error
            .message
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("HTTP {status}"));
        return build_normalized_provider_error(
            Some(status),
            code_str,
            kind_str,
            None,
            &raw_msg,
            default_recovery,
            retry_after_ms,
            active_secret,
        );
    }

    let fallback = String::from_utf8_lossy(body);
    let trimmed = fallback.trim();
    let raw_msg = if trimmed.is_empty() {
        format!("HTTP {status}")
    } else {
        trimmed.to_owned()
    };
    build_normalized_provider_error(
        Some(status),
        None,
        None,
        None,
        &raw_msg,
        default_recovery,
        retry_after_ms,
        active_secret,
    )
}

/// 将底层 `reqwest` 网络/连接/读流传输错误映射为已脱敏的 `CoreError::Provider`。
#[must_use]
pub fn map_transport_error(
    err: &reqwest::Error,
    recovery: ProviderRecoveryAction,
    active_secret: Option<&SecretString>,
) -> CoreError {
    CoreError::Provider {
        code: Some("transport_error".into()),
        message: redact_message(&err.to_string(), active_secret),
        recovery,
        retry_after_ms: None,
        status_code: err.status().map(|s| s.as_u16()),
    }
}

/// 拉取模型列表超时统一错误。
#[must_use]
pub fn models_timeout_error() -> CoreError {
    CoreError::Provider {
        code: Some("timeout".into()),
        message: "拉取模型列表超时".into(),
        recovery: ProviderRecoveryAction::TransientTransport,
        retry_after_ms: None,
        status_code: None,
    }
}

/// 流式 POST 建连与等待响应头超时错误（归类 `TransientTransport`）。
#[must_use]
pub fn connect_timeout_error(timeout: Duration) -> CoreError {
    CoreError::Provider {
        code: Some(CONNECT_TIMEOUT_CODE.into()),
        message: format!("上游模型建连与等待响应头超时（{} ms）", timeout.as_millis()),
        recovery: ProviderRecoveryAction::TransientTransport,
        retry_after_ms: None,
        status_code: None,
    }
}

/// 流式首事件 TTFB 或帧间空闲超时统一错误（错误码 `stream_idle_timeout`，归类 `TransientTransport`）。
#[must_use]
pub fn stream_idle_timeout_error(message: impl Into<String>) -> CoreError {
    CoreError::Provider {
        code: Some(STREAM_IDLE_TIMEOUT_CODE.into()),
        message: message.into(),
        recovery: ProviderRecoveryAction::TransientTransport,
        retry_after_ms: None,
        status_code: None,
    }
}

#[cfg(test)]
mod tests {
    use agent_core::{CoreError, ProviderRecoveryAction, SecretString};
    use serde_json::json;

    use super::{
        CONTEXT_LENGTH_EXCEEDED_CODE, INSUFFICIENT_QUOTA_CODE, classify_http_status,
        is_context_window_exceeded_error, is_retryable_status, map_http_error,
        map_http_error_with_retry_after, redact_message, value_to_code_string,
    };

    #[test]
    fn redacts_secrets_preserving_adjacent_cjk_and_dotted_sk_tokens() {
        let input = "鉴权失败：Bearer tok_88失败原因，无效密钥 sk-proj.secret123。";
        let redacted = redact_message(input, None);
        assert!(!redacted.contains("tok_88"), "残留 Bearer 令牌：{redacted}");
        assert!(
            !redacted.contains("sk-proj.secret123"),
            "残留点号 sk- 令牌：{redacted}"
        );
        assert!(
            redacted.contains("失败原因"),
            "紧邻中文提示被吞掉：{redacted}"
        );
        assert!(redacted.contains("。"), "句末中文句号应保留：{redacted}");
        assert!(redacted.contains("[REDACTED]"));

        // 自定义非 sk- 网关密钥通过 active_secret 精确擦除
        let secret = SecretString::new("gw-custom-opaque-9876");
        let scrubbed = redact_message("gateway rejected gw-custom-opaque-9876详情", Some(&secret));
        assert!(!scrubbed.contains("gw-custom-opaque-9876"));
        assert!(scrubbed.contains("[REDACTED]详情"));
    }

    #[test]
    fn classifies_recovery_actions_for_http_statuses_strictly() {
        for rate_limited in [429u16, 529u16] {
            assert!(is_retryable_status(rate_limited));
            assert_eq!(
                classify_http_status(rate_limited),
                ProviderRecoveryAction::RateLimitedOrOverloaded
            );
            let err =
                map_http_error_with_retry_after(rate_limited, b"upstream busy", Some(95_000), None);
            assert!(matches!(
                err,
                CoreError::Provider {
                    recovery: ProviderRecoveryAction::RateLimitedOrOverloaded,
                    retry_after_ms: Some(95_000),
                    status_code: Some(s),
                    ..
                } if s == rate_limited
            ));
        }

        for transient in [500u16, 502, 503, 504] {
            assert!(is_retryable_status(transient));
            let err = map_http_error(transient, b"upstream busy", None);
            assert!(matches!(
                err,
                CoreError::Provider {
                    recovery: ProviderRecoveryAction::TransientTransport,
                    status_code: Some(s),
                    ..
                } if s == transient
            ));
        }

        for fatal in [400u16, 401, 403, 404, 422, 501, 505, 506, 510, 511] {
            assert!(!is_retryable_status(fatal), "{fatal} 不得判定为可重试");
            let err = map_http_error(fatal, b"not supported", None);
            assert!(matches!(
                err,
                CoreError::Provider {
                    recovery: ProviderRecoveryAction::Fatal,
                    retry_after_ms: None,
                    status_code: Some(s),
                    ..
                } if s == fatal
            ));
        }
    }

    #[test]
    fn maps_anthropic_openai_codes_and_classifies_billing_pseudo_429_as_fatal() {
        // 1. Anthropic 错误体（仅含 type，无 code）
        let ant = map_http_error(
            401,
            r#"{"type":"error","error":{"type":"authentication_error","message":"Bearer tok_88失败原因"}}"#.as_bytes(),
            None,
        );
        match ant {
            CoreError::Provider {
                code,
                message,
                recovery,
                retry_after_ms,
                status_code,
            } => {
                assert_eq!(code.as_deref(), Some("authentication_error"));
                assert_eq!(recovery, ProviderRecoveryAction::Fatal);
                assert_eq!(retry_after_ms, None);
                assert_eq!(status_code, Some(401));
                assert!(!message.contains("tok_88"));
                assert!(message.contains("失败原因"));
            }
            other => panic!("预期 Provider 错误，实际：{other:?}"),
        }

        // 2. OpenAI 数值型 code（真限流 rate_limit_error）保留数值 code 且归类 RateLimitedOrOverloaded
        let num_rate = map_http_error_with_retry_after(
            429,
            br#"{"error":{"code":5001,"type":"rate_limit_error","message":"too many requests per minute"}}"#,
            Some(72_000),
            None,
        );
        match num_rate {
            CoreError::Provider {
                code,
                recovery,
                retry_after_ms,
                status_code,
                ..
            } => {
                assert_eq!(code.as_deref(), Some("5001"));
                assert_eq!(recovery, ProviderRecoveryAction::RateLimitedOrOverloaded);
                assert_eq!(retry_after_ms, Some(72_000));
                assert_eq!(status_code, Some(429));
            }
            other => panic!("预期 Provider 错误，实际：{other:?}"),
        }

        // 3. 伪 429 欠费（携带 quota exceeded 且 type 为 rate_limit_error）：必须判 Fatal 并规范化错误码
        let pseudo_429 = map_http_error_with_retry_after(
            429,
            br#"{"error":{"code":5001,"type":"rate_limit_error","message":"quota exceeded"}}"#,
            Some(5_000),
            None,
        );
        match pseudo_429 {
            CoreError::Provider {
                code,
                recovery,
                retry_after_ms,
                status_code,
                ..
            } => {
                assert_eq!(code.as_deref(), Some(INSUFFICIENT_QUOTA_CODE));
                assert_eq!(recovery, ProviderRecoveryAction::Fatal);
                assert_eq!(retry_after_ms, None);
                assert_eq!(status_code, Some(429));
            }
            other => panic!("预期 Provider 错误，实际：{other:?}"),
        }

        // 4. OpenAI code 为 null 时回退 type
        let null_code = map_http_error(
            501,
            br#"{"error":{"code":null,"type":"not_implemented","message":"unsupported"}}"#,
            None,
        );
        match null_code {
            CoreError::Provider {
                code,
                recovery,
                status_code,
                ..
            } => {
                assert_eq!(code.as_deref(), Some("not_implemented"));
                assert_eq!(recovery, ProviderRecoveryAction::Fatal);
                assert_eq!(status_code, Some(501));
            }
            other => panic!("预期 Provider 错误，实际：{other:?}"),
        }

        assert_eq!(value_to_code_string(&json!("abc")).as_deref(), Some("abc"));
        assert_eq!(value_to_code_string(&json!(4002)).as_deref(), Some("4002"));
        assert_eq!(value_to_code_string(&json!("")), None);
        assert_eq!(value_to_code_string(&json!(null)), None);
    }

    #[test]
    fn classifies_context_overflow_and_guards_false_positives() {
        assert!(is_context_window_exceeded_error(
            Some(400),
            Some("invalid_request_error"),
            None,
            "prompt is too long: 213462 tokens > 200000 maximum",
        ));
        assert!(is_context_window_exceeded_error(
            None,
            Some("context_length_exceeded"),
            Some("server_error"),
            "upstream failure",
        ));
        assert!(!is_context_window_exceeded_error(
            Some(429),
            Some("context_length_exceeded"),
            None,
            "context window exceeded",
        ));
        assert!(!is_context_window_exceeded_error(
            Some(413),
            Some("rate_limit_exceeded"),
            None,
            "Request too large for model on tokens per minute (TPM)",
        ));
        assert!(!is_context_window_exceeded_error(
            Some(400),
            Some("invalid_request_error"),
            None,
            "max_output_tokens (50000) exceeds the maximum number of tokens allowed (16384)",
        ));

        let err = map_http_error(
            500,
            br#"{"error":{"type":"server_error","code":"context_length_exceeded","message":"too long"}}"#,
            None,
        );
        assert!(matches!(
            err,
            CoreError::Provider {
                code: Some(ref c),
                recovery: ProviderRecoveryAction::ContextOverflow,
                status_code: Some(500),
                ..
            } if c == CONTEXT_LENGTH_EXCEEDED_CODE
        ));
    }
}
