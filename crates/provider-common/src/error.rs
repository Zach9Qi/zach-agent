//! 统一 HTTP / 传输错误映射、瞬态状态码白名单与基于 `security-redact` 的错误脱敏。

use agent_core::{CoreError, SecretString};
use serde::Deserialize;
use serde_json::Value;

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
        return CoreError::Provider {
            code: code_str.or(kind_str),
            message: redact_message(&raw_msg, active_secret),
            retryable,
            status_code: Some(status),
        };
    }

    let fallback = String::from_utf8_lossy(body);
    let trimmed = fallback.trim();
    let raw_msg = if trimmed.is_empty() {
        format!("HTTP {status}")
    } else {
        trimmed.to_owned()
    };
    CoreError::Provider {
        code: None,
        message: redact_message(&raw_msg, active_secret),
        retryable,
        status_code: Some(status),
    }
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

    use super::{is_retryable_status, map_http_error, redact_message, value_to_code_string};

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
}
