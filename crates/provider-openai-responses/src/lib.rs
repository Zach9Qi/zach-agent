//! OpenAI Responses (`/v1/responses`) 流式协议适配器。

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
    ModelStreamEvent, ProtocolKind, SecretString,
};
use bytes::Bytes;
use futures_core::Stream;
use reqwest::header::{
    ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue, RETRY_AFTER,
};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio::task::AbortHandle;

use crate::encode::encode_request;
use crate::sse::SseDecoder;

/// OpenAI 官方 API 默认根地址。
pub const DEFAULT_BASE_URL: &str = "https://api.openai.com";

/// 模型标识统一最大字符数（与宿主 `validate_model` 口径对齐，ADR-0013 第 1 节）。
pub const MAX_MODEL_ID_CHARS: usize = 128;

const MAX_RETRY_AFTER_SECS: u64 = 300;
const MAX_ERROR_BODY_BYTES: usize = 4096;
const MAX_MODELS_BODY_BYTES: usize = 2 * 1024 * 1024;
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
    pub max_retries: u32,
    pub initial_backoff: Duration,
    pub max_backoff: Duration,
}

impl Default for OpenAiResponsesConfig {
    fn default() -> Self {
        Self {
            provider_id: "openai-responses".to_owned(),
            base_url: DEFAULT_BASE_URL.to_owned(),
            credential_key: "openai".to_owned(),
            extra_headers: Vec::new(),
            store: None,
            previous_response_id: None,
            max_retries: 2,
            initial_backoff: Duration::from_millis(200),
            max_backoff: Duration::from_secs(5),
        }
    }
}

/// 实现 `agent_core::ModelProvider` 的 OpenAI Responses 流式适配器。
pub struct OpenAiResponsesProvider {
    config: OpenAiResponsesConfig,
    credentials: Arc<dyn CredentialStore>,
    client: reqwest::Client,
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
    /// 使用默认 `reqwest::Client` 创建适配器。
    pub fn new(
        config: OpenAiResponsesConfig,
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
        config: OpenAiResponsesConfig,
        credentials: Arc<dyn CredentialStore>,
        client: reqwest::Client,
    ) -> Self {
        Self {
            config,
            credentials,
            client,
        }
    }

    /// 拉取当前配置网关的可用模型列表（`GET {base_url}/v1/models`，含有界流读取、超时与脱敏）。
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
                message: "OpenAI Responses base_url 不能为空".into(),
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
        let active_secret = extract_auth_token(&headers).map(SecretString::new);
        drop(secret);

        let endpoint = format!("{}/v1/models", self.config.base_url.trim_end_matches('/'));
        let total_deadline = tokio::time::Instant::now() + total_timeout;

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
                .get(&endpoint)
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
                    let body = read_bounded_body(
                        response,
                        MAX_MODELS_BODY_BYTES,
                        &cancel,
                        attempt_deadline,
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
                    return Ok(models);
                }
                Ok(response) => {
                    let status = response.status().as_u16();
                    let retry_after = parse_retry_after(response.headers());
                    let body =
                        read_error_body_with_deadline(response, &cancel, Some(attempt_deadline))
                            .await?;
                    let err = map_http_error(status, &body, active_secret.as_ref());
                    if is_retryable_status(status) && attempt < self.config.max_retries {
                        let delay =
                            retry_after.unwrap_or_else(|| backoff_delay(&self.config, attempt));
                        cancellable_sleep_until(delay, total_deadline, &cancel).await?;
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
                        cancellable_sleep_until(delay, total_deadline, &cancel).await?;
                        continue;
                    }
                    return Err(map_transport_error(&err, retryable, active_secret.as_ref()));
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
        if self.config.base_url.trim().is_empty() {
            return Err(CoreError::InvalidInput {
                message: "OpenAI Responses base_url 不能为空".into(),
            });
        }

        let encoded = encode_request(&request, &self.config)?;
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
        // 提取标准化后的活跃密钥供全链路（含建连后 SSE 流）精确擦除，并立即释放原 SecretString；
        // SecretString 在流结束或取消 Drop 时自动清零内存。
        let active_secret = extract_auth_token(&headers).map(SecretString::new);
        drop(secret);

        let endpoint = format!(
            "{}/v1/responses",
            self.config.base_url.trim_end_matches('/')
        );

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
                    return Ok(Box::pin(spawn_sse_stream(response, cancel, active_secret)));
                }
                Ok(response) => {
                    let status = response.status().as_u16();
                    let retry_after = parse_retry_after(response.headers());
                    let body = read_error_body(response, &cancel).await?;
                    let err = map_http_error(status, &body, active_secret.as_ref());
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
                    return Err(map_transport_error(&err, retryable, active_secret.as_ref()));
                }
            }
        }

        Err(CoreError::Internal {
            message: "重试循环异常结束".into(),
        })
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
}

fn build_headers(
    config: &OpenAiResponsesConfig,
    secret: &SecretString,
    accept_mime: &'static str,
) -> Result<HeaderMap, CoreError> {
    let mut headers = HeaderMap::new();
    if accept_mime == "text/event-stream" {
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    }
    headers.insert(ACCEPT, HeaderValue::from_static(accept_mime));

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

    // 仅在组装认证头与错误消息脱敏的最小作用域内短暂访问 `SecretString::expose()`。
    let raw_secret = secret.expose();
    if raw_secret.trim().is_empty() {
        return Err(CoreError::Credential {
            message: format!("凭据 `{}` 的 API 密钥为空", config.credential_key),
        });
    }

    let mut bearer = String::with_capacity(7 + raw_secret.len());
    bearer.push_str("Bearer ");
    bearer.push_str(raw_secret);
    let parsed_val = HeaderValue::from_str(&bearer);
    let mut wiped = bearer.into_bytes();
    wiped.fill(0);
    std::hint::black_box(wiped.as_mut_slice());

    let mut auth_val = parsed_val.map_err(|_| CoreError::InvalidInput {
        message: "Bearer 凭据包含非法 HTTP 头字符".into(),
    })?;
    auth_val.set_sensitive(true);
    headers.insert(AUTHORIZATION, auth_val);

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
    active_secret: Option<&SecretString>,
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
    #[serde(default)]
    code: Option<Value>,
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    message: Option<String>,
}

fn extract_auth_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(AUTHORIZATION).and_then(|v| v.to_str().ok())?;
    let stripped = raw.strip_prefix("Bearer ").unwrap_or(raw).trim();
    (stripped.len() >= 4).then_some(stripped)
}

fn map_http_error(status: u16, body: &[u8], active_secret: Option<&SecretString>) -> CoreError {
    let retryable = is_retryable_status(status);
    if let Ok(parsed) = serde_json::from_slice::<HttpErrorEnvelope>(body) {
        let code_str = parsed.error.code.and_then(|v| match v {
            Value::String(s) if !s.is_empty() => Some(s),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        });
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

fn map_transport_error(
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

pub(crate) fn is_retryable_status(status: u16) -> bool {
    status == 429 || (500..=599).contains(&status)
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

fn backoff_delay(config: &OpenAiResponsesConfig, attempt: u32) -> Duration {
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

/// 统一错误消息脱敏入口：先按当前活跃密钥精确擦除，再按常见凭据模式脱敏。
///
/// 通过将底层 `redact_tokens` 保持为本模块私有，在编译期约束所有子模块显式传入 `active_secret`。
pub(crate) fn redact_message(input: &str, active_secret: Option<&SecretString>) -> String {
    let exact_scrubbed = match active_secret.map(|s| s.expose().trim()) {
        Some(secret) if secret.len() >= 4 && input.contains(secret) => {
            input.replace(secret, "[REDACTED]")
        }
        _ => input.to_owned(),
    };
    redact_tokens(&exact_scrubbed)
}

/// 擦除错误消息中可能被上游回显的密钥片段（如 `sk-...`、`Bearer <token>`、`api_key`、`authorization`）。
fn redact_tokens(input: &str) -> String {
    let mut result = redact_sk_tokens(input);
    for prefix in [
        "bearer ",
        "authorization:",
        "\"authorization\":",
        "x-api-key:",
        "x-api-key=",
        "\"x-api-key\":",
        "api_key:",
        "api_key=",
        "\"api_key\":",
        "api-key:",
        "api-key=",
        "\"api-key\":",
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
            if i < bytes.len() && matches!(bytes[i], b'"' | b'\'') {
                out.push(bytes[i] as char);
                i += 1;
            }
            let start = i;
            // 仅吞掉 ASCII token 字符，遇到紧邻的非 ASCII 多字节中文字符即停止，保证 UTF-8 边界安全。
            while i < bytes.len()
                && bytes[i].is_ascii()
                && !bytes[i].is_ascii_whitespace()
                && !matches!(
                    bytes[i],
                    b'"' | b'\'' | b',' | b'}' | b')' | b']' | b'&' | b';'
                )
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

fn spawn_sse_stream(
    response: reqwest::Response,
    cancel: CancelToken,
    active_secret: Option<SecretString>,
) -> OpenAiResponsesEventStream {
    let (tx, rx) = mpsc::channel(STREAM_CHANNEL_CAPACITY);
    let cancel_task = cancel.clone();

    let handle = tokio::spawn(async move {
        let mut byte_stream = Box::pin(response.bytes_stream());
        let mut decoder = SseDecoder::new(active_secret);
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
                        map_transport_error(&err, true, decoder.active_secret())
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

    OpenAiResponsesEventStream {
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

struct OpenAiResponsesEventStream {
    rx: mpsc::Receiver<Result<ModelStreamEvent, CoreError>>,
    cancel: CancelToken,
    abort_handle: AbortHandle,
    terminated: bool,
}

impl Stream for OpenAiResponsesEventStream {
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

impl Drop for OpenAiResponsesEventStream {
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
        OpenAiResponsesConfig, backoff_delay, build_headers, is_retryable_status, map_http_error,
        parse_retry_after, redact_tokens,
    };

    #[test]
    fn redacts_api_keys_and_bearer_tokens_in_error_messages() {
        let msg = concat!(
            "Incorrect API key provided: sk-proj-secret-99999 ",
            "Bearer tok_abc123 ",
            "Bearer \"quoted_gw_tok\" ",
            "api_key=raw_key_42 ",
            "{\"detail\":\"bad auth\",\"authorization\":\"Bearer json_gw_tok_77\"} ",
            "Bearer cn_tok_88失败原因"
        );
        let redacted = redact_tokens(msg);
        for leak in [
            "sk-proj-secret-99999",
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

        let custom_secret = SecretString::new("gw-plain-999");
        let custom_err = map_http_error(
            401,
            br#"{"error":{"message":"invalid token: gw-plain-999","type":"invalid_request_error","code":"invalid_api_key"}}"#,
            Some(&custom_secret),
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

        let mut h_float = HeaderMap::new();
        h_float.insert(RETRY_AFTER, HeaderValue::from_static("1.5"));
        assert_eq!(
            parse_retry_after(&h_float),
            Some(Duration::from_millis(1500))
        );

        let mut h_huge = HeaderMap::new();
        h_huge.insert(RETRY_AFTER, HeaderValue::from_static("999999"));
        assert_eq!(parse_retry_after(&h_huge), Some(Duration::from_secs(300)));

        for retryable in [429, 500, 502, 503, 504] {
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
    fn computes_exponential_backoff_with_cap() {
        let cfg = OpenAiResponsesConfig {
            initial_backoff: Duration::from_millis(100),
            max_backoff: Duration::from_millis(350),
            ..OpenAiResponsesConfig::default()
        };
        assert_eq!(backoff_delay(&cfg, 0), Duration::from_millis(100));
        assert_eq!(backoff_delay(&cfg, 1), Duration::from_millis(200));
        assert_eq!(backoff_delay(&cfg, 2), Duration::from_millis(350));
        assert_eq!(backoff_delay(&cfg, 10), Duration::from_millis(350));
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
