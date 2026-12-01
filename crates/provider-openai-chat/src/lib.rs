//! OpenAI Chat Completions (`/v1/chat/completions`) 流式协议适配器。
//!
//! 同时服务 OpenAI 官方与兼容网关：系统角色、`max_tokens` 字段名与 `stream_options`
//! 均可配置；网关的 `delta.reasoning_content` 解码为 IR `Thinking` 块，但出站永不回传。

mod encode;
mod sse;

use std::collections::VecDeque;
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

use crate::encode::{EncodeOptions, encode_request};
use crate::sse::SseDecoder;

/// OpenAI 官方 API 默认根地址（端点为 `{base_url}/v1/chat/completions`）。
pub const DEFAULT_BASE_URL: &str = "https://api.openai.com";

const MAX_RETRY_AFTER_SECS: u64 = 300;
const MAX_ERROR_BODY_BYTES: usize = 4096;
const STREAM_CHANNEL_CAPACITY: usize = 32;

/// `system` 提示编码到 `messages[0]` 时使用的角色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SystemRole {
    /// OpenAI 当前推荐的 `"developer"`。
    #[default]
    Developer,
    /// 旧网关兼容的 `"system"`。
    System,
}

/// `ModelRequest::max_tokens` 映射到的请求字段名。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MaxTokensField {
    /// OpenAI 当前字段 `max_completion_tokens`。
    #[default]
    MaxCompletionTokens,
    /// 旧网关兼容字段 `max_tokens`。
    MaxTokens,
}

/// Chat Completions 适配器配置（不持有明文密钥，密钥统一从 `CredentialStore` 按需读取）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenAiChatConfig {
    pub provider_id: String,
    pub base_url: String,
    pub credential_key: String,
    pub extra_headers: Vec<(String, String)>,
    pub system_role: SystemRole,
    pub max_tokens_field: MaxTokensField,
    /// 是否附带 `stream_options: { "include_usage": true }`；旧网关不识别该字段时关闭。
    pub include_usage: bool,
    pub max_retries: u32,
    pub initial_backoff: Duration,
    pub max_backoff: Duration,
}

impl Default for OpenAiChatConfig {
    fn default() -> Self {
        Self {
            provider_id: "openai-chat".to_owned(),
            base_url: DEFAULT_BASE_URL.to_owned(),
            credential_key: "openai".to_owned(),
            extra_headers: Vec::new(),
            system_role: SystemRole::Developer,
            max_tokens_field: MaxTokensField::MaxCompletionTokens,
            include_usage: true,
            max_retries: 2,
            initial_backoff: Duration::from_millis(200),
            max_backoff: Duration::from_secs(5),
        }
    }
}

impl OpenAiChatConfig {
    fn encode_options(&self) -> EncodeOptions {
        EncodeOptions {
            system_role: self.system_role,
            max_tokens_field: self.max_tokens_field,
            include_usage: self.include_usage,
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
            .field("credential_key", &self.config.credential_key)
            .finish_non_exhaustive()
    }
}

impl OpenAiChatProvider {
    /// 使用默认 `reqwest::Client` 创建适配器。
    pub fn new(
        config: OpenAiChatConfig,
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

    async fn open_stream(
        &self,
        request: ModelRequest,
        cancel: CancelToken,
    ) -> Result<ModelStream, CoreError> {
        // 建连前已取消时直接返回，确保零凭据访问与零网络请求。
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }

        let encoded = encode_request(&request, &self.config.encode_options())?;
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

        let headers = build_headers(&self.config, &secret)?;
        // `secret` 不再用于认证，只移交给流任务，用来从首包后的 SSE 错误与传输错误里按原文擦除回显的密钥；
        // 它始终包在 `SecretString` 中（Debug 脱敏、Drop 清零），随流结束释放。
        let redaction_secret = secret;

        let endpoint = format!(
            "{}/v1/chat/completions",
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
                    return open_success_stream(
                        response,
                        cancel,
                        extract_auth_token(&headers),
                        redaction_secret,
                    )
                    .await;
                }
                Ok(response) => {
                    let status = response.status().as_u16();
                    let retry_after = parse_retry_after(response.headers());
                    let body = read_error_body(response, &cancel).await?;
                    let err = map_http_error(status, &body, extract_auth_token(&headers));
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
                    return Err(map_transport_error(
                        &err,
                        retryable,
                        extract_auth_token(&headers),
                    ));
                }
            }
        }

        Err(CoreError::Internal {
            message: "重试循环异常结束".into(),
        })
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

fn build_headers(config: &OpenAiChatConfig, secret: &SecretString) -> Result<HeaderMap, CoreError> {
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));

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

    // 本 crate 只有两处暴露密钥明文（`SecretString` 的 `expose` 方法）：这里组装认证头，以及 `SseDecoder::redaction_secret`
    // 供流内错误按原文擦除（由 `secret_expose_call_sites_match_whitelist` 测试锁定）。认证头最后写入，扩展头无法覆盖。
    let raw_secret = secret.expose();
    if raw_secret.trim().is_empty() {
        return Err(CoreError::Credential {
            message: format!("凭据 `{}` 的 API 密钥为空", config.credential_key),
        });
    }
    let mut bearer = String::with_capacity(7 + raw_secret.len());
    bearer.push_str("Bearer ");
    bearer.push_str(raw_secret);
    let value = HeaderValue::from_str(&bearer);
    let mut wiped = bearer.into_bytes();
    wiped.fill(0);
    std::hint::black_box(wiped.as_mut_slice());
    let mut value = value.map_err(|_| CoreError::InvalidInput {
        message: "Bearer 凭据包含非法 HTTP 头字符".into(),
    })?;
    value.set_sensitive(true);
    headers.insert(AUTHORIZATION, value);

    Ok(headers)
}

async fn read_error_body(
    response: reqwest::Response,
    cancel: &CancelToken,
) -> Result<Vec<u8>, CoreError> {
    let bytes_res = tokio::select! {
        biased;
        () = cancel.cancelled() => return Err(CoreError::Cancelled),
        res = response.bytes() => res,
    };
    match bytes_res {
        Ok(bytes) => {
            let take = bytes.len().min(MAX_ERROR_BODY_BYTES);
            Ok(bytes[..take].to_vec())
        }
        Err(_) => Ok(Vec::new()),
    }
}

#[derive(Debug, Deserialize)]
struct HttpErrorEnvelope {
    error: HttpErrorDetail,
}

#[derive(Debug, Deserialize)]
struct HttpErrorDetail {
    #[serde(default)]
    message: Option<String>,
    #[serde(default, rename = "type")]
    kind: Option<Value>,
    #[serde(default)]
    code: Option<Value>,
}

fn json_code(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn extract_auth_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(AUTHORIZATION).and_then(|v| v.to_str().ok())?;
    let trimmed = raw.strip_prefix("Bearer ").unwrap_or(raw).trim();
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
            code: json_code(parsed.error.code.as_ref()).or(json_code(parsed.error.kind.as_ref())),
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

fn is_json_content_type(headers: &HeaderMap) -> bool {
    headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"))
}

/// 2xx 响应进入流式解码前的内容嗅探。
///
/// 兼容网关可能以 200 返回 JSON 错误体，或忽略 `stream: true` 返回整段响应；交给 SSE 解码器只会得到
/// “缺失 [DONE]”的可重试错误，真实原因丢失。但也有网关把 SSE 错标成 `application/json`，所以只在
/// Content-Type 声明 JSON 时读取首个非空白字节：`{`/`[` 按 JSON 错误处理，否则连同已读字节交给 SSE 解码器。
async fn open_success_stream(
    mut response: reqwest::Response,
    cancel: CancelToken,
    auth_token: Option<&str>,
    redaction_secret: SecretString,
) -> Result<ModelStream, CoreError> {
    if !is_json_content_type(response.headers()) {
        return Ok(Box::pin(spawn_sse_stream(
            response,
            cancel,
            redaction_secret,
            Bytes::new(),
        )));
    }

    let status = response.status().as_u16();
    let mut prefix = Vec::new();
    let looks_like_json = loop {
        let next = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(CoreError::Cancelled),
            res = response.chunk() => res,
        };
        match next {
            Ok(Some(bytes)) => {
                prefix.extend_from_slice(&bytes);
                if let Some(&first) = prefix.iter().find(|b| !b.is_ascii_whitespace()) {
                    break matches!(first, b'{' | b'[');
                }
                if prefix.len() >= MAX_ERROR_BODY_BYTES {
                    break true;
                }
            }
            Ok(None) => break true,
            Err(err) => return Err(map_transport_error(&err, true, auth_token)),
        }
    };

    if !looks_like_json {
        return Ok(Box::pin(spawn_sse_stream(
            response,
            cancel,
            redaction_secret,
            Bytes::from(prefix),
        )));
    }
    if prefix.len() < MAX_ERROR_BODY_BYTES {
        prefix.extend(read_error_body(response, &cancel).await?);
    }
    prefix.truncate(MAX_ERROR_BODY_BYTES);
    Err(map_non_stream_success(status, &prefix, auth_token))
}

/// 2xx 但响应体是 JSON 而非 SSE：解析 `{"error": ...}` 包络，否则保留脱敏后的原文；均不可重试。
fn map_non_stream_success(status: u16, body: &[u8], active_secret: Option<&str>) -> CoreError {
    if let Ok(parsed) = serde_json::from_slice::<HttpErrorEnvelope>(body) {
        let raw_msg = parsed
            .error
            .message
            .unwrap_or_else(|| format!("HTTP {status} 返回 JSON 错误体"));
        return CoreError::Provider {
            code: json_code(parsed.error.code.as_ref()).or(json_code(parsed.error.kind.as_ref())),
            message: redact_message(&raw_msg, active_secret),
            retryable: false,
            status_code: Some(status),
        };
    }
    let raw_body = String::from_utf8_lossy(body);
    let raw_body = raw_body.trim();
    let message = if raw_body.is_empty() {
        format!("HTTP {status} 返回空的 application/json 响应体，上游可能不支持 stream: true")
    } else {
        format!(
            "HTTP {status} 返回 application/json 而非 text/event-stream: {}",
            redact_message(raw_body, active_secret)
        )
    };
    CoreError::Provider {
        code: Some("unexpected_content_type".into()),
        message,
        retryable: false,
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

/// 首包前可重试：`429` 与全部 `5xx`；其余（含 `400/401/403/404`）单次即败。
fn is_retryable_status(status: u16) -> bool {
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

fn backoff_delay(config: &OpenAiChatConfig, attempt: u32) -> Duration {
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

pub(crate) fn redact_message(input: &str, active_secret: Option<&str>) -> String {
    let exact_scrubbed = match active_secret {
        Some(secret) if secret.len() >= 4 && input.contains(secret) => {
            input.replace(secret, "[REDACTED]")
        }
        _ => input.to_owned(),
    };
    redact_tokens(&exact_scrubbed)
}

/// 擦除错误消息中可能被上游回显的密钥片段（`sk-...`、`Bearer <token>`、`authorization` 字段值）。
pub(crate) fn redact_tokens(input: &str) -> String {
    let mut result = redact_sk_tokens(input);
    for prefix in ["bearer ", "\"authorization\":"] {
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
            // 允许值前带可选引号（如 `Bearer "gw-token"` 或 JSON `"authorization": "gw-token"`）。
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

fn spawn_sse_stream(
    response: reqwest::Response,
    cancel: CancelToken,
    redaction_secret: SecretString,
    prefix: Bytes,
) -> ChatEventStream {
    let (tx, rx) = mpsc::channel(STREAM_CHANNEL_CAPACITY);
    let cancel_task = cancel.clone();

    let handle = tokio::spawn(async move {
        let mut byte_stream = Box::pin(response.bytes_stream());
        let mut decoder = SseDecoder::with_redaction(Some(redaction_secret));
        let mut queue = VecDeque::new();
        // 内容嗅探阶段已读出的字节，先于网络字节送入解码器。
        let mut pending_prefix = (!prefix.is_empty()).then_some(prefix);

        loop {
            let next_chunk = if let Some(bytes) = pending_prefix.take() {
                Some(Ok(bytes))
            } else {
                tokio::select! {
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
                }
            };

            match next_chunk {
                Some(Ok(chunk)) => {
                    decoder.push_bytes(&chunk, &mut queue);
                    while let Some(item) = queue.pop_front() {
                        let stop_after =
                            item.is_err() || matches!(item, Ok(ModelStreamEvent::MessageStop));
                        if !send_event(&tx, &cancel_task, item).await || stop_after {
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
                        map_transport_error(&err, true, decoder.redaction_secret())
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

    ChatEventStream {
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

struct ChatEventStream {
    rx: mpsc::Receiver<Result<ModelStreamEvent, CoreError>>,
    cancel: CancelToken,
    abort_handle: AbortHandle,
    terminated: bool,
}

impl Stream for ChatEventStream {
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

impl Drop for ChatEventStream {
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
        OpenAiChatConfig, build_headers, is_retryable_status, map_http_error, parse_retry_after,
        redact_tokens,
    };

    #[test]
    fn redacts_openai_keys_bearer_tokens_and_active_secret() {
        let msg = concat!(
            "Incorrect API key provided: sk-proj-AbCdEf0123456789xyz. ",
            "Authorization: Bearer tok_abc123 ",
            "Bearer \"quoted_gw_tok\" ",
            "{\"authorization\":\"json_gw_tok_77\"}"
        );
        let redacted = redact_tokens(msg);
        for leak in [
            "sk-proj-AbCdEf0123456789xyz",
            "tok_abc123",
            "quoted_gw_tok",
            "json_gw_tok_77",
        ] {
            assert!(!redacted.contains(leak), "残留密钥 {leak}: {redacted}");
        }
        assert!(redacted.contains("[REDACTED]"));
        assert!(redacted.contains("Incorrect API key provided"));

        let err = map_http_error(
            401,
            br#"{"error":{"message":"invalid token: gw-plain-999","type":"invalid_request_error","param":null,"code":"invalid_api_key"}}"#,
            Some("gw-plain-999"),
        );
        let text = format!("{err} {err:?}");
        assert!(!text.contains("gw-plain-999"), "未脱敏网关令牌：{text}");
        assert!(matches!(
            err,
            CoreError::Provider {
                code: Some(ref c),
                retryable: false,
                status_code: Some(401),
                ..
            } if c == "invalid_api_key"
        ));
    }

    #[test]
    fn parses_retry_after_and_classifies_http_statuses() {
        let mut h_zero = HeaderMap::new();
        h_zero.insert(RETRY_AFTER, HeaderValue::from_static("0"));
        assert_eq!(parse_retry_after(&h_zero), Some(Duration::ZERO));

        let mut h_frac = HeaderMap::new();
        h_frac.insert(RETRY_AFTER, HeaderValue::from_static("1.5"));
        assert_eq!(
            parse_retry_after(&h_frac),
            Some(Duration::from_millis(1500))
        );

        let mut h_huge = HeaderMap::new();
        h_huge.insert(RETRY_AFTER, HeaderValue::from_static("999999"));
        assert_eq!(parse_retry_after(&h_huge), Some(Duration::from_secs(300)));

        let mut h_bad = HeaderMap::new();
        h_bad.insert(RETRY_AFTER, HeaderValue::from_static("soon"));
        assert_eq!(parse_retry_after(&h_bad), None);

        for retryable in [429, 500, 502, 503, 504, 520, 599] {
            assert!(is_retryable_status(retryable), "{retryable}");
            assert!(matches!(
                map_http_error(retryable, b"upstream busy", None),
                CoreError::Provider {
                    retryable: true,
                    status_code: Some(s),
                    ..
                } if s == retryable
            ));
        }
        for fatal in [400, 401, 403, 404, 422] {
            assert!(!is_retryable_status(fatal), "{fatal}");
            assert!(matches!(
                map_http_error(fatal, b"", None),
                CoreError::Provider {
                    retryable: false,
                    status_code: Some(s),
                    ..
                } if s == fatal
            ));
        }

        // code 缺失时回退 type 作为错误码。
        let typed = map_http_error(
            429,
            br#"{"error":{"message":"quota","type":"insufficient_quota","code":null}}"#,
            None,
        );
        assert!(matches!(
            typed,
            CoreError::Provider { code: Some(ref c), .. } if c == "insufficient_quota"
        ));
    }

    #[test]
    fn builds_sensitive_bearer_header_and_rejects_empty_secret() {
        let config = OpenAiChatConfig {
            extra_headers: vec![("OpenAI-Organization".into(), "org-123".into())],
            ..OpenAiChatConfig::default()
        };
        let headers =
            build_headers(&config, &SecretString::new("sk-header-test-999")).expect("应成功");
        let auth = headers
            .get("authorization")
            .expect("必须包含 authorization");
        assert!(auth.is_sensitive(), "认证头必须标记为 sensitive");
        assert_eq!(auth.to_str().ok(), Some("Bearer sk-header-test-999"));
        assert_eq!(
            headers
                .get("openai-organization")
                .and_then(|v| v.to_str().ok()),
            Some("org-123")
        );
        assert_eq!(
            headers.get("accept").and_then(|v| v.to_str().ok()),
            Some("text/event-stream")
        );

        assert!(matches!(
            build_headers(&config, &SecretString::new("  ")),
            Err(CoreError::Credential { .. })
        ));

        let bad_header = OpenAiChatConfig {
            extra_headers: vec![("bad header".into(), "v".into())],
            ..OpenAiChatConfig::default()
        };
        assert!(matches!(
            build_headers(&bad_header, &SecretString::new("sk-valid-123456")),
            Err(CoreError::InvalidInput { .. })
        ));
    }

    #[test]
    fn non_envelope_json_on_success_status_keeps_redacted_body() {
        let err = super::map_non_stream_success(
            200,
            br#"{"error":"quota exhausted for key gw-plain-777"}"#,
            Some("gw-plain-777"),
        );
        match err {
            CoreError::Provider {
                code,
                message,
                retryable,
                status_code,
            } => {
                assert_eq!(code.as_deref(), Some("unexpected_content_type"));
                assert!(message.contains("quota exhausted"), "{message}");
                assert!(!message.contains("gw-plain-777"), "未脱敏：{message}");
                assert!(!retryable);
                assert_eq!(status_code, Some(200));
            }
            other => panic!("预期 CoreError::Provider，实际：{other:?}"),
        }
    }

    /// 密钥明文暴露点白名单：新增 `expose` 调用必须同步更新这里与 `build_headers` 处的说明注释。
    #[test]
    fn secret_expose_call_sites_match_whitelist() {
        let needles = [
            concat!(".", "expose()"),
            concat!("SecretString::", "expose"),
        ];
        let count = |src: &str| -> usize {
            // 只统计产品代码，测试模块之后的内容不计。
            let product = src.split("#[cfg(test)]\nmod tests").next().unwrap_or(src);
            needles.iter().map(|n| product.matches(n).count()).sum()
        };
        assert_eq!(
            count(include_str!("lib.rs")),
            1,
            "lib.rs 仅 build_headers 可暴露密钥"
        );
        assert_eq!(
            count(include_str!("sse.rs")),
            1,
            "sse.rs 仅 SseDecoder::redaction_secret 可暴露密钥"
        );
        assert_eq!(
            count(include_str!("encode.rs")),
            0,
            "encode.rs 不得接触密钥"
        );
    }
}
