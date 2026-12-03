//! Anthropic Messages (`/v1/messages`) 流式协议适配器。

mod encode;
mod sse;

use std::collections::{HashSet, VecDeque};
use std::fmt;
use std::future::poll_fn;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use agent_core::{
    BoxFuture, CancelToken, CoreError, CredentialStore, ModelProvider, ModelRequest, ModelStream,
    ModelStreamEvent, ProtocolKind, ReasoningEffort, SecretString,
};
use bytes::Bytes;
use futures_core::Stream;
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue, RETRY_AFTER};
use serde::Deserialize;
use tokio::sync::mpsc;
use tokio::task::AbortHandle;

use crate::encode::encode_request;
use crate::sse::SseDecoder;

/// Anthropic 官方 API 默认根地址。
pub const DEFAULT_BASE_URL: &str = "https://api.anthropic.com";

/// Anthropic Messages 协议默认版本头。
pub const ANTHROPIC_VERSION: &str = "2023-06-01";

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

/// 模型标识统一最大字符数（与宿主 `validate_model` 口径对齐，ADR-0013 第 1 节）。
pub const MAX_MODEL_ID_CHARS: usize = 128;

const MAX_RETRY_AFTER_SECS: u64 = 300;
const MAX_ERROR_BODY_BYTES: usize = 4096;
const MAX_MODELS_BODY_BYTES: usize = 2 * 1024 * 1024;
const MAX_MODELS_PAGES: usize = 20;
const LIST_MODELS_PAGE_TIMEOUT: Duration = Duration::from_secs(15);
const LIST_MODELS_TOTAL_TIMEOUT: Duration = Duration::from_secs(30);
const STREAM_CHANNEL_CAPACITY: usize = 32;

/// 按 ADR-0013 统一口径归一化模型标识：先 `trim()`，过滤空串、控制字符与超长条目。
#[must_use]
pub fn normalize_model_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(char::is_control)
        || trimmed.chars().count() > MAX_MODEL_ID_CHARS
    {
        return None;
    }
    Some(trimmed.to_owned())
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
        Self {
            provider_id: "anthropic".to_owned(),
            base_url: DEFAULT_BASE_URL.to_owned(),
            credential_key: "anthropic".to_owned(),
            auth_mode: AuthMode::ApiKey,
            extra_headers: Vec::new(),
            max_retries: 2,
            initial_backoff: Duration::from_millis(200),
            max_backoff: Duration::from_secs(5),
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
        let client = reqwest::Client::builder()
            .build()
            .map_err(|err| CoreError::Internal {
                message: format!("构造 HTTP 客户端失败: {err}"),
            })?;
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
        self.list_models_with_timeouts(cancel, LIST_MODELS_PAGE_TIMEOUT, LIST_MODELS_TOTAL_TIMEOUT)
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
        if self.config.base_url.trim().is_empty() {
            return Err(CoreError::InvalidInput {
                message: "Anthropic base_url 不能为空".into(),
            });
        }

        let secret = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(CoreError::Cancelled),
            res = self.credentials.get_secret(&self.config.credential_key) => res?,
        };
        let Some(secret) = secret else {
            return Err(CoreError::Credential {
                message: format!("未配置 `{}` 的 API 密钥", self.config.credential_key),
            });
        };

        let headers = build_headers(&self.config, &secret, "application/json")?;
        drop(secret);

        let base = self.config.base_url.trim_end_matches('/');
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

            let body = self
                .fetch_models_page(&endpoint, &headers, &cancel, page_timeout, total_deadline)
                .await?;
            let page: AnthropicModelsPage = serde_json::from_slice(&body).map_err(|err| {
                let auth_token = extract_auth_token(&headers);
                CoreError::Provider {
                    code: Some("invalid_response".into()),
                    message: redact_message(
                        &format!("解析模型列表响应 JSON 失败: {err}"),
                        auth_token,
                    ),
                    retryable: false,
                    status_code: None,
                }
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

    async fn fetch_models_page(
        &self,
        endpoint: &str,
        headers: &HeaderMap,
        cancel: &CancelToken,
        page_timeout: Duration,
        total_deadline: tokio::time::Instant,
    ) -> Result<Vec<u8>, CoreError> {
        let auth_token = extract_auth_token(headers);
        for attempt in 0..=self.config.max_retries {
            if cancel.is_cancelled() {
                return Err(CoreError::Cancelled);
            }
            let now = tokio::time::Instant::now();
            let Some(remaining_total) = total_deadline.checked_duration_since(now) else {
                return Err(models_timeout_error());
            };
            if remaining_total.is_zero() {
                return Err(models_timeout_error());
            }
            let attempt_timeout = page_timeout.min(remaining_total);
            let attempt_deadline = now + attempt_timeout;

            let req = self
                .client
                .get(endpoint)
                .headers(headers.clone())
                .timeout(attempt_timeout);

            let response_res = tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(CoreError::Cancelled),
                () = tokio::time::sleep_until(attempt_deadline) => {
                    return Err(models_timeout_error());
                }
                res = req.send() => res,
            };

            match response_res {
                Ok(response) if response.status().is_success() => {
                    return read_bounded_body(
                        response,
                        MAX_MODELS_BODY_BYTES,
                        cancel,
                        attempt_deadline,
                        auth_token,
                    )
                    .await;
                }
                Ok(response) => {
                    let status = response.status().as_u16();
                    let retry_after = parse_retry_after(response.headers());
                    let body =
                        read_error_body_with_deadline(response, cancel, Some(attempt_deadline))
                            .await?;
                    let err = map_http_error(status, &body, auth_token);
                    if is_retryable_status(status) && attempt < self.config.max_retries {
                        let delay =
                            retry_after.unwrap_or_else(|| backoff_delay(&self.config, attempt));
                        cancellable_sleep_until(delay, total_deadline, cancel).await?;
                        continue;
                    }
                    return Err(err);
                }
                Err(err) => {
                    if cancel.is_cancelled() {
                        return Err(CoreError::Cancelled);
                    }
                    let retryable = err.is_connect() || err.is_timeout() || err.is_request();
                    if retryable && attempt < self.config.max_retries {
                        let delay = backoff_delay(&self.config, attempt);
                        cancellable_sleep_until(delay, total_deadline, cancel).await?;
                        continue;
                    }
                    return Err(map_transport_error(&err, retryable, auth_token));
                }
            }
        }

        Err(CoreError::Internal {
            message: "重试循环异常结束".into(),
        })
    }

    async fn open_stream(
        &self,
        request: ModelRequest,
        cancel: CancelToken,
    ) -> Result<ModelStream, CoreError> {
        // 建连前已取消时直接返回，确保零凭据访问与零网络请求。
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }

        let encoded = encode_request(&request)?;
        let body_bytes =
            Bytes::from(
                serde_json::to_vec(&encoded).map_err(|err| CoreError::Internal {
                    message: format!("编码请求 JSON 字节失败: {err}"),
                })?,
            );

        let secret = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(CoreError::Cancelled),
            res = self.credentials.get_secret(&self.config.credential_key) => res?,
        };
        let Some(secret) = secret else {
            return Err(CoreError::Credential {
                message: format!("未配置 `{}` 的 API 密钥", self.config.credential_key),
            });
        };

        let headers = build_headers(&self.config, &secret, "text/event-stream")?;
        // 构造完请求头后立即释放 SecretString，缩短明文在内存中的驻留窗口。
        drop(secret);

        let endpoint = format!("{}/v1/messages", self.config.base_url.trim_end_matches('/'));

        for attempt in 0..=self.config.max_retries {
            if cancel.is_cancelled() {
                return Err(CoreError::Cancelled);
            }

            let req = self
                .client
                .post(&endpoint)
                .headers(headers.clone())
                .body(body_bytes.clone());

            let response_res = tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(CoreError::Cancelled),
                res = req.send() => res,
            };

            match response_res {
                Ok(response) if response.status().is_success() => {
                    return Ok(Box::pin(spawn_sse_stream(response, cancel)));
                }
                Ok(response) => {
                    let status = response.status().as_u16();
                    let retry_after = parse_retry_after(response.headers());
                    let body = read_error_body(response, &cancel).await?;
                    let auth_token = extract_auth_token(&headers);
                    let err = map_http_error(status, &body, auth_token);
                    if is_retryable_status(status) && attempt < self.config.max_retries {
                        let delay =
                            retry_after.unwrap_or_else(|| backoff_delay(&self.config, attempt));
                        cancellable_sleep(delay, &cancel).await?;
                        continue;
                    }
                    return Err(err);
                }
                Err(err) => {
                    if cancel.is_cancelled() {
                        return Err(CoreError::Cancelled);
                    }
                    let retryable = err.is_connect() || err.is_timeout() || err.is_request();
                    if retryable && attempt < self.config.max_retries {
                        let delay = backoff_delay(&self.config, attempt);
                        cancellable_sleep(delay, &cancel).await?;
                        continue;
                    }
                    let auth_token = extract_auth_token(&headers);
                    return Err(map_transport_error(&err, retryable, auth_token));
                }
            }
        }

        Err(CoreError::Internal {
            message: "重试循环异常结束".into(),
        })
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

    for (raw_name, raw_value) in &config.extra_headers {
        let name =
            HeaderName::from_bytes(raw_name.as_bytes()).map_err(|_| CoreError::InvalidInput {
                message: format!("扩展请求头名称 `{raw_name}` 非法"),
            })?;
        let value = HeaderValue::from_str(raw_value).map_err(|_| CoreError::InvalidInput {
            message: format!("扩展请求头 `{raw_name}` 的值包含非法字符"),
        })?;
        headers.insert(name, value);
    }

    // 全 crate 仅在组装认证头的这一瞬间调用 `SecretString::expose()`。
    let raw_secret = secret.expose();
    if raw_secret.trim().is_empty() {
        return Err(CoreError::Credential {
            message: format!("凭据 `{}` 的 API 密钥为空", config.credential_key),
        });
    }
    let (auth_name, mut auth_val) = match config.auth_mode {
        AuthMode::ApiKey => (
            HeaderName::from_static("x-api-key"),
            HeaderValue::from_str(raw_secret).map_err(|_| CoreError::InvalidInput {
                message: "API 密钥包含非法 HTTP 头字符".into(),
            })?,
        ),
        AuthMode::Bearer => {
            let mut bearer = String::with_capacity(7 + raw_secret.len());
            bearer.push_str("Bearer ");
            bearer.push_str(raw_secret);
            let value = HeaderValue::from_str(&bearer).map_err(|_| CoreError::InvalidInput {
                message: "Bearer 凭据包含非法 HTTP 头字符".into(),
            })?;
            let mut wiped = bearer.into_bytes();
            wiped.fill(0);
            std::hint::black_box(wiped.as_mut_slice());
            (HeaderName::from_static("authorization"), value)
        }
    };
    auth_val.set_sensitive(true);
    headers.insert(auth_name, auth_val);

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

fn models_timeout_error() -> CoreError {
    CoreError::Provider {
        code: Some("timeout".into()),
        message: "拉取模型列表超时".into(),
        retryable: true,
        status_code: None,
    }
}

async fn read_bounded_body(
    response: reqwest::Response,
    max_bytes: usize,
    cancel: &CancelToken,
    deadline: tokio::time::Instant,
    active_secret: Option<&str>,
) -> Result<Vec<u8>, CoreError> {
    let status = response.status().as_u16();
    if let Some(len) = response.content_length()
        && len > max_bytes as u64
    {
        return Err(CoreError::Provider {
            code: Some("response_too_large".into()),
            message: format!("模型列表响应体超过 {max_bytes} 字节上限"),
            retryable: false,
            status_code: Some(status),
        });
    }

    let mut byte_stream = Box::pin(response.bytes_stream());
    let mut buf = Vec::new();
    loop {
        let next = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(CoreError::Cancelled),
            () = tokio::time::sleep_until(deadline) => return Err(models_timeout_error()),
            chunk = poll_fn(|cx| byte_stream.as_mut().poll_next(cx)) => chunk,
        };
        match next {
            Some(Ok(chunk)) => {
                if buf.len().saturating_add(chunk.len()) > max_bytes {
                    return Err(CoreError::Provider {
                        code: Some("response_too_large".into()),
                        message: format!("模型列表响应体超过 {max_bytes} 字节上限"),
                        retryable: false,
                        status_code: Some(status),
                    });
                }
                buf.extend_from_slice(&chunk);
            }
            Some(Err(err)) => {
                if cancel.is_cancelled() {
                    return Err(CoreError::Cancelled);
                }
                return Err(map_transport_error(&err, true, active_secret));
            }
            None => return Ok(buf),
        }
    }
}

async fn read_error_body(
    response: reqwest::Response,
    cancel: &CancelToken,
) -> Result<Vec<u8>, CoreError> {
    read_error_body_with_deadline(response, cancel, None).await
}

async fn read_error_body_with_deadline(
    response: reqwest::Response,
    cancel: &CancelToken,
    deadline: Option<tokio::time::Instant>,
) -> Result<Vec<u8>, CoreError> {
    // 非 2xx 错误体同样采用 bytes_stream() 有界读取，避免上游返回超大错误体引发 OOM。
    let mut byte_stream = Box::pin(response.bytes_stream());
    let mut buf = Vec::new();
    while buf.len() < MAX_ERROR_BODY_BYTES {
        let next = if let Some(limit) = deadline {
            tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(CoreError::Cancelled),
                () = tokio::time::sleep_until(limit) => break,
                chunk = poll_fn(|cx| byte_stream.as_mut().poll_next(cx)) => chunk,
            }
        } else {
            tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(CoreError::Cancelled),
                chunk = poll_fn(|cx| byte_stream.as_mut().poll_next(cx)) => chunk,
            }
        };
        match next {
            Some(Ok(chunk)) => {
                let remaining = MAX_ERROR_BODY_BYTES - buf.len();
                let take = chunk.len().min(remaining);
                buf.extend_from_slice(&chunk[..take]);
                if buf.len() >= MAX_ERROR_BODY_BYTES {
                    break;
                }
            }
            Some(Err(_)) | None => break,
        }
    }
    Ok(buf)
}

async fn cancellable_sleep_until(
    delay: Duration,
    total_deadline: tokio::time::Instant,
    cancel: &CancelToken,
) -> Result<(), CoreError> {
    if cancel.is_cancelled() {
        return Err(CoreError::Cancelled);
    }
    let now = tokio::time::Instant::now();
    let Some(remaining) = total_deadline.checked_duration_since(now) else {
        return Err(models_timeout_error());
    };
    if delay >= remaining {
        return Err(models_timeout_error());
    }
    cancellable_sleep(delay, cancel).await
}

#[derive(Debug, Deserialize)]
struct HttpErrorEnvelope {
    error: HttpErrorDetail,
}

#[derive(Debug, Deserialize)]
struct HttpErrorDetail {
    #[serde(rename = "type")]
    kind: Option<String>,
    message: Option<String>,
}

fn extract_auth_token(headers: &HeaderMap) -> Option<&str> {
    let raw = if let Some(v) = headers.get("x-api-key").and_then(|v| v.to_str().ok()) {
        v
    } else {
        let v = headers.get("authorization").and_then(|v| v.to_str().ok())?;
        v.strip_prefix("Bearer ").unwrap_or(v)
    };
    let trimmed = raw.trim();
    (trimmed.len() >= 4).then_some(trimmed)
}

fn map_http_error(status: u16, body: &[u8], active_secret: Option<&str>) -> CoreError {
    let retryable = is_retryable_status(status);
    if let Ok(parsed) = serde_json::from_slice::<HttpErrorEnvelope>(body) {
        let raw_msg = parsed
            .error
            .message
            .unwrap_or_else(|| format!("HTTP {status}"));
        return CoreError::Provider {
            code: parsed.error.kind,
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

fn map_transport_error(
    err: &reqwest::Error,
    retryable: bool,
    active_secret: Option<&str>,
) -> CoreError {
    CoreError::Provider {
        code: Some("transport_error".into()),
        message: redact_message(&err.to_string(), active_secret),
        retryable,
        status_code: err.status().map(|s| s.as_u16()),
    }
}

fn is_retryable_status(status: u16) -> bool {
    matches!(status, 429 | 500 | 502 | 503 | 504 | 529)
}

fn parse_retry_after(headers: &HeaderMap) -> Option<Duration> {
    let raw = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    if let Ok(secs) = raw.parse::<u64>() {
        return Some(Duration::from_secs(secs.min(MAX_RETRY_AFTER_SECS)));
    }
    if let Ok(secs_f) = raw.parse::<f64>()
        && secs_f.is_finite()
        && secs_f >= 0.0
    {
        return Some(Duration::from_secs_f64(
            secs_f.min(MAX_RETRY_AFTER_SECS as f64),
        ));
    }
    None
}

fn backoff_delay(config: &AnthropicConfig, attempt: u32) -> Duration {
    let factor = 1u32.checked_shl(attempt.min(10)).unwrap_or(u32::MAX);
    config
        .initial_backoff
        .saturating_mul(factor)
        .min(config.max_backoff)
}

async fn cancellable_sleep(delay: Duration, cancel: &CancelToken) -> Result<(), CoreError> {
    if cancel.is_cancelled() {
        return Err(CoreError::Cancelled);
    }
    if delay.is_zero() {
        return Ok(());
    }
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(CoreError::Cancelled),
        () = tokio::time::sleep(delay) => Ok(()),
    }
}

fn redact_message(input: &str, active_secret: Option<&str>) -> String {
    let exact_scrubbed = match active_secret {
        Some(secret) if secret.len() >= 4 && input.contains(secret) => {
            input.replace(secret, "[REDACTED]")
        }
        _ => input.to_owned(),
    };
    redact_tokens(&exact_scrubbed)
}

/// 擦除错误消息中可能被上游回显的密钥片段（如 `sk-...`、`Bearer <token>`、`x-api-key`、`authorization`）。
pub(crate) fn redact_tokens(input: &str) -> String {
    let mut result = redact_sk_tokens(input);
    for prefix in [
        "bearer ",
        "x-api-key:",
        "x-api-key=",
        "\"x-api-key\":",
        "\"authorization\":",
    ] {
        result = redact_prefixed_secret(&result, prefix);
    }
    result
}

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')
}

fn redact_sk_tokens(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"sk-") {
            let mut end = i + 3;
            while end < bytes.len() && is_token_char(bytes[end]) {
                end += 1;
            }
            if end - (i + 3) >= 6 {
                out.push_str("[REDACTED]");
                i = end;
                continue;
            }
        }
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn redact_prefixed_secret(input: &str, prefix_lower: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let bytes = input.as_bytes();
    let prefix_len = prefix_lower.len();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if lower.as_bytes()[i..].starts_with(prefix_lower.as_bytes()) {
            out.push_str(&input[i..i + prefix_len]);
            i += prefix_len;
            while i < bytes.len() && bytes[i] == b' ' {
                out.push(' ');
                i += 1;
            }
            // 允许值前带有可选引号（如 `Bearer "gw-token"` 或 JSON `"x-api-key": "gw-token"`）。
            if i < bytes.len() && matches!(bytes[i], b'"' | b'\'') {
                out.push(bytes[i] as char);
                i += 1;
            }
            let start = i;
            while i < bytes.len()
                && !bytes[i].is_ascii_whitespace()
                && !matches!(bytes[i], b'"' | b'\'' | b',' | b'}' | b')' | b']')
            {
                i += 1;
            }
            if i > start {
                out.push_str("[REDACTED]");
            }
            continue;
        }
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn spawn_sse_stream(response: reqwest::Response, cancel: CancelToken) -> AnthropicEventStream {
    let (tx, rx) = mpsc::channel(STREAM_CHANNEL_CAPACITY);
    let cancel_task = cancel.clone();

    let handle = tokio::spawn(async move {
        let mut byte_stream = Box::pin(response.bytes_stream());
        let mut decoder = SseDecoder::new();
        let mut queue = VecDeque::new();

        loop {
            let next_chunk = tokio::select! {
                biased;
                () = cancel_task.cancelled() => {
                    drop(byte_stream);
                    let _ = tx.try_send(Err(CoreError::Cancelled));
                    return;
                }
                () = tx.closed() => {
                    drop(byte_stream);
                    return;
                }
                chunk = poll_fn(|cx| byte_stream.as_mut().poll_next(cx)) => chunk,
            };

            match next_chunk {
                Some(Ok(chunk)) => {
                    decoder.push_bytes(&chunk, &mut queue);
                    while let Some(item) = queue.pop_front() {
                        let stop_after =
                            item.is_err() || matches!(item, Ok(ModelStreamEvent::MessageStop));
                        if !send_event(&tx, &cancel_task, item).await {
                            drop(byte_stream);
                            return;
                        }
                        if stop_after {
                            drop(byte_stream);
                            return;
                        }
                    }
                }
                Some(Err(err)) => {
                    drop(byte_stream);
                    let mapped = if cancel_task.is_cancelled() {
                        CoreError::Cancelled
                    } else {
                        map_transport_error(&err, true, None)
                    };
                    let _ = send_event(&tx, &cancel_task, Err(mapped)).await;
                    return;
                }
                None => {
                    drop(byte_stream);
                    decoder.finish_eof(&mut queue);
                    while let Some(item) = queue.pop_front() {
                        if !send_event(&tx, &cancel_task, item).await {
                            return;
                        }
                    }
                    return;
                }
            }
        }
    });

    AnthropicEventStream {
        rx,
        cancel,
        abort_handle: handle.abort_handle(),
        terminated: false,
    }
}

async fn send_event(
    tx: &mpsc::Sender<Result<ModelStreamEvent, CoreError>>,
    cancel: &CancelToken,
    item: Result<ModelStreamEvent, CoreError>,
) -> bool {
    tokio::select! {
        biased;
        () = cancel.cancelled() => {
            let _ = tx.try_send(Err(CoreError::Cancelled));
            false
        }
        res = tx.send(item) => res.is_ok(),
    }
}

struct AnthropicEventStream {
    rx: mpsc::Receiver<Result<ModelStreamEvent, CoreError>>,
    cancel: CancelToken,
    abort_handle: AbortHandle,
    terminated: bool,
}

impl Stream for AnthropicEventStream {
    type Item = Result<ModelStreamEvent, CoreError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.terminated {
            return Poll::Ready(None);
        }
        if self.cancel.is_cancelled() {
            self.terminated = true;
            self.rx.close();
            self.abort_handle.abort();
            return Poll::Ready(Some(Err(CoreError::Cancelled)));
        }

        match self.rx.poll_recv(cx) {
            Poll::Ready(Some(item)) => {
                if item.is_err() || matches!(item, Ok(ModelStreamEvent::MessageStop)) {
                    self.terminated = true;
                }
                Poll::Ready(Some(item))
            }
            Poll::Ready(None) => {
                self.terminated = true;
                if self.cancel.is_cancelled() {
                    Poll::Ready(Some(Err(CoreError::Cancelled)))
                } else {
                    Poll::Ready(None)
                }
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

impl Drop for AnthropicEventStream {
    fn drop(&mut self) {
        self.abort_handle.abort();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use agent_core::{CoreError, SecretString};
    use reqwest::header::{HeaderMap, HeaderValue, RETRY_AFTER};

    use super::{
        AnthropicConfig, AuthMode, build_headers, is_retryable_status, map_http_error,
        parse_retry_after, redact_tokens,
    };

    #[test]
    fn redacts_api_keys_and_bearer_tokens_in_error_messages() {
        let msg = concat!(
            "invalid x-api-key: sk-ant-api03-secret-99999 ",
            "Bearer tok_abc123 ",
            "Bearer \"quoted_gw_tok\" ",
            "x-api-key=raw_key_42 ",
            "{\"detail\":\"bad auth\",\"x-api-key\":\"json_gw_tok_77\"}"
        );
        let redacted = redact_tokens(msg);
        for leak in [
            "sk-ant-api03-secret-99999",
            "tok_abc123",
            "quoted_gw_tok",
            "raw_key_42",
            "json_gw_tok_77",
        ] {
            assert!(!redacted.contains(leak), "残留密钥 {leak}: {redacted}");
        }
        assert!(redacted.contains("[REDACTED]"));

        // 无固定前缀的非 sk- 网关令牌，借助活动认证头精确脱敏。
        let custom_err = map_http_error(
            401,
            br#"{"type":"error","error":{"type":"authentication_error","message":"invalid token: gw-plain-999"}}"#,
            Some("gw-plain-999"),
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
        for fatal in [400, 401, 403, 404, 422] {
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
