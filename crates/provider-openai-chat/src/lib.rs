#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]
//! OpenAI Chat Completions (`/v1/chat/completions`) 流式协议适配器。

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

pub use agent_core::DEFAULT_API_PATH_PREFIX;
pub use provider_common::{MAX_MODEL_ID_CHARS, normalize_model_id};

/// OpenAI 官方 API 默认根地址。
pub const DEFAULT_BASE_URL: &str = "https://api.openai.com";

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
    /// 仅 OpenAI 官方端点开启 `prompt_cache_key` 及模型安全保留参数透传；第三方兼容网关保持 `false`（ADR-0033 第 2 节）。
    pub supports_prompt_cache_params: bool,
    /// 流式 POST 三阶段超时（建连/响应头、TTFB、SSE 帧间空闲）。
    pub stream_timeouts: StreamTimeoutConfig,
    /// 仅用于非流式 GET `list_models` 的短重试配置（流式 POST 固定零内部重试）。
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
            supports_prompt_cache_params: false,
            stream_timeouts: StreamTimeoutConfig::default(),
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
    client: ResettableHttpClient,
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
    /// 使用默认可重置 `ResettableHttpClient` 创建适配器。
    pub fn new(
        config: OpenAiChatConfig,
        credentials: Arc<dyn CredentialStore>,
    ) -> Result<Self, CoreError> {
        let client = ResettableHttpClient::new_default()?;
        Ok(Self::with_resettable_client(config, credentials, client))
    }

    /// 使用外部提供的固定 `reqwest::Client` 创建适配器（测试注入的 `no_proxy` 客户端在 `reset_transport` 时不被覆盖）。
    #[must_use]
    pub fn with_client(
        config: OpenAiChatConfig,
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
        config: OpenAiChatConfig,
        credentials: Arc<dyn CredentialStore>,
        client: ResettableHttpClient,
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
        let endpoint = format!("{base}{prefix}/models");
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
        let base = validate_base_url_non_empty(&self.config.base_url, "OpenAI Chat Completions")?;
        let prefix = normalize_api_path_prefix(&self.config.api_path_prefix)?;

        let encoded = encode_request(&request, &self.config)?;
        let endpoint = format!("{base}{prefix}/chat/completions");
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

    fn reset_transport(&self) {
        self.client.reset();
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

    use super::{OpenAiChatConfig, build_headers, normalize_api_path_prefix};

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
