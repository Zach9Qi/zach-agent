//! 共享 Wire 反序列化、OpenAI 模型列表解析、SSE JSON 帧解码、多协议错误解析与重试错误码判定。

use std::collections::HashSet;

use agent_core::{CoreError, SecretString};
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use crate::error::{
    build_normalized_provider_error, is_context_window_exceeded_error, is_retryable_status,
    redact_message, value_to_code_string,
};
use crate::normalize_model_id;
use crate::sse::invalid_sse_json_error;

/// 将显式 JSON `null` 反序列化为目标类型默认值，兼容各类网关的宽松输出。
pub fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: Deserializer<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// OpenAI 风格 `/models` 响应体 DTO（Chat Completions 与 Responses 共用）。
#[derive(Debug, Deserialize)]
pub struct OpenAiModelsResponse {
    pub data: Vec<OpenAiModelItem>,
}

/// OpenAI 风格 `/models` 列表条目 DTO。
#[derive(Debug, Deserialize)]
pub struct OpenAiModelItem {
    pub id: String,
}

/// 解析 OpenAI 风格 `/models` 响应体并按 ADR-0013 口径归一化与保序去重。
pub fn parse_openai_models_response(
    body: &[u8],
    active_secret: Option<&SecretString>,
) -> Result<Vec<String>, CoreError> {
    let parsed: OpenAiModelsResponse =
        serde_json::from_slice(body).map_err(|err| CoreError::Provider {
            code: Some("invalid_response".into()),
            message: redact_message(&format!("解析模型列表响应 JSON 失败: {err}"), active_secret),
            retryable: false,
            status_code: None,
        })?;
    let mut models = Vec::new();
    let mut seen = HashSet::new();
    for item in parsed.data {
        if let Some(normalized) = normalize_model_id(&item.id)
            && seen.insert(normalized.clone())
        {
            models.push(normalized);
        }
    }
    Ok(models)
}

/// 判断流式 SSE 错误码/类型是否属于可安全重试的瞬态故障（覆盖 Anthropic 与 OpenAI 协议族及兼容网关常见瞬态码）。
#[must_use]
pub fn is_retryable_error_code(code: Option<&str>) -> bool {
    matches!(
        code,
        Some(
            "rate_limit_exceeded"
                | "rate_limit_error"
                | "server_error"
                | "overloaded"
                | "overloaded_error"
                | "model_overloaded"
                | "too_many_requests"
                | "timeout"
                | "timeout_error"
                | "service_unavailable"
                | "api_error"
        )
    )
}

/// 解析单帧 SSE 文本负载为 JSON `Value`，统一处理 EOF 尾部半截 JSON 与 `event: error` 纯文本错误。
///
/// - `Ok(Some(value))`：合法 JSON 负载；
/// - `Ok(None)`：EOF 尾部半截 JSON，留待调用方 `finish_eof` 归类为可重试 `stream_disconnected`；
/// - `Err(err)`：非 EOF 畸形 JSON 或 `event: error` 纯文本错误，调用方应标记 `errored` 并发出错误。
pub fn parse_sse_json_frame(
    trimmed: &str,
    event_name: Option<&str>,
    at_eof: bool,
    provider_label: &str,
    active_secret: Option<&SecretString>,
) -> Result<Option<Value>, CoreError> {
    match serde_json::from_str(trimmed) {
        Ok(value) => Ok(Some(value)),
        Err(err) => {
            if at_eof && !(event_name == Some("error") && !trimmed.starts_with('{')) {
                return Ok(None);
            }
            if event_name == Some("error") {
                Err(build_normalized_provider_error(
                    None,
                    None,
                    None,
                    Some("stream_error"),
                    trimmed,
                    false,
                    active_secret,
                ))
            } else {
                Err(invalid_sse_json_error(provider_label, &err))
            }
        }
    }
}

fn extract_sse_error_fields(
    err_val: &Value,
    default_message: &str,
    ignore_error_type: bool,
) -> (Option<String>, Option<String>, String, Option<u16>) {
    let outer_status = err_val
        .as_object()
        .and_then(|map| map.get("status"))
        .and_then(Value::as_u64)
        .and_then(|s| u16::try_from(s).ok());
    let (target, effective_ignore_error_type) = match err_val.get("error").filter(|v| !v.is_null())
    {
        Some(inner) => (inner, false),
        None => (err_val, ignore_error_type),
    };
    match target {
        Value::Object(map) => {
            let code = map.get("code").and_then(value_to_code_string);
            let kind = map
                .get("type")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty() && (!effective_ignore_error_type || *s != "error"))
                .map(str::to_owned);
            let msg = map
                .get("message")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| default_message.to_owned());
            let status = map
                .get("status")
                .and_then(Value::as_u64)
                .and_then(|s| u16::try_from(s).ok())
                .or(outer_status);
            (code, kind, msg, status)
        }
        Value::String(s) if !s.trim().is_empty() => (None, None, s.clone(), outer_status),
        _ => (None, None, default_message.to_owned(), outer_status),
    }
}

/// 判断 OpenAI 协议族 JSON 错误负载（`error` 对象或纯文本）是否属于上下文超窗错误。
#[must_use]
pub fn is_openai_error_context_overflow(err_val: &Value) -> bool {
    let (code, kind, msg, status_code) = extract_sse_error_fields(err_val, "", true);
    is_context_window_exceeded_error(status_code, code.as_deref(), kind.as_deref(), &msg)
}

/// 解析多协议 SSE 内嵌错误 JSON 负载（支持 `{error: {...}}` 嵌套信封与平铺对象/字符串）为已脱敏 `CoreError::Provider`。
#[must_use]
pub fn parse_sse_error(
    err_val: &Value,
    default_code: Option<&str>,
    default_message: &str,
    ignore_error_type: bool,
    active_secret: Option<&SecretString>,
) -> CoreError {
    let (code, kind, raw_msg, status_code) =
        extract_sse_error_fields(err_val, default_message, ignore_error_type);

    let retryable = status_code.is_some_and(is_retryable_status)
        || is_retryable_error_code(code.as_deref())
        || is_retryable_error_code(kind.as_deref());

    build_normalized_provider_error(
        status_code,
        code,
        kind,
        default_code,
        &raw_msg,
        retryable,
        active_secret,
    )
}

#[cfg(test)]
mod tests {
    use agent_core::CoreError;
    use serde::Deserialize;
    use serde_json::json;

    use super::{
        deserialize_null_default, is_openai_error_context_overflow, is_retryable_error_code,
        parse_openai_models_response, parse_sse_error, parse_sse_json_frame,
    };
    use crate::error::CONTEXT_LENGTH_EXCEEDED_CODE;

    #[derive(Debug, Deserialize, PartialEq, Eq)]
    struct Sample {
        #[serde(default, deserialize_with = "deserialize_null_default")]
        items: Vec<String>,
        #[serde(default, deserialize_with = "deserialize_null_default")]
        count: u32,
    }

    #[test]
    fn deserializes_null_default_and_parses_openai_models() {
        let parsed: Sample = serde_json::from_str(r#"{"items":null,"count":null}"#).unwrap();
        assert_eq!(
            parsed,
            Sample {
                items: Vec::new(),
                count: 0,
            }
        );

        let models = parse_openai_models_response(
            br#"{"data":[{"id":" gpt-5 "},{"id":"gpt-5"},{"id":"   "},{"id":"o4-mini"}]}"#,
            None,
        )
        .unwrap();
        assert_eq!(models, vec!["gpt-5", "o4-mini"]);
    }

    #[test]
    fn classifies_retryable_error_codes_and_parses_sse_frames() {
        assert!(is_retryable_error_code(Some("rate_limit_exceeded")));
        assert!(is_retryable_error_code(Some("model_overloaded")));
        assert!(!is_retryable_error_code(Some("invalid_api_key")));
        assert!(!is_retryable_error_code(None));

        assert_eq!(
            parse_sse_json_frame("{\"a\":", None, true, "Test", None).unwrap(),
            None
        );
        assert!(matches!(
            parse_sse_json_frame("plain failure", Some("error"), true, "Test", None),
            Err(CoreError::Provider {
                code: Some(ref c),
                retryable: false,
                ..
            }) if c == "stream_error"
        ));
        assert!(matches!(
            parse_sse_json_frame("{bad", None, false, "Test", None),
            Err(CoreError::Provider {
                code: Some(ref c),
                retryable: false,
                ..
            }) if c == "invalid_sse_json"
        ));

        let err = parse_sse_error(
            &json!({"type": "error", "code": "rate_limit_exceeded", "message": "slow down"}),
            Some("stream_error"),
            "fallback",
            true,
            None,
        );
        assert!(matches!(
            err,
            CoreError::Provider {
                code: Some(ref c),
                retryable: true,
                ..
            } if c == "rate_limit_exceeded"
        ));
    }

    #[test]
    fn normalizes_openai_sse_context_overflow_errors_and_guards_negative_cases() {
        let overflow_payloads = [
            json!({"type": "error", "code": "context_length_exceeded", "message": "Your input exceeds the context window of this model.", "status": 500}),
            json!({"type": "server_error", "message": "This model's maximum context length is 128000 tokens."}),
            json!({"type": "invalid_request_error", "message": "prompt is too long: 150000 > 128000"}),
            json!("Your input exceeds the context window of this model."),
        ];
        for payload in &overflow_payloads {
            assert!(is_openai_error_context_overflow(payload));
            let err = parse_sse_error(payload, Some("stream_error"), "fallback", true, None);
            assert!(matches!(
                err,
                CoreError::Provider {
                    code: Some(ref c),
                    retryable: false,
                    ..
                } if c == CONTEXT_LENGTH_EXCEEDED_CODE
            ));
        }

        // 纯文本 event: error 超窗
        let plain_overflow = parse_sse_json_frame(
            "prompt is too long: 210000 tokens > 200000 maximum",
            Some("error"),
            false,
            "Test",
            None,
        );
        assert!(matches!(
            plain_overflow,
            Err(CoreError::Provider {
                code: Some(ref c),
                retryable: false,
                ..
            }) if c == CONTEXT_LENGTH_EXCEEDED_CODE
        ));

        // 负样本：TPM 限流与纯 max_output_tokens 校验不可误归类为超窗
        for neg in [
            json!({"code": "rate_limit_exceeded", "message": "Request too large on tokens per minute (TPM)"}),
            json!({"type": "invalid_request_error", "message": "max_output_tokens exceeds maximum output tokens"}),
            json!({"type": "server_error", "message": "upstream overloaded"}),
        ] {
            assert!(!is_openai_error_context_overflow(&neg));
            let err = parse_sse_error(&neg, Some("stream_error"), "fallback", true, None);
            assert!(
                !matches!(&err, CoreError::Provider { code: Some(c), .. } if c == CONTEXT_LENGTH_EXCEEDED_CODE),
                "负样本不得归一化为超窗：{err:?}"
            );
        }
    }
}
