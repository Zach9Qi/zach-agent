//! 统一 HTTP / 传输错误映射、瞬态状态码白名单与基于 `security-redact` 的错误脱敏。

use agent_core::{CoreError, IMAGE_INPUT_REJECTED_CODE, SecretString};
use serde::Deserialize;
use serde_json::Value;

/// 上下文超窗错误归一化后的统一 `CoreError::Provider.code`。
pub const CONTEXT_LENGTH_EXCEEDED_CODE: &str = "context_length_exceeded";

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

/// 判断 HTTP 状态码是否属于可安全重试的瞬态服务端/限流故障。
///
/// 统一收敛为 `429 | 500 | 502 | 503 | 504 | 529`，拒绝重试 `501`/`505` 等非瞬态 5xx。
#[must_use]
pub const fn is_retryable_status(status: u16) -> bool {
    matches!(status, 429 | 500 | 502 | 503 | 504 | 529)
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

fn is_explicit_image_rejected_code(val: &str) -> bool {
    matches!(
        val,
        "image_input_rejected"
            | "invalid_image"
            | "invalid_image_format"
            | "invalid_image_url"
            | "invalid_image_mode"
            | "image_parse_error"
            | "unsupported_image_format"
            | "image_too_large"
            | "image_exceeds_max_size"
            | "vision_not_supported"
            | "multimodal_not_supported"
    )
}

fn matches_image_rejected_message(msg: &str) -> bool {
    const DIRECT_PATTERNS: &[&str] = &[
        "does not support image",
        "doesn't support image",
        "not support image",
        "does not support vision",
        "doesn't support vision",
        "not support vision",
        "does not support multimodal",
        "doesn't support multimodal",
        "not support multimodal",
        "image input is not supported",
        "image inputs are not supported",
        "images are not supported",
        "vision is not supported",
        "vision not supported",
        "no endpoints found that support image input",
        "animated gif",
        "animated webp",
        "image exceeds",
        "image size exceeds",
        "image dimensions exceed",
        "image dimension",
        "too many images",
        "maximum number of images",
        "could not process image",
        "unable to process image",
        "failed to process image",
        "invalid base64 image",
        "invalid image",
        "unsupported image",
        "corrupted image",
        "unknown variant `image`",
        "unknown variant `image_url`",
        "unknown variant `input_image`",
        "unsupported content type: image",
        "invalid content type: image",
        "不支持图片",
        "不支持图像",
        "不支持视觉",
        "不支持多模态",
        "图片过大",
        "图像过大",
        "图片尺寸",
        "图像尺寸",
        "图片数量",
        "图片格式",
        "无法解析图片",
        "动图",
    ];
    if DIRECT_PATTERNS.iter().any(|p| msg.contains(p)) {
        return true;
    }

    const IMAGE_SUBJECTS: &[&str] = &[
        "image_url",
        "input_image",
        "image block",
        "image content",
        "image data",
        "image file",
        "image payload",
        "image size",
        "image format",
        "image media_type",
        "base64 image",
        "vision",
    ];
    const REJECTION_MARKERS: &[&str] = &[
        "not support",
        "unsupported",
        "invalid",
        "exceed",
        "too large",
        "too big",
        "too many",
        "maximum",
        "limit",
        "reject",
        "cannot",
        "can't",
        "unable",
        "fail",
        "only supports text",
        "text only",
        "text-only",
        "must be",
    ];
    IMAGE_SUBJECTS.iter().any(|s| msg.contains(s))
        && REJECTION_MARKERS.iter().any(|m| msg.contains(m))
}

/// 判断上游错误状态码、错误码/类型与错误文本是否指示模型拒收图片输入（见 T-133）。
///
/// 仅在 `status` 为 `None` 或 `400 | 413 | 422` 时判定，
/// 并显式排除上下文超窗、限流/鉴权、过载及纯输出参数校验错误。
#[must_use]
pub fn is_image_input_rejected_error(
    status: Option<u16>,
    code: Option<&str>,
    kind: Option<&str>,
    message: &str,
) -> bool {
    if let Some(code_num) = status
        && !matches!(code_num, 400 | 413 | 422)
    {
        return false;
    }
    if is_context_window_exceeded_error(status, code, kind, message) {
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

    if norm_code
        .as_deref()
        .is_some_and(is_explicit_non_overflow_code)
        || norm_kind
            .as_deref()
            .is_some_and(is_explicit_non_overflow_code)
    {
        return false;
    }

    if norm_code
        .as_deref()
        .is_some_and(is_explicit_image_rejected_code)
        || norm_kind
            .as_deref()
            .is_some_and(is_explicit_image_rejected_code)
    {
        return true;
    }

    let msg = message.trim().to_ascii_lowercase();
    if msg.is_empty() || is_non_overflow_limit_message(&msg) {
        return false;
    }
    matches_image_rejected_message(&msg)
}

/// 构造已脱敏的 `CoreError::Provider`，并在命中上下文超窗或图片拒收时统一归一化 `code` 与 `retryable = false`。
#[must_use]
pub fn build_normalized_provider_error(
    status_code: Option<u16>,
    code: Option<String>,
    kind: Option<String>,
    default_code: Option<&str>,
    raw_message: &str,
    default_retryable: bool,
    active_secret: Option<&SecretString>,
) -> CoreError {
    let message = redact_message(raw_message, active_secret);
    if is_context_window_exceeded_error(status_code, code.as_deref(), kind.as_deref(), &message) {
        return CoreError::Provider {
            code: Some(CONTEXT_LENGTH_EXCEEDED_CODE.to_owned()),
            message,
            retryable: false,
            status_code,
        };
    }
    if is_image_input_rejected_error(status_code, code.as_deref(), kind.as_deref(), &message) {
        return CoreError::Provider {
            code: Some(IMAGE_INPUT_REJECTED_CODE.to_owned()),
            message,
            retryable: false,
            status_code,
        };
    }
    CoreError::Provider {
        code: code.or(kind).or_else(|| default_code.map(str::to_owned)),
        message,
        retryable: default_retryable,
        status_code,
    }
}

/// 将非 2xx HTTP 响应体映射为已脱敏的 `CoreError::Provider`。
#[must_use]
pub fn map_http_error(status: u16, body: &[u8], active_secret: Option<&SecretString>) -> CoreError {
    let retryable = is_retryable_status(status);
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
            retryable,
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
        retryable,
        active_secret,
    )
}

/// 将底层 `reqwest` 网络/连接/读流传输错误映射为已脱敏的 `CoreError::Provider`。
#[must_use]
pub fn map_transport_error(
    err: &reqwest::Error,
    retryable: bool,
    active_secret: Option<&SecretString>,
) -> CoreError {
    CoreError::Provider {
        code: Some("transport_error".into()),
        message: redact_message(&err.to_string(), active_secret),
        retryable,
        status_code: err.status().map(|s| s.as_u16()),
    }
}

/// 拉取模型列表超时统一错误。
#[must_use]
pub fn models_timeout_error() -> CoreError {
    CoreError::Provider {
        code: Some("timeout".into()),
        message: "拉取模型列表超时".into(),
        retryable: true,
        status_code: None,
    }
}

#[cfg(test)]
mod tests {
    use agent_core::{CoreError, SecretString};
    use serde_json::json;

    use super::{
        CONTEXT_LENGTH_EXCEEDED_CODE, is_context_window_exceeded_error, is_retryable_status,
        map_http_error, redact_message, value_to_code_string,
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
    fn classifies_retryable_and_non_retryable_statuses_strictly() {
        for retryable in [429, 500, 502, 503, 504, 529] {
            assert!(is_retryable_status(retryable), "{retryable} 应判定为可重试");
            let err = map_http_error(retryable, b"upstream busy", None);
            assert!(matches!(
                err,
                CoreError::Provider {
                    retryable: true,
                    status_code: Some(s),
                    ..
                } if s == retryable
            ));
        }

        for fatal in [400, 401, 403, 404, 422, 501, 505, 506, 510, 511] {
            assert!(!is_retryable_status(fatal), "{fatal} 不得判定为可重试");
            let err = map_http_error(fatal, b"not supported", None);
            assert!(matches!(
                err,
                CoreError::Provider {
                    retryable: false,
                    status_code: Some(s),
                    ..
                } if s == fatal
            ));
        }
    }

    #[test]
    fn maps_anthropic_openai_string_and_numeric_error_codes() {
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
                retryable,
                status_code,
            } => {
                assert_eq!(code.as_deref(), Some("authentication_error"));
                assert!(!retryable);
                assert_eq!(status_code, Some(401));
                assert!(!message.contains("tok_88"));
                assert!(message.contains("失败原因"));
            }
            other => panic!("预期 Provider 错误，实际：{other:?}"),
        }

        // 2. OpenAI 数值型 code（如兼容网关返回 5001）
        let num = map_http_error(
            429,
            br#"{"error":{"code":5001,"type":"rate_limit_error","message":"quota exceeded"}}"#,
            None,
        );
        match num {
            CoreError::Provider {
                code,
                retryable,
                status_code,
                ..
            } => {
                assert_eq!(code.as_deref(), Some("5001"));
                assert!(retryable);
                assert_eq!(status_code, Some(429));
            }
            other => panic!("预期 Provider 错误，实际：{other:?}"),
        }

        // 3. OpenAI code 为 null 时回退 type
        let null_code = map_http_error(
            501,
            br#"{"error":{"code":null,"type":"not_implemented","message":"unsupported"}}"#,
            None,
        );
        match null_code {
            CoreError::Provider {
                code,
                retryable,
                status_code,
                ..
            } => {
                assert_eq!(code.as_deref(), Some("not_implemented"));
                assert!(!retryable);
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
                retryable: false,
                status_code: Some(500),
                ..
            } if c == CONTEXT_LENGTH_EXCEEDED_CODE
        ));
    }
}
