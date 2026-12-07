//! OpenAI Chat Completions (`/v1/chat/completions`) 流式协议适配器。

mod encode;
mod sse;

use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use agent_core::{
    BoxFuture, CancelToken, CoreError, CredentialStore, ModelProvider, ModelRequest, ModelStream,
    ProtocolKind, SecretString,
};
use bytes::Bytes;
use provider_common::{
    BoundedGetOptions, DEFAULT_LIST_MODELS_PAGE_TIMEOUT, DEFAULT_LIST_MODELS_TOTAL_TIMEOUT,
    DEFAULT_MAX_MODELS_BODY_BYTES, RetryConfig, active_secret_from_credential, apply_extra_headers,
    build_default_client, fetch_get_bounded_with_retry, insert_bearer_auth_header,
    load_required_secret, redact_message, send_post_stream_with_retry, spawn_sse_stream,
    validate_base_url_non_empty,
};
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderValue};
use serde::Deserialize;

use crate::encode::encode_request;
use crate::sse::SseDecoder;

pub use provider_common::{MAX_MODEL_ID_CHARS, normalize_model_id};

/// OpenAI 官方 API 默认根地址。
pub const DEFAULT_BASE_URL: &str = "https://api.openai.com";

/// OpenAI Chat Completions 默认接口路径前缀（ADR-0021 第 3 节）。
pub const DEFAULT_API_PATH_PREFIX: &str = "/v1";

/// 顶层 `system` 提示词在 `messages[0]` 中使用的角色名。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SystemRole {
    /// OpenAI 现行默认角色：`"developer"`。
    #[default]
    Developer,
    /// 旧版与多数 OpenAI 兼容网关使用的角色：`"system"`。
    System,
}

/// 最大输出 Token 数量对应的请求体字段名。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MaxTokensParam {
    /// OpenAI 现行默认字段：`"max_completion_tokens"`。
    #[default]
    MaxCompletionTokens,
    /// 旧版与部分兼容网关使用的字段：`"max_tokens"`。
    MaxTokens,
}

/// OpenAI Chat Completions 适配器配置（不持有明文密钥，密钥统一从 `CredentialStore` 按需读取）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenAiChatConfig {
    pub provider_id: String,
    pub base_url: String,
    pub api_path_prefix: String,
    pub credential_key: String,
    pub extra_headers: Vec<(String, String)>,
    pub system_role: SystemRole,
    pub max_tokens_param: MaxTokensParam,
    pub include_usage: bool,
    pub max_retries: u32,
    pub initial_backoff: Duration,
    pub max_backoff: Duration,
}

impl Default for OpenAiChatConfig {
    fn default() -> Self {
        let retry = RetryConfig::default();
        Self {
            provider_id: "openai-chat".to_owned(),
            base_url: DEFAULT_BASE_URL.to_owned(),
            api_path_prefix: DEFAULT_API_PATH_PREFIX.to_owned(),
            credential_key: "openai".to_owned(),
            extra_headers: Vec::new(),
            system_role: SystemRole::Developer,
            max_tokens_param: MaxTokensParam::MaxCompletionTokens,
            include_usage: true,
            max_retries: retry.max_retries,
            initial_backoff: retry.initial_backoff,
            max_backoff: retry.max_backoff,
        }
    }
}

impl OpenAiChatConfig {
    const fn retry_config(&self) -> RetryConfig {
        RetryConfig {
            max_retries: self.max_retries,
            initial_backoff: self.initial_backoff,
            max_backoff: self.max_backoff,
        }
    }
}

/// 实现 `agent_core::ModelProvider` 的 OpenAI Chat Completions 流式适配器。
pub struct OpenAiChatProvider {
    config: OpenAiChatConfig,
    credentials: Arc<dyn CredentialStore>,
    client: reqwest::Client,
}

impl fmt::Debug for OpenAiChatProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenAiChatProvider")
            .field("provider_id", &self.config.provider_id)
            .field("base_url", &self.config.base_url)
            .field("api_path_prefix", &self.config.api_path_prefix)
            .field("credential_key", &self.config.credential_key)
            .field("system_role", &self.config.system_role)
            .field("max_tokens_param", &self.config.max_tokens_param)
            .field("include_usage", &self.config.include_usage)
            .finish_non_exhaustive()
    }
}

impl OpenAiChatProvider {
    /// 使用默认 `reqwest::Client` 创建适配器。
    pub fn new(
        config: OpenAiChatConfig,
        credentials: Arc<dyn CredentialStore>,
    ) -> Result<Self, CoreError> {
        let client = build_default_client()?;
        Ok(Self::with_client(config, credentials, client))
    }

    /// 使用外部提供的 `reqwest::Client` 创建适配器（便于共享连接池或本地测试禁用代理）。
    #[must_use]
    pub fn with_client(
        config: OpenAiChatConfig,
        credentials: Arc<dyn CredentialStore>,
        client: reqwest::Client,
    ) -> Self {
        Self {
            config,
            credentials,
            client,
        }
    }

    /// 拉取当前配置网关的可用模型列表（`GET {base_url}{api_path_prefix}/models`，含有界流读取、超时与脱敏）。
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
        let base = validate_base_url_non_empty(&self.config.base_url, "OpenAI Chat Completions")?;
        let prefix = normalize_api_path_prefix(&self.config.api_path_prefix)?;

        let secret = load_required_secret(
            self.credentials.as_ref(),
            &self.config.credential_key,
            &cancel,
        )
        .await?;
        let headers = build_headers(&self.config, &secret, "application/json")?;
        let active_secret = active_secret_from_credential(&secret);
        drop(secret);

        let endpoint = format!("{base}{prefix}/models");
        let total_deadline = tokio::time::Instant::now() + total_timeout;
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

        let parsed: OpenAiModelsResponse =
            serde_json::from_slice(&body).map_err(|err| CoreError::Provider {
                code: Some("invalid_response".into()),
                message: redact_message(
                    &format!("解析模型列表响应 JSON 失败: {err}"),
                    active_secret.as_ref(),
                ),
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

    async fn open_stream(
        &self,
        request: ModelRequest,
        cancel: CancelToken,
    ) -> Result<ModelStream, CoreError> {
        // 建连前已取消或 base_url 空白时直接返回，确保零凭据访问与零网络请求。
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        let base = validate_base_url_non_empty(&self.config.base_url, "OpenAI Chat Completions")?;
        let prefix = normalize_api_path_prefix(&self.config.api_path_prefix)?;

        let encoded = encode_request(&request, &self.config)?;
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
        // 显式保留标准化后的活跃密钥供全链路（含 200 OK 建连后 SSE 流与传输错误）擦除。
        let active_secret = active_secret_from_credential(&secret);
        drop(secret);

        let endpoint = format!("{base}{prefix}/chat/completions");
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

impl ModelProvider for OpenAiChatProvider {
    fn id(&self) -> &str {
        &self.config.provider_id
    }

    fn protocol(&self) -> ProtocolKind {
        ProtocolKind::OpenAiChatCompletions
    }

    fn stream(
        &self,
        request: ModelRequest,
        cancel: CancelToken,
    ) -> BoxFuture<'_, Result<ModelStream, CoreError>> {
        Box::pin(self.open_stream(request, cancel))
    }
}

fn normalize_api_path_prefix(raw: &str) -> Result<&str, CoreError> {
    if raw.chars().any(char::is_control)
        || raw.contains('?')
        || raw.contains('#')
        || raw.contains('\\')
    {
        return Err(CoreError::InvalidInput {
            message: "OpenAI Chat Completions 的 api_path_prefix 包含非法字符".into(),
        });
    }
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Ok("");
    }
    if !trimmed.starts_with('/') {
        return Err(CoreError::InvalidInput {
            message: "OpenAI Chat Completions 的 api_path_prefix 必须为空串或以 `/` 开头".into(),
        });
    }
    Ok(trimmed)
}

fn build_headers(
    config: &OpenAiChatConfig,
    secret: &SecretString,
    accept_mime: &'static str,
) -> Result<HeaderMap, CoreError> {
    let mut headers = HeaderMap::new();
    if accept_mime == "text/event-stream" {
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    }
    headers.insert(ACCEPT, HeaderValue::from_static(accept_mime));
    apply_extra_headers(&mut headers, &config.extra_headers)?;
    insert_bearer_auth_header(&mut headers, &config.credential_key, secret)?;
    Ok(headers)
}

#[derive(Debug, Deserialize)]
struct OpenAiModelsResponse {
    data: Vec<OpenAiModelItem>,
}

#[derive(Debug, Deserialize)]
struct OpenAiModelItem {
    id: String,
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use agent_core::{CoreError, SecretString};
    use provider_common::{
        backoff_delay, is_retryable_status, map_http_error, parse_retry_after, redact_message,
    };
    use reqwest::header::{HeaderMap, HeaderValue, RETRY_AFTER};

    use super::{OpenAiChatConfig, build_headers, normalize_api_path_prefix};

    #[test]
    fn redacts_api_keys_and_bearer_tokens_in_error_messages() {
        let msg = concat!(
            "Incorrect API key provided: sk-proj-secret-99999 ",
            "sk-proj.secret123 ",
            "Bearer tok_abc123 ",
            "Bearer \"quoted_gw_tok\" ",
            "api_key=raw_key_42 ",
            "{\"detail\":\"bad auth\",\"authorization\":\"Bearer json_gw_tok_77\"} ",
            "Bearer cn_tok_88失败原因"
        );
        let redacted = redact_message(msg, None);
        for leak in [
            "sk-proj-secret-99999",
            "sk-proj.secret123",
            "tok_abc123",
            "quoted_gw_tok",
            "raw_key_42",
            "json_gw_tok_77",
            "cn_tok_88",
        ] {
            assert!(!redacted.contains(leak), "残留密钥 {leak}: {redacted}");
        }
        assert!(redacted.contains("[REDACTED]"));
        assert!(
            redacted.contains("失败原因"),
            "脱敏不应吞掉紧邻的中文提示：{redacted}"
        );

        let gw_secret = SecretString::new("gw-plain-999");
        let custom_err = map_http_error(
            401,
            br#"{"error":{"message":"invalid token: gw-plain-999","type":"invalid_request_error","code":"invalid_api_key"}}"#,
            Some(&gw_secret),
        );
        match &custom_err {
            CoreError::Provider {
                code,
                retryable,
                status_code,
                ..
            } => {
                assert_eq!(code.as_deref(), Some("invalid_api_key"));
                assert!(!retryable);
                assert_eq!(*status_code, Some(401));
            }
            other => panic!("预期 CoreError::Provider，实际：{other:?}"),
        }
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
    fn builds_sensitive_bearer_header_and_rejects_empty_or_invalid_secret() {
        let config = OpenAiChatConfig {
            extra_headers: vec![("X-Custom-Trace".into(), "trace-456".into())],
            ..OpenAiChatConfig::default()
        };
        let secret = SecretString::new("sk-proj-header-test-999");
        let headers =
            build_headers(&config, &secret, "text/event-stream").expect("构建请求头应成功");
        let auth = headers
            .get("authorization")
            .expect("必须包含 authorization");
        assert!(auth.is_sensitive(), "认证头必须标记为 sensitive");
        assert_eq!(auth.to_str().ok(), Some("Bearer sk-proj-header-test-999"));
        assert_eq!(
            headers.get("accept").and_then(|v| v.to_str().ok()),
            Some("text/event-stream")
        );
        assert_eq!(
            headers.get("x-custom-trace").and_then(|v| v.to_str().ok()),
            Some("trace-456")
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

        let invalid_secret = SecretString::new("sk-bad\r\ninjected");
        let err = build_headers(&config, &invalid_secret, "text/event-stream")
            .expect_err("非法字符必须报错");
        assert!(matches!(err, CoreError::InvalidInput { .. }));
        assert!(!format!("{err}").contains("sk-bad"));
    }

    #[test]
    fn computes_exponential_backoff_and_caps_at_max_backoff() {
        let cfg = OpenAiChatConfig {
            initial_backoff: Duration::from_millis(50),
            max_backoff: Duration::from_millis(300),
            ..OpenAiChatConfig::default()
        };
        let retry = cfg.retry_config();
        assert_eq!(backoff_delay(&retry, 0), Duration::from_millis(50));
        assert_eq!(backoff_delay(&retry, 1), Duration::from_millis(100));
        assert_eq!(backoff_delay(&retry, 2), Duration::from_millis(200));
        assert_eq!(backoff_delay(&retry, 3), Duration::from_millis(300));
        assert_eq!(backoff_delay(&retry, 20), Duration::from_millis(300));
    }

    #[test]
    fn normalizes_and_validates_api_path_prefix() {
        assert_eq!(normalize_api_path_prefix("").unwrap(), "");
        assert_eq!(normalize_api_path_prefix("/").unwrap(), "");
        assert_eq!(normalize_api_path_prefix("/v1").unwrap(), "/v1");
        assert_eq!(normalize_api_path_prefix("/v4/").unwrap(), "/v4");
        for bad in ["v1", "api/v1", "/v1?a=1", "/v1#frag", "/v1\\x", "/v1\n"] {
            assert!(
                matches!(
                    normalize_api_path_prefix(bad),
                    Err(CoreError::InvalidInput { .. })
                ),
                "应拒绝非法前缀 {bad:?}"
            );
        }
    }
}
