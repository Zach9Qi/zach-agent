#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]
//! OpenAI Responses (`/v1/responses`) 流式协议适配器。

mod encode;
mod sse;

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use agent_core::{
    BoxFuture, CancelToken, CoreError, CredentialStore, ModelProvider, ModelRequest, ModelStream,
    ProtocolKind, SecretString,
};
use provider_common::{
    DEFAULT_LIST_MODELS_PAGE_TIMEOUT, DEFAULT_LIST_MODELS_TOTAL_TIMEOUT, ProviderRequestContext,
    ResettableHttpClient, RetryConfig, StreamRequestContext, StreamTimeoutConfig,
    build_bearer_headers, fetch_openai_models, open_json_sse_stream, validate_base_url_non_empty,
};
use reqwest::header::HeaderMap;

use crate::encode::encode_request;
use crate::sse::SseDecoder;

pub use provider_common::{MAX_MODEL_ID_CHARS, normalize_model_id};

/// OpenAI 官方 API 默认根地址。
pub const DEFAULT_BASE_URL: &str = "https://api.openai.com";

/// OpenAI Responses 适配器配置（不持有明文密钥，密钥统一从 `CredentialStore` 按需读取）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenAiResponsesConfig {
    pub provider_id: String,
    pub base_url: String,
    pub credential_key: String,
    pub extra_headers: Vec<(String, String)>,
    /// 是否由服务端持久化响应状态；默认 `None` 走无状态（`store: false`）。
    pub store: Option<bool>,
    /// 显式有状态调用方可选传入的上一轮响应 ID；默认 `None`。
    pub previous_response_id: Option<String>,
    /// 是否向官方 OpenAI 端点按模型族发送扩展缓存保留参数（`prompt_cache_retention` / `prompt_cache_options`）。
    pub supports_prompt_cache_retention: bool,
    /// 流式 POST 三阶段超时（建连/响应头、TTFB、SSE 帧间空闲）。
    pub stream_timeouts: StreamTimeoutConfig,
    /// 仅用于非流式 GET `list_models` 的短重试配置（流式 POST 固定零内部重试）。
    pub max_retries: u32,
    pub initial_backoff: Duration,
    pub max_backoff: Duration,
}

impl Default for OpenAiResponsesConfig {
    fn default() -> Self {
        let retry = RetryConfig::default();
        Self {
            provider_id: "openai-responses".to_owned(),
            base_url: DEFAULT_BASE_URL.to_owned(),
            credential_key: "openai".to_owned(),
            extra_headers: Vec::new(),
            store: None,
            previous_response_id: None,
            supports_prompt_cache_retention: true,
            stream_timeouts: StreamTimeoutConfig::default(),
            max_retries: retry.max_retries,
            initial_backoff: retry.initial_backoff,
            max_backoff: retry.max_backoff,
        }
    }
}

impl OpenAiResponsesConfig {
    const fn retry_config(&self) -> RetryConfig {
        RetryConfig {
            max_retries: self.max_retries,
            initial_backoff: self.initial_backoff,
            max_backoff: self.max_backoff,
        }
    }
}

/// 实现 `agent_core::ModelProvider` 的 OpenAI Responses 流式适配器。
pub struct OpenAiResponsesProvider {
    config: OpenAiResponsesConfig,
    credentials: Arc<dyn CredentialStore>,
    client: ResettableHttpClient,
}

impl fmt::Debug for OpenAiResponsesProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenAiResponsesProvider")
            .field("provider_id", &self.config.provider_id)
            .field("base_url", &self.config.base_url)
            .field("credential_key", &self.config.credential_key)
            .field("store", &self.config.store)
            .field("previous_response_id", &self.config.previous_response_id)
            .finish_non_exhaustive()
    }
}

impl OpenAiResponsesProvider {
    /// 使用默认可重置 `ResettableHttpClient` 创建适配器。
    pub fn new(
        config: OpenAiResponsesConfig,
        credentials: Arc<dyn CredentialStore>,
    ) -> Result<Self, CoreError> {
        let client = ResettableHttpClient::new_default()?;
        Ok(Self::with_resettable_client(config, credentials, client))
    }

    /// 使用外部提供的固定 `reqwest::Client` 创建适配器（测试注入的 `no_proxy` 客户端在 `reset_transport` 时不被覆盖）。
    #[must_use]
    pub fn with_client(
        config: OpenAiResponsesConfig,
        credentials: Arc<dyn CredentialStore>,
        client: reqwest::Client,
    ) -> Self {
        Self::with_resettable_client(
            config,
            credentials,
            ResettableHttpClient::from_fixed_client(client),
        )
    }

    /// 使用可重置 HTTP 客户端句柄创建适配器（供 `RuntimeOrchestrator` 接入连接池重建能力）。
    #[must_use]
    pub fn with_resettable_client(
        config: OpenAiResponsesConfig,
        credentials: Arc<dyn CredentialStore>,
        client: ResettableHttpClient,
    ) -> Self {
        Self {
            config,
            credentials,
            client,
        }
    }

    /// 拉取当前配置网关的可用模型列表（`GET {base_url}/v1/models`，含有界流读取、超时与脱敏）。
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
        let base = validate_base_url_non_empty(&self.config.base_url, "OpenAI Responses")?;
        let endpoint = format!("{base}/v1/models");
        let http_client = self.client.client();
        fetch_openai_models(
            ProviderRequestContext {
                client: &http_client,
                credentials: self.credentials.as_ref(),
                credential_key: &self.config.credential_key,
                endpoint: &endpoint,
                retry: self.config.retry_config(),
            },
            page_timeout,
            total_timeout,
            &cancel,
            |secret| build_headers(&self.config, secret, "application/json"),
        )
        .await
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
        let base = validate_base_url_non_empty(&self.config.base_url, "OpenAI Responses")?;

        let encoded = encode_request(&request, &self.config)?;
        let endpoint = format!("{base}/v1/responses");
        let http_client = self.client.client();
        open_json_sse_stream(
            StreamRequestContext {
                client: &http_client,
                credentials: self.credentials.as_ref(),
                credential_key: &self.config.credential_key,
                endpoint: &endpoint,
                timeouts: self.config.stream_timeouts,
            },
            &encoded,
            cancel,
            |secret| build_headers(&self.config, secret, "text/event-stream"),
            SseDecoder::new(),
        )
        .await
    }
}

impl ModelProvider for OpenAiResponsesProvider {
    fn id(&self) -> &str {
        &self.config.provider_id
    }

    fn protocol(&self) -> ProtocolKind {
        ProtocolKind::OpenAiResponses
    }

    fn stream(
        &self,
        request: ModelRequest,
        cancel: CancelToken,
    ) -> BoxFuture<'_, Result<ModelStream, CoreError>> {
        Box::pin(self.open_stream(request, cancel))
    }

    fn reset_transport(&self) {
        self.client.reset();
    }
}

fn build_headers(
    config: &OpenAiResponsesConfig,
    secret: &SecretString,
    accept_mime: &'static str,
) -> Result<HeaderMap, CoreError> {
    build_bearer_headers(
        &config.extra_headers,
        &config.credential_key,
        secret,
        accept_mime,
    )
}

#[cfg(test)]
mod tests {
    use agent_core::{CoreError, SecretString};

    use super::{OpenAiResponsesConfig, build_headers};

    #[test]
    fn builds_sensitive_bearer_header_and_rejects_empty_or_invalid_secret() {
        let config = OpenAiResponsesConfig {
            extra_headers: vec![("X-Custom-Trace".into(), "trace-456".into())],
            ..OpenAiResponsesConfig::default()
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
    fn provider_new_and_debug_expose_metadata_without_secrets() {
        use std::sync::Arc;

        use agent_core::{BoxFuture, CredentialStore, ModelProvider, ProtocolKind};

        struct DummyStore;
        impl CredentialStore for DummyStore {
            fn get_secret<'a>(
                &'a self,
                _key: &'a str,
            ) -> BoxFuture<'a, Result<Option<SecretString>, CoreError>> {
                Box::pin(async { Ok(None) })
            }
            fn set_secret<'a>(
                &'a self,
                _key: &'a str,
                _secret: SecretString,
            ) -> BoxFuture<'a, Result<(), CoreError>> {
                Box::pin(async { Ok(()) })
            }
            fn delete_secret<'a>(&'a self, _key: &'a str) -> BoxFuture<'a, Result<(), CoreError>> {
                Box::pin(async { Ok(()) })
            }
        }

        let provider = super::OpenAiResponsesProvider::new(
            OpenAiResponsesConfig::default(),
            Arc::new(DummyStore),
        )
        .expect("默认配置构造 provider 应成功");
        assert_eq!(provider.id(), "openai-responses");
        assert_eq!(provider.protocol(), ProtocolKind::OpenAiResponses);
        let dbg = format!("{provider:?}");
        assert!(dbg.contains("OpenAiResponsesProvider"));
        assert!(dbg.contains("openai-responses"));
    }
}
