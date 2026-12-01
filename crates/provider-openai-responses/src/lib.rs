//! OpenAI Responses (`/v1/responses`) 流式协议适配器。
//!
//! 默认走无状态模式（`store: false` + 完整 `input`），推理链依靠 `encrypted_content`
//! 在下一轮原样回传，以兼容 `AgentRuntime` 的跨会话与跨模型切换。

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
use tokio::sync::mpsc;
use tokio::task::AbortHandle;

use crate::encode::{EncodeOptions, encode_request};
use crate::sse::SseDecoder;

/// OpenAI 官方 API 默认根地址（端点为 `{base_url}/v1/responses`）。
pub const DEFAULT_BASE_URL: &str = "https://api.openai.com";

const MAX_RETRY_AFTER_SECS: u64 = 300;
const MAX_ERROR_BODY_BYTES: usize = 4096;
const STREAM_CHANNEL_CAPACITY: usize = 32;

/// OpenAI Responses 适配器配置（不持有明文密钥，密钥统一从 `CredentialStore` 按需读取）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenAiResponsesConfig {
    pub provider_id: String,
    pub base_url: String,
    pub credential_key: String,
    pub extra_headers: Vec<(String, String)>,
    /// 显式有状态调用方设为 `Some(true)`；默认 `None` 按 `store: false` 发送。
    pub store: Option<bool>,
    /// 显式有状态续接时携带；默认 `None` 不发送，适配器仍发送完整 `input`。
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

    async fn open_stream(
        &self,
        request: ModelRequest,
        cancel: CancelToken,
    ) -> Result<ModelStream, CoreError> {
        // 建连前已取消时直接返回，确保零凭据访问与零网络请求。
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }

        let options = EncodeOptions {
            store: self.config.store,
            previous_response_id: self.config.previous_response_id.as_deref(),
        };
        let encoded = encode_request(&request, &options)?;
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
        // 构造完请求头后立即释放 SecretString，缩短明文在内存中的驻留窗口。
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
                    let auth = headers.get(AUTHORIZATION).cloned();
                    return Ok(Box::pin(spawn_sse_stream(response, cancel, auth)));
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
                    // 只有建连失败时请求必定未送达；请求体发出后断连可能已在上游计费或落库，不重发 POST。
                    if err.is_connect() && attempt < self.config.max_retries {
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
) -> Result<HeaderMap, CoreError> {
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));

    for (raw_name, raw_value) in &config.extra_headers {
        let name =
            HeaderName::from_bytes(raw_name.as_bytes()).map_err(|_| CoreError::InvalidInput {
                message: format!("扩展请求头名称 `{raw_name}` 非法"),
            })?;
        if name == AUTHORIZATION {
            return Err(CoreError::InvalidInput {
                message: "扩展请求头不得覆盖 Authorization，密钥只能来自 CredentialStore".into(),
            });
        }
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
    let mut bearer = String::with_capacity(7 + raw_secret.len());
    bearer.push_str("Bearer ");
    bearer.push_str(raw_secret);
    let value = HeaderValue::from_str(&bearer);
    let mut wiped = bearer.into_bytes();
    wiped.fill(0);
    std::hint::black_box(wiped.as_mut_slice());
    let mut auth_val = value.map_err(|_| CoreError::InvalidInput {
        message: "API 密钥包含非法 HTTP 头字符".into(),
    })?;
    auth_val.set_sensitive(true);
    headers.insert(AUTHORIZATION, auth_val);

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
    // 不在此截断：先在完整错误体上做密钥精确脱敏，再由 `map_http_error` 截断，避免密钥跨截断边界残留前缀。
    Ok(bytes_res.map(|bytes| bytes.to_vec()).unwrap_or_default())
}

#[derive(Debug, Deserialize)]
struct HttpErrorEnvelope {
    error: HttpErrorDetail,
}

#[derive(Debug, Deserialize)]
struct HttpErrorDetail {
    #[serde(rename = "type")]
    kind: Option<String>,
    code: Option<String>,
    message: Option<String>,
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
            // OpenAI 的 `code` 更具体（如 `invalid_api_key`），缺失时退回 `type`。
            code: parsed.error.code.or(parsed.error.kind),
            message: truncate_message(redact_message(&raw_msg, active_secret)),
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
        message: truncate_message(redact_message(&raw_msg, active_secret)),
        retryable,
        status_code: Some(status),
    }
}

/// 按字节上限截断已脱敏的错误消息，退到 UTF-8 字符边界。
fn truncate_message(mut message: String) -> String {
    if message.len() > MAX_ERROR_BODY_BYTES {
        let mut cut = MAX_ERROR_BODY_BYTES;
        while !message.is_char_boundary(cut) {
            cut -= 1;
        }
        message.truncate(cut);
    }
    message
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

fn redact_message(input: &str, active_secret: Option<&str>) -> String {
    let exact_scrubbed = match active_secret {
        Some(secret) if secret.len() >= 4 && input.contains(secret) => {
            input.replace(secret, "[REDACTED]")
        }
        _ => input.to_owned(),
    };
    redact_tokens(&exact_scrubbed)
}

/// 擦除错误消息中可能被上游回显的密钥片段（如 `sk-...`、`Bearer <token>`、`authorization`）。
pub(crate) fn redact_tokens(input: &str) -> String {
    let mut result = redact_sk_tokens(input);
    for prefix in ["bearer ", "\"authorization\":", "authorization:"] {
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
            // 允许值前带有可选引号（如 `Bearer "gw-token"` 或 JSON `"authorization": "..."`）。
            if i < bytes.len() && matches!(bytes[i], b'"' | b'\'') {
                out.push(bytes[i] as char);
                i += 1;
            }
            // JSON 形式 `"authorization": "Bearer xxx"` 中的 Bearer 前缀交给下一轮 `bearer ` 规则处理。
            if lower.as_bytes()[i..].starts_with(b"bearer ") {
                continue;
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

/// 用活动认证头精确擦除流内错误消息（`response.failed`/`error` 可能回显无固定前缀的网关令牌）。
fn scrub_stream_error(
    item: Result<ModelStreamEvent, CoreError>,
    auth: Option<&HeaderValue>,
) -> Result<ModelStreamEvent, CoreError> {
    match item {
        Err(CoreError::Provider {
            code,
            message,
            retryable,
            status_code,
        }) => {
            let secret = auth
                .and_then(|v| v.to_str().ok())
                .map(|raw| raw.strip_prefix("Bearer ").unwrap_or(raw).trim());
            Err(CoreError::Provider {
                code,
                message: redact_message(&message, secret),
                retryable,
                status_code,
            })
        }
        other => other,
    }
}

fn spawn_sse_stream(
    response: reqwest::Response,
    cancel: CancelToken,
    auth: Option<HeaderValue>,
) -> ResponsesEventStream {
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
                        let item = scrub_stream_error(item, auth.as_ref());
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
                        map_transport_error(&err, true, None)
                    };
                    let mapped = scrub_stream_error(Err(mapped), auth.as_ref());
                    let _ = send_event(&tx, &cancel_task, mapped).await;
                    return;
                }
                None => {
                    drop(byte_stream);
                    decoder.finish_eof(&mut queue);
                    while let Some(item) = queue.pop_front() {
                        let item = scrub_stream_error(item, auth.as_ref());
                        if !send_event(&tx, &cancel_task, item).await {
                            return;
                        }
                    }
                    return;
                }
            }
        }
    });

    ResponsesEventStream {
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

struct ResponsesEventStream {
    rx: mpsc::Receiver<Result<ModelStreamEvent, CoreError>>,
    cancel: CancelToken,
    abort_handle: AbortHandle,
    terminated: bool,
}

impl Stream for ResponsesEventStream {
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

impl Drop for ResponsesEventStream {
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
        MAX_ERROR_BODY_BYTES, OpenAiResponsesConfig, backoff_delay, build_headers,
        is_retryable_status, map_http_error, parse_retry_after, redact_tokens,
    };

    #[test]
    fn redacts_sk_and_bearer_tokens_in_error_messages() {
        let msg = concat!(
            "Incorrect API key provided: sk-proj-secret-99999. ",
            "Bearer tok_abc123 ",
            "Bearer \"quoted_gw_tok\" ",
            "authorization: raw_auth_42 ",
            "{\"detail\":\"bad auth\",\"authorization\":\"Bearer json_gw_tok_77\"}"
        );
        let redacted = redact_tokens(msg);
        for leak in [
            "sk-proj-secret-99999",
            "tok_abc123",
            "quoted_gw_tok",
            "raw_auth_42",
            "json_gw_tok_77",
        ] {
            assert!(!redacted.contains(leak), "残留密钥 {leak}: {redacted}");
        }
        assert!(redacted.contains("[REDACTED]"));

        // 无固定前缀的网关令牌借助活动认证头精确脱敏，code 优先取 OpenAI `code` 字段。
        let err = map_http_error(
            401,
            br#"{"error":{"message":"invalid token: gw-plain-999","type":"invalid_request_error","param":null,"code":"invalid_api_key"}}"#,
            Some("gw-plain-999"),
        );
        let text = format!("{err}");
        assert!(!text.contains("gw-plain-999"), "未脱敏：{text}");
        assert!(matches!(
            err,
            CoreError::Provider { code: Some(ref c), retryable: false, status_code: Some(401), .. }
                if c == "invalid_api_key"
        ));
    }

    #[test]
    fn classifies_statuses_parses_retry_after_and_caps_backoff() {
        let mut h_secs = HeaderMap::new();
        h_secs.insert(RETRY_AFTER, HeaderValue::from_static("1.5"));
        assert_eq!(
            parse_retry_after(&h_secs),
            Some(Duration::from_millis(1500))
        );
        let mut h_huge = HeaderMap::new();
        h_huge.insert(RETRY_AFTER, HeaderValue::from_static("999999"));
        assert_eq!(parse_retry_after(&h_huge), Some(Duration::from_secs(300)));
        let mut h_date = HeaderMap::new();
        h_date.insert(
            RETRY_AFTER,
            HeaderValue::from_static("Wed, 21 Oct 2026 07:28:00 GMT"),
        );
        assert_eq!(parse_retry_after(&h_date), None);

        for retryable in [429, 500, 502, 503, 504] {
            assert!(is_retryable_status(retryable), "{retryable} 应重试");
        }
        for fatal in [400, 401, 403, 404, 422] {
            assert!(!is_retryable_status(fatal), "{fatal} 不应重试");
            assert!(matches!(
                map_http_error(fatal, b"rejected", None),
                CoreError::Provider { retryable: false, status_code: Some(s), .. } if s == fatal
            ));
        }

        let config = OpenAiResponsesConfig {
            initial_backoff: Duration::from_millis(100),
            max_backoff: Duration::from_millis(350),
            ..OpenAiResponsesConfig::default()
        };
        assert_eq!(backoff_delay(&config, 0), Duration::from_millis(100));
        assert_eq!(backoff_delay(&config, 1), Duration::from_millis(200));
        assert_eq!(backoff_delay(&config, 5), Duration::from_millis(350));
    }

    #[test]
    fn builds_sensitive_bearer_header_and_rejects_auth_override_or_empty_secret() {
        let config = OpenAiResponsesConfig {
            extra_headers: vec![("OpenAI-Project".into(), "proj_123".into())],
            ..OpenAiResponsesConfig::default()
        };
        let headers =
            build_headers(&config, &SecretString::new("sk-proj-header-999")).expect("应成功");
        let auth = headers
            .get("authorization")
            .expect("必须包含 Authorization");
        assert!(auth.is_sensitive(), "认证头必须标记为 sensitive");
        assert_eq!(auth.to_str().ok(), Some("Bearer sk-proj-header-999"));
        assert_eq!(
            headers.get("openai-project").and_then(|v| v.to_str().ok()),
            Some("proj_123")
        );

        assert!(matches!(
            build_headers(&config, &SecretString::new("   ")),
            Err(CoreError::Credential { .. })
        ));

        let override_auth = OpenAiResponsesConfig {
            extra_headers: vec![("Authorization".into(), "Bearer other".into())],
            ..OpenAiResponsesConfig::default()
        };
        assert!(matches!(
            build_headers(&override_auth, &SecretString::new("sk-proj-header-999")),
            Err(CoreError::InvalidInput { .. })
        ));
    }

    #[test]
    fn redacts_secret_straddling_error_body_truncation_boundary() {
        // 非 JSON 错误体超过上限，且无前缀网关令牌恰好跨在截断边界上。
        let secret = "gwtok-0123456789abcdef";
        let mut body = "x".repeat(MAX_ERROR_BODY_BYTES - 11);
        body.push(' ');
        body.push_str(secret);
        body.push(' ');
        body.push_str(&"y".repeat(512));
        let err = map_http_error(401, body.as_bytes(), Some(secret));
        let CoreError::Provider { message, .. } = &err else {
            panic!("预期 CoreError::Provider，实际：{err:?}");
        };
        assert!(!message.contains("gwtok-0123"), "截断边界残留密钥前缀");
        assert!(
            message.len() <= MAX_ERROR_BODY_BYTES,
            "错误消息未按上限截断：{} 字节",
            message.len()
        );
    }
}
