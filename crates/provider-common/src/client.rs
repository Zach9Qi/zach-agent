//! 三协议模型适配器共享的认证头准备、流式 POST 建连与 OpenAI 风格 `list_models` 编排样板。

use std::time::Duration;

use agent_core::{CancelToken, CoreError, CredentialStore, ModelStream, SecretString};
use bytes::Bytes;
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderValue};
use serde_json::Value;

use crate::DEFAULT_MAX_MODELS_BODY_BYTES;
use crate::http::{
    BoundedGetOptions, RetryConfig, active_secret_from_credential, apply_extra_headers,
    fetch_get_bounded_with_retry, insert_bearer_auth_header, load_required_secret,
    send_post_stream_with_retry,
};
use crate::sse::{SseEventDecoder, spawn_sse_stream};
use crate::wire::parse_openai_models_response;

/// 共享的 Provider HTTP 请求上下文（收束客户端、凭据源、目标地址与重试策略）。
#[derive(Clone, Copy)]
pub struct ProviderRequestContext<'a> {
    pub client: &'a reqwest::Client,
    pub credentials: &'a dyn CredentialStore,
    pub credential_key: &'a str,
    pub endpoint: &'a str,
    pub retry: RetryConfig,
}

impl std::fmt::Debug for ProviderRequestContext<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderRequestContext")
            .field("credential_key", &self.credential_key)
            .field("endpoint", &self.endpoint)
            .field("retry", &self.retry)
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

/// 统一的流式 JSON POST 建连与 SSE 解码启动样板（供三协议 `open_stream` 复用）。
pub async fn open_json_sse_stream<D, BuildHeaders>(
    ctx: ProviderRequestContext<'_>,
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

    let response = send_post_stream_with_retry(
        ctx.client,
        ctx.endpoint,
        &headers,
        body_bytes,
        ctx.retry,
        &cancel,
        active_secret.as_ref(),
    )
    .await?;

    Ok(Box::pin(spawn_sse_stream(
        response,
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
