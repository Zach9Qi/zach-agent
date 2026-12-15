//! 三协议模型适配器共享的认证头准备、可重置 HTTP 客户端、单次直出流式 POST 建连与 OpenAI 风格 `list_models` 编排样板。

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use agent_core::{
    CancelToken, CoreError, CredentialStore, ModelStream, SecretString, read_unpoisoned,
    write_unpoisoned,
};
use bytes::Bytes;
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderValue};
use serde_json::Value;

use crate::DEFAULT_MAX_MODELS_BODY_BYTES;
use crate::http::{
    BoundedGetOptions, RetryConfig, StreamTimeoutConfig, active_secret_from_credential,
    apply_extra_headers, build_default_client, fetch_get_bounded_with_retry,
    insert_bearer_auth_header, load_required_secret, send_post_stream,
};
use crate::sse::{SseEventDecoder, spawn_sse_stream};
use crate::wire::parse_openai_models_response;

type ClientFactory = Arc<dyn Fn() -> Result<reqwest::Client, CoreError> + Send + Sync>;

struct ResettableHttpClientInner {
    client: RwLock<reqwest::Client>,
    factory: Option<ClientFactory>,
    reset_count: AtomicU64,
}

/// 可按需重建连接池的共享 HTTP 客户端句柄（ADR-0034 第 2 节）。
///
/// - 生产模式（[`Self::new_default`] / [`Self::with_factory`]）：`reset()` 通过工厂构造全新 `reqwest::Client`，
///   绕开半开/僵死 HTTP/2 连接池（正在进行中的请求仍持有旧客户端 `Arc` 句柄，互不干扰）；
/// - 固定模式（[`Self::from_fixed_client`]）：`reset()` 为空操作，保证测试注入的 `no_proxy` 或自定义客户端不被覆盖。
#[derive(Clone)]
pub struct ResettableHttpClient {
    inner: Arc<ResettableHttpClientInner>,
}

impl fmt::Debug for ResettableHttpClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResettableHttpClient")
            .field("reconstructible", &self.inner.factory.is_some())
            .field("reset_count", &self.reset_count())
            .finish_non_exhaustive()
    }
}

impl ResettableHttpClient {
    /// 使用默认客户端工厂构造可重建客户端。
    pub fn new_default() -> Result<Self, CoreError> {
        Self::with_factory(build_default_client)
    }

    /// 使用自定义客户端工厂构造可重建客户端（立即调用一次生成初始实例）。
    pub fn with_factory<F>(factory: F) -> Result<Self, CoreError>
    where
        F: Fn() -> Result<reqwest::Client, CoreError> + Send + Sync + 'static,
    {
        let initial = factory()?;
        Ok(Self {
            inner: Arc::new(ResettableHttpClientInner {
                client: RwLock::new(initial),
                factory: Some(Arc::new(factory)),
                reset_count: AtomicU64::new(0),
            }),
        })
    }

    /// 封装固定外部客户端（`reset()` 不覆盖该实例，供单测与 `e2e_harness` 保护 `no_proxy` 客户端）。
    #[must_use]
    pub fn from_fixed_client(client: reqwest::Client) -> Self {
        Self {
            inner: Arc::new(ResettableHttpClientInner {
                client: RwLock::new(client),
                factory: None,
                reset_count: AtomicU64::new(0),
            }),
        }
    }

    /// 克隆当前活跃的 `reqwest::Client` 句柄（底层为轻量 `Arc` 克隆）。
    #[must_use]
    pub fn client(&self) -> reqwest::Client {
        read_unpoisoned(&self.inner.client).clone()
    }

    /// 按工厂重建并替换底层客户端；若为固定模式或工厂构建失败则保留现有客户端并返回 `false`。
    pub fn reset(&self) -> bool {
        let Some(factory) = &self.inner.factory else {
            return false;
        };
        let Ok(next) = factory() else {
            return false;
        };
        *write_unpoisoned(&self.inner.client) = next;
        self.inner.reset_count.fetch_add(1, Ordering::Relaxed);
        true
    }

    /// 返回是否启用了工厂重建模式。
    #[must_use]
    pub fn is_reconstructible(&self) -> bool {
        self.inner.factory.is_some()
    }

    /// 返回已成功执行客户端重建的次数。
    #[must_use]
    pub fn reset_count(&self) -> u64 {
        self.inner.reset_count.load(Ordering::Relaxed)
    }
}

/// 共享的非流式 GET（`list_models`）Provider HTTP 请求上下文。
#[derive(Clone, Copy)]
pub struct ProviderRequestContext<'a> {
    pub client: &'a reqwest::Client,
    pub credentials: &'a dyn CredentialStore,
    pub credential_key: &'a str,
    pub endpoint: &'a str,
    pub retry: RetryConfig,
}

impl fmt::Debug for ProviderRequestContext<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderRequestContext")
            .field("credential_key", &self.credential_key)
            .field("endpoint", &self.endpoint)
            .field("retry", &self.retry)
            .finish_non_exhaustive()
    }
}

/// 共享的单次直出流式 POST 请求上下文（无传输层静默重试，按三阶段超时约束）。
#[derive(Clone, Copy)]
pub struct StreamRequestContext<'a> {
    pub client: &'a reqwest::Client,
    pub credentials: &'a dyn CredentialStore,
    pub credential_key: &'a str,
    pub endpoint: &'a str,
    pub timeouts: StreamTimeoutConfig,
}

impl fmt::Debug for StreamRequestContext<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamRequestContext")
            .field("credential_key", &self.credential_key)
            .field("endpoint", &self.endpoint)
            .field("timeouts", &self.timeouts)
            .finish_non_exhaustive()
    }
}

/// 构造 OpenAI 协议族通用的 Bearer 认证请求头（流式请求附带 `Content-Type: application/json`）。
pub fn build_bearer_headers(
    extra_headers: &[(String, String)],
    credential_key: &str,
    secret: &SecretString,
    accept_mime: &'static str,
) -> Result<HeaderMap, CoreError> {
    let mut headers = HeaderMap::new();
    if accept_mime == "text/event-stream" {
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    }
    headers.insert(ACCEPT, HeaderValue::from_static(accept_mime));
    apply_extra_headers(&mut headers, extra_headers)?;
    insert_bearer_auth_header(&mut headers, credential_key, secret)?;
    Ok(headers)
}

/// 按需读取必填凭据、构建请求头并提取供全链路脱敏的 `active_secret` 后立即释放明文凭据。
pub async fn prepare_authenticated_headers<BuildHeaders>(
    credentials: &dyn CredentialStore,
    credential_key: &str,
    cancel: &CancelToken,
    build_headers: BuildHeaders,
) -> Result<(HeaderMap, Option<SecretString>), CoreError>
where
    BuildHeaders: FnOnce(&SecretString) -> Result<HeaderMap, CoreError>,
{
    let secret = load_required_secret(credentials, credential_key, cancel).await?;
    let headers = build_headers(&secret)?;
    let active_secret = active_secret_from_credential(&secret);
    drop(secret);
    Ok((headers, active_secret))
}

/// 统一的流式 JSON POST 单次直出建连与 SSE 解码启动样板（供三协议 `open_stream` 复用）。
pub async fn open_json_sse_stream<D, BuildHeaders>(
    ctx: StreamRequestContext<'_>,
    encoded_body: &Value,
    cancel: CancelToken,
    build_headers: BuildHeaders,
    decoder: D,
) -> Result<ModelStream, CoreError>
where
    D: SseEventDecoder,
    BuildHeaders: FnOnce(&SecretString) -> Result<HeaderMap, CoreError>,
{
    let body_bytes =
        Bytes::from(
            serde_json::to_vec(encoded_body).map_err(|err| CoreError::Internal {
                message: format!("编码请求 JSON 字节失败: {err}"),
            })?,
        );

    let (headers, active_secret) =
        prepare_authenticated_headers(ctx.credentials, ctx.credential_key, &cancel, build_headers)
            .await?;

    let response = send_post_stream(
        ctx.client,
        ctx.endpoint,
        &headers,
        body_bytes,
        ctx.timeouts,
        &cancel,
        active_secret.as_ref(),
    )
    .await?;

    Ok(Box::pin(spawn_sse_stream(
        response,
        ctx.timeouts,
        cancel,
        active_secret,
        decoder,
    )))
}

/// 统一的 OpenAI 风格单页 `/models` 拉取与归一化去重样板（供 Chat Completions 与 Responses 共用）。
pub async fn fetch_openai_models<BuildHeaders>(
    ctx: ProviderRequestContext<'_>,
    page_timeout: Duration,
    total_timeout: Duration,
    cancel: &CancelToken,
    build_headers: BuildHeaders,
) -> Result<Vec<String>, CoreError>
where
    BuildHeaders: FnOnce(&SecretString) -> Result<HeaderMap, CoreError>,
{
    let (headers, active_secret) =
        prepare_authenticated_headers(ctx.credentials, ctx.credential_key, cancel, build_headers)
            .await?;

    let total_deadline = tokio::time::Instant::now() + total_timeout;
    let body = fetch_get_bounded_with_retry(
        ctx.client,
        ctx.endpoint,
        &headers,
        BoundedGetOptions {
            max_bytes: DEFAULT_MAX_MODELS_BODY_BYTES,
            retry: ctx.retry,
            page_timeout,
            total_deadline,
        },
        cancel,
        active_secret.as_ref(),
    )
    .await?;

    parse_openai_models_response(&body, active_secret.as_ref())
}
