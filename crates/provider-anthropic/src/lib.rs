//! Anthropic Messages (`/v1/messages`) 流式协议适配器。

mod encode;
mod sse;

use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use agent_core::{
    BoxFuture, CancelToken, CoreError, CredentialStore, ModelProvider, ModelRequest, ModelStream,
    ProtocolKind, ReasoningEffort, SecretString,
};
use bytes::Bytes;
use provider_common::{
    BoundedGetOptions, DEFAULT_LIST_MODELS_PAGE_TIMEOUT, DEFAULT_LIST_MODELS_TOTAL_TIMEOUT,
    DEFAULT_MAX_MODELS_BODY_BYTES, RetryConfig, active_secret_from_credential, apply_extra_headers,
    build_default_client, fetch_get_bounded_with_retry, insert_bearer_auth_header,
    insert_x_api_key_auth_header, load_required_secret, redact_message,
    send_post_stream_with_retry, spawn_sse_stream, validate_base_url_non_empty,
};
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde::Deserialize;

use crate::encode::encode_request;
use crate::sse::SseDecoder;

pub use provider_common::{MAX_MODEL_ID_CHARS, normalize_model_id};

/// Anthropic 官方 API 默认根地址。
pub const DEFAULT_BASE_URL: &str = "https://api.anthropic.com";

/// Anthropic Messages 协议默认版本头。
pub const ANTHROPIC_VERSION: &str = "2023-06-01";

const MAX_MODELS_PAGES: usize = 20;

/// 按推理强度档位返回 Anthropic Messages 默认 `max_tokens`（ADR-0014 决策 4）。
///
/// 未设置与 `low` / `medium` / `high` 为 `32_000`，`xhigh` / `max` 为 `64_000`。
#[must_use]
pub const fn default_max_tokens(effort: Option<ReasoningEffort>) -> u32 {
    match effort {
        Some(ReasoningEffort::XHigh | ReasoningEffort::Max) => 64_000,
        None
        | Some(
            ReasoningEffort::Off
            | ReasoningEffort::Minimal
            | ReasoningEffort::Low
            | ReasoningEffort::Medium
            | ReasoningEffort::High,
        ) => 32_000,
    }
}

/// 上游认证头拼装模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AuthMode {
    /// 默认模式：`x-api-key: <secret>`。
    #[default]
    ApiKey,
    /// 网关 Bearer 模式：`Authorization: Bearer <secret>`。
    Bearer,
}

/// Anthropic Messages 适配器配置（不持有明文密钥，密钥统一从 `CredentialStore` 按需读取）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnthropicConfig {
    pub provider_id: String,
    pub base_url: String,
    pub credential_key: String,
    pub auth_mode: AuthMode,
    pub extra_headers: Vec<(String, String)>,
    pub max_retries: u32,
    pub initial_backoff: Duration,
    pub max_backoff: Duration,
}

impl Default for AnthropicConfig {
    fn default() -> Self {
        let retry = RetryConfig::default();
        Self {
            provider_id: "anthropic".to_owned(),
            base_url: DEFAULT_BASE_URL.to_owned(),
            credential_key: "anthropic".to_owned(),
            auth_mode: AuthMode::ApiKey,
            extra_headers: Vec::new(),
            max_retries: retry.max_retries,
            initial_backoff: retry.initial_backoff,
            max_backoff: retry.max_backoff,
        }
    }
}

impl AnthropicConfig {
    const fn retry_config(&self) -> RetryConfig {
        RetryConfig {
            max_retries: self.max_retries,
            initial_backoff: self.initial_backoff,
            max_backoff: self.max_backoff,
        }
    }
}

/// 实现 `agent_core::ModelProvider` 的 Anthropic Messages 流式适配器。
pub struct AnthropicProvider {
    config: AnthropicConfig,
    credentials: Arc<dyn CredentialStore>,
    client: reqwest::Client,
}

impl fmt::Debug for AnthropicProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AnthropicProvider")
            .field("provider_id", &self.config.provider_id)
            .field("base_url", &self.config.base_url)
            .field("credential_key", &self.config.credential_key)
            .field("auth_mode", &self.config.auth_mode)
            .finish_non_exhaustive()
    }
}

impl AnthropicProvider {
    /// 使用默认 `reqwest::Client` 创建适配器。
    pub fn new(
        config: AnthropicConfig,
        credentials: Arc<dyn CredentialStore>,
    ) -> Result<Self, CoreError> {
        let client = build_default_client()?;
        Ok(Self::with_client(config, credentials, client))
    }

    /// 使用外部提供的 `reqwest::Client` 创建适配器（便于共享连接池或本地测试禁用代理）。
    #[must_use]
    pub fn with_client(
        config: AnthropicConfig,
        credentials: Arc<dyn CredentialStore>,
        client: reqwest::Client,
    ) -> Self {
        Self {
            config,
            credentials,
            client,
        }
    }

    /// 拉取当前配置网关的可用模型列表（`GET {base_url}/v1/models`，含分页、有界流读取、超时与脱敏）。
    pub async fn list_models(&self, cancel: CancelToken) -> Result<Vec<String>, CoreError> {
        self.list_models_with_timeouts(
            cancel,
            DEFAULT_LIST_MODELS_PAGE_TIMEOUT,
            DEFAULT_LIST_MODELS_TOTAL_TIMEOUT,
        )
        .await
    }

    /// 以显式单页与总超时参数拉取可用模型列表（默认由 [`Self::list_models`] 固定 15s/30s）。
    pub async fn list_models_with_timeouts(
        &self,
        cancel: CancelToken,
        page_timeout: Duration,
        total_timeout: Duration,
    ) -> Result<Vec<String>, CoreError> {
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        let base = validate_base_url_non_empty(&self.config.base_url, "Anthropic")?;

        let secret = load_required_secret(
            self.credentials.as_ref(),
            &self.config.credential_key,
            &cancel,
        )
        .await?;
        let headers = build_headers(&self.config, &secret, "application/json")?;
        let active_secret = active_secret_from_credential(&secret);
        drop(secret);

        let total_deadline = tokio::time::Instant::now() + total_timeout;
        let mut models = Vec::new();
        let mut seen_models = HashSet::new();
        let mut seen_cursors = HashSet::new();
        let mut next_after_id: Option<String> = None;

        for _page_idx in 0..MAX_MODELS_PAGES {
            let endpoint = match &next_after_id {
                Some(cursor) => format!(
                    "{base}/v1/models?limit=100&after_id={}",
                    percent_encode_query_component(cursor)
                ),
                None => format!("{base}/v1/models?limit=100"),
            };

            let body = fetch_get_bounded_with_retry(
                &self.client,
                &endpoint,
                &headers,
                BoundedGetOptions {
                    max_bytes: DEFAULT_MAX_MODELS_BODY_BYTES,
                    retry: self.config.retry_config(),
                    page_timeout,
                    total_deadline,
                },
                &cancel,
                active_secret.as_ref(),
            )
            .await?;

            let page: AnthropicModelsPage =
                serde_json::from_slice(&body).map_err(|err| CoreError::Provider {
                    code: Some("invalid_response".into()),
                    message: redact_message(
                        &format!("解析模型列表响应 JSON 失败: {err}"),
                        active_secret.as_ref(),
                    ),
                    retryable: false,
                    status_code: None,
                })?;

            for item in &page.data {
                if let Some(normalized) = normalize_model_id(&item.id)
                    && seen_models.insert(normalized.clone())
                {
                    models.push(normalized);
                }
            }

            if !page.has_more || page.data.is_empty() {
                break;
            }
            let Some(cursor) = page
                .last_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
            else {
                break;
            };
            if !seen_cursors.insert(cursor.clone()) {
                break;
            }
            next_after_id = Some(cursor);
        }

        Ok(models)
    }

    async fn open_stream(
        &self,
        request: ModelRequest,
        cancel: CancelToken,
    ) -> Result<ModelStream, CoreError> {
        // 建连前已取消或 base_url 空白时直接返回，确保零凭据访问与零网络请求。
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        let base = validate_base_url_non_empty(&self.config.base_url, "Anthropic")?;

        let encoded = encode_request(&request)?;
        let body_bytes =
            Bytes::from(
                serde_json::to_vec(&encoded).map_err(|err| CoreError::Internal {
                    message: format!("编码请求 JSON 字节失败: {err}"),
                })?,
            );

        let secret = load_required_secret(
            self.credentials.as_ref(),
            &self.config.credential_key,
            &cancel,
        )
        .await?;
        let headers = build_headers(&self.config, &secret, "text/event-stream")?;
        // 显式保留标准化后的活跃密钥供全链路（含 200 OK 建连后 SSE 流与传输错误）擦除，
        // 覆盖 AuthMode::ApiKey 的 x-api-key 与 AuthMode::Bearer 的 Authorization。
        let active_secret = active_secret_from_credential(&secret);
        drop(secret);

        let endpoint = format!("{base}/v1/messages");
        let response = send_post_stream_with_retry(
            &self.client,
            &endpoint,
            &headers,
            body_bytes,
            self.config.retry_config(),
            &cancel,
            active_secret.as_ref(),
        )
        .await?;

        Ok(Box::pin(spawn_sse_stream(
            response,
            cancel,
            active_secret,
            SseDecoder::new(),
        )))
    }
}

impl ModelProvider for AnthropicProvider {
    fn id(&self) -> &str {
        &self.config.provider_id
    }

    fn protocol(&self) -> ProtocolKind {
        ProtocolKind::AnthropicMessages
    }

    fn stream(
        &self,
        request: ModelRequest,
        cancel: CancelToken,
    ) -> BoxFuture<'_, Result<ModelStream, CoreError>> {
        Box::pin(self.open_stream(request, cancel))
    }
}

fn build_headers(
    config: &AnthropicConfig,
    secret: &SecretString,
    accept_mime: &'static str,
) -> Result<HeaderMap, CoreError> {
    let mut headers = HeaderMap::new();
    if accept_mime == "text/event-stream" {
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    }
    headers.insert(ACCEPT, HeaderValue::from_static(accept_mime));
    headers.insert(
        HeaderName::from_static("anthropic-version"),
        HeaderValue::from_static(ANTHROPIC_VERSION),
    );
    apply_extra_headers(&mut headers, &config.extra_headers)?;

    match config.auth_mode {
        AuthMode::ApiKey => {
            insert_x_api_key_auth_header(&mut headers, &config.credential_key, secret)?;
        }
        AuthMode::Bearer => {
            insert_bearer_auth_header(&mut headers, &config.credential_key, secret)?;
        }
    }

    Ok(headers)
}

#[derive(Debug, Deserialize)]
struct AnthropicModelsPage {
    data: Vec<AnthropicModelItem>,
    #[serde(default)]
    has_more: bool,
    #[serde(default)]
    last_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AnthropicModelItem {
    id: String,
}

fn percent_encode_query_component(raw: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(raw.len());
    for &byte in raw.as_bytes() {
        if matches!(
            byte,
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~'
        ) {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0F) as usize] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use agent_core::{CoreError, SecretString};
    use provider_common::{is_retryable_status, map_http_error, parse_retry_after, redact_message};
    use reqwest::header::{HeaderMap, HeaderValue, RETRY_AFTER};

    use super::{AnthropicConfig, AuthMode, build_headers};

    #[test]
    fn redacts_api_keys_and_bearer_tokens_in_error_messages() {
        let msg = concat!(
            "invalid x-api-key: sk-ant-api03-secret-99999 ",
            "sk-proj.secret123 ",
            "Bearer tok_abc123 ",
            "Bearer tok_88失败原因 ",
            "Bearer \"quoted_gw_tok\" ",
            "x-api-key=raw_key_42 ",
            "{\"detail\":\"bad auth\",\"x-api-key\":\"json_gw_tok_77\"}"
        );
        let redacted = redact_message(msg, None);
        for leak in [
            "sk-ant-api03-secret-99999",
            "sk-proj.secret123",
            "tok_abc123",
            "tok_88",
            "quoted_gw_tok",
            "raw_key_42",
            "json_gw_tok_77",
        ] {
            assert!(!redacted.contains(leak), "残留密钥 {leak}: {redacted}");
        }
        assert!(redacted.contains("[REDACTED]"));
        assert!(
            redacted.contains("失败原因"),
            "脱敏不得吞掉紧邻的多字节中文：{redacted}"
        );

        // 无固定前缀的非 sk- 网关令牌，借助活动密钥精确脱敏。
        let gw_secret = SecretString::new("gw-plain-999");
        let custom_err = map_http_error(
            401,
            br#"{"type":"error","error":{"type":"authentication_error","message":"invalid token: gw-plain-999"}}"#,
            Some(&gw_secret),
        );
        let text = format!("{custom_err}");
        assert!(
            !text.contains("gw-plain-999"),
            "未脱敏自定义网关令牌：{text}"
        );
        assert!(text.contains("[REDACTED]"));
    }

    #[test]
    fn parses_retry_after_and_classifies_http_statuses() {
        let mut h_zero = HeaderMap::new();
        h_zero.insert(RETRY_AFTER, HeaderValue::from_static("0"));
        assert_eq!(parse_retry_after(&h_zero), Some(Duration::ZERO));

        let mut h_secs = HeaderMap::new();
        h_secs.insert(RETRY_AFTER, HeaderValue::from_static("30"));
        assert_eq!(parse_retry_after(&h_secs), Some(Duration::from_secs(30)));

        let mut h_huge = HeaderMap::new();
        h_huge.insert(RETRY_AFTER, HeaderValue::from_static("999999"));
        assert_eq!(parse_retry_after(&h_huge), Some(Duration::from_secs(300)));

        for retryable in [429, 500, 502, 503, 504, 529] {
            assert!(is_retryable_status(retryable));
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
        for fatal in [400, 401, 403, 404, 422, 501, 505] {
            assert!(!is_retryable_status(fatal));
            let err = map_http_error(fatal, b"client rejected", None);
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
    fn builds_sensitive_auth_headers_and_accepts_mixed_case_extra_headers() {
        let config = AnthropicConfig {
            auth_mode: AuthMode::ApiKey,
            extra_headers: vec![("X-Custom-Trace".into(), "trace-123".into())],
            ..AnthropicConfig::default()
        };
        let secret = SecretString::new("sk-ant-header-test-999");
        let headers =
            build_headers(&config, &secret, "text/event-stream").expect("构建请求头应成功");
        let auth = headers.get("x-api-key").expect("必须包含 x-api-key");
        assert!(auth.is_sensitive(), "认证头必须标记为 sensitive");
        assert_eq!(
            headers.get("accept").and_then(|v| v.to_str().ok()),
            Some("text/event-stream")
        );
        assert_eq!(
            headers.get("x-custom-trace").and_then(|v| v.to_str().ok()),
            Some("trace-123")
        );

        let json_headers =
            build_headers(&config, &secret, "application/json").expect("构建模型请求头应成功");
        assert_eq!(
            json_headers.get("accept").and_then(|v| v.to_str().ok()),
            Some("application/json")
        );
        assert!(json_headers.get("content-type").is_none());

        let empty_secret = SecretString::new("   ");
        assert!(matches!(
            build_headers(&config, &empty_secret, "text/event-stream"),
            Err(CoreError::Credential { .. })
        ));
    }

    #[test]
    fn normalizes_model_ids_and_percent_encodes_query_cursors() {
        assert_eq!(
            super::normalize_model_id("  claude-sonnet-4-5  ").as_deref(),
            Some("claude-sonnet-4-5")
        );
        assert_eq!(super::normalize_model_id("   "), None);
        assert_eq!(super::normalize_model_id("bad\nid"), None);
        assert_eq!(
            super::normalize_model_id(&"a".repeat(super::MAX_MODEL_ID_CHARS + 1)),
            None
        );
        assert_eq!(
            super::percent_encode_query_component("a/b+c?d=e&f=1~_.-"),
            "a%2Fb%2Bc%3Fd%3De%26f%3D1~_.-"
        );
    }
}
