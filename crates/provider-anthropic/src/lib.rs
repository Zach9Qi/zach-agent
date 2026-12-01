//! Anthropic Messages (`/v1/messages`) 流式协议适配器。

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

/// 当请求未指定 `max_tokens` 时的默认回退值。
pub const DEFAULT_MAX_TOKENS: u32 = 4096;

const MAX_RETRY_AFTER_SECS: u64 = 300;
const MAX_ERROR_BODY_BYTES: usize = 4096;
const STREAM_CHANNEL_CAPACITY: usize = 32;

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
    pub default_max_tokens: u32,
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
            default_max_tokens: DEFAULT_MAX_TOKENS,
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

    async fn open_stream(
        &self,
        request: ModelRequest,
        cancel: CancelToken,
    ) -> Result<ModelStream, CoreError> {
        // 建连前已取消时直接返回，确保零凭据访问与零网络请求。
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }

        let encoded = encode_request(&request, self.config.default_max_tokens)?;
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

fn build_headers(config: &AnthropicConfig, secret: &SecretString) -> Result<HeaderMap, CoreError> {
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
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
        let headers = build_headers(&config, &secret).expect("构建请求头应成功");
        let auth = headers.get("x-api-key").expect("必须包含 x-api-key");
        assert!(auth.is_sensitive(), "认证头必须标记为 sensitive");
        assert_eq!(
            headers.get("x-custom-trace").and_then(|v| v.to_str().ok()),
            Some("trace-123")
        );

        let empty_secret = SecretString::new("   ");
        assert!(matches!(
            build_headers(&config, &empty_secret),
            Err(CoreError::Credential { .. })
        ));
    }
}
