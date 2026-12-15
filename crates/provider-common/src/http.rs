//! 统一 HTTP 客户端构造、认证头组装、退避重试与有界响应体读取。

use std::future::poll_fn;
use std::time::Duration;

use agent_core::{CancelToken, CoreError, CredentialStore, ProviderRecoveryAction, SecretString};
use bytes::Bytes;
use futures_core::Stream;
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderName, HeaderValue};

use crate::error::{
    connect_timeout_error, map_http_error_with_retry_after, map_transport_error,
    models_timeout_error,
};
pub use crate::retry_after::{
    MAX_PARSED_RETRY_AFTER_MS, MAX_RETRY_AFTER_SECS, parse_retry_after, parse_retry_after_ms,
};

/// 非 2xx HTTP 错误响应体读取上限（4 KiB，防上游超大错误体引发 OOM）。
pub const MAX_ERROR_BODY_BYTES: usize = 4096;

/// 默认流式 POST 建连 + 响应头超时（30 秒）。
pub const DEFAULT_STREAM_CONNECT_HEADERS_TIMEOUT_MS: u64 = 30_000;

/// 默认流式首事件（TTFB）超时（120 秒）。
pub const DEFAULT_STREAM_FIRST_EVENT_TIMEOUT_MS: u64 = 120_000;

/// 默认流式 SSE 帧间空闲超时（180 秒）。
pub const DEFAULT_STREAM_IDLE_TIMEOUT_MS: u64 = 180_000;

/// 流式模型请求三阶段超时配置（ADR-0034 第 2 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamTimeoutConfig {
    /// TCP/TLS 建连与等待 HTTP 响应头超时（默认 `30_000 ms`）。
    pub connect_and_headers: Duration,
    /// HTTP 200 后等待首个 SSE 事件（TTFB）超时（默认 `120_000 ms`）。
    pub first_event: Duration,
    /// 收到首个事件后任意两帧 SSE 之间的空闲超时（默认 `180_000 ms`）。
    pub idle: Duration,
}

impl Default for StreamTimeoutConfig {
    fn default() -> Self {
        Self {
            connect_and_headers: Duration::from_millis(DEFAULT_STREAM_CONNECT_HEADERS_TIMEOUT_MS),
            first_event: Duration::from_millis(DEFAULT_STREAM_FIRST_EVENT_TIMEOUT_MS),
            idle: Duration::from_millis(DEFAULT_STREAM_IDLE_TIMEOUT_MS),
        }
    }
}

/// 非流式 GET（`list_models`）重试与指数退避参数配置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryConfig {
    pub max_retries: u32,
    pub initial_backoff: Duration,
    pub max_backoff: Duration,
}

impl Default for RetryConfig {
    fn default() -> Self {
        Self {
            max_retries: 2,
            initial_backoff: Duration::from_millis(200),
            max_backoff: Duration::from_secs(5),
        }
    }
}

/// 构造默认 `reqwest::Client`。
pub fn build_default_client() -> Result<reqwest::Client, CoreError> {
    reqwest::Client::builder()
        .build()
        .map_err(|err| CoreError::Internal {
            message: format!("构造 HTTP 客户端失败: {err}"),
        })
}

/// 校验 `base_url` 非空白并返回去除末尾 `/` 的规范根地址。
pub fn validate_base_url_non_empty<'a>(
    base_url: &'a str,
    provider_label: &str,
) -> Result<&'a str, CoreError> {
    let trimmed = base_url.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidInput {
            message: format!("{provider_label} base_url 不能为空"),
        });
    }
    Ok(trimmed.trim_end_matches('/'))
}

/// 在支持取消监听的前提下按 `credential_key` 读取必填 API 密钥。
pub async fn load_required_secret(
    credentials: &dyn CredentialStore,
    credential_key: &str,
    cancel: &CancelToken,
) -> Result<SecretString, CoreError> {
    let secret = tokio::select! {
        biased;
        () = cancel.cancelled() => return Err(CoreError::Cancelled),
        res = credentials.get_secret(credential_key) => res?,
    };
    secret.ok_or_else(|| CoreError::Credential {
        message: format!("未配置 `{credential_key}` 的 API 密钥"),
    })
}

/// 从已读取的凭据提取归一化活跃密钥供全链路错误精确脱敏（长度 `< 4` 跳过以免误伤短词）。
#[must_use]
pub fn active_secret_from_credential(secret: &SecretString) -> Option<SecretString> {
    let trimmed = secret.expose().trim();
    (trimmed.len() >= 4).then(|| SecretString::new(trimmed))
}

/// 解析并应用扩展请求头列表。
pub fn apply_extra_headers(
    headers: &mut HeaderMap,
    extra_headers: &[(String, String)],
) -> Result<(), CoreError> {
    for (raw_name, raw_value) in extra_headers {
        let name =
            HeaderName::from_bytes(raw_name.as_bytes()).map_err(|_| CoreError::InvalidInput {
                message: format!("扩展请求头名称 `{raw_name}` 非法"),
            })?;
        let value = HeaderValue::from_str(raw_value).map_err(|_| CoreError::InvalidInput {
            message: format!("扩展请求头 `{raw_name}` 的值包含非法字符"),
        })?;
        headers.insert(name, value);
    }
    Ok(())
}

/// 插入标记为 sensitive 的 `x-api-key` 认证头（供 Anthropic `AuthMode::ApiKey` 使用）。
pub fn insert_x_api_key_auth_header(
    headers: &mut HeaderMap,
    credential_key: &str,
    secret: &SecretString,
) -> Result<(), CoreError> {
    let raw_secret = secret.expose();
    if raw_secret.trim().is_empty() {
        return Err(CoreError::Credential {
            message: format!("凭据 `{credential_key}` 的 API 密钥为空"),
        });
    }
    let mut auth_val = HeaderValue::from_str(raw_secret).map_err(|_| CoreError::InvalidInput {
        message: "API 密钥包含非法 HTTP 头字符".into(),
    })?;
    auth_val.set_sensitive(true);
    headers.insert(HeaderName::from_static("x-api-key"), auth_val);
    Ok(())
}

/// 插入标记为 sensitive 的 `Authorization: Bearer <secret>` 认证头，并立即清零临时拼接缓冲。
pub fn insert_bearer_auth_header(
    headers: &mut HeaderMap,
    credential_key: &str,
    secret: &SecretString,
) -> Result<(), CoreError> {
    let raw_secret = secret.expose();
    if raw_secret.trim().is_empty() {
        return Err(CoreError::Credential {
            message: format!("凭据 `{credential_key}` 的 API 密钥为空"),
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
    Ok(())
}

/// 计算第 `attempt` 次（0-based）重试的指数退避时长，封顶 `max_backoff`。
#[must_use]
pub fn backoff_delay(config: &RetryConfig, attempt: u32) -> Duration {
    let factor = 1u32.checked_shl(attempt.min(10)).unwrap_or(u32::MAX);
    config
        .initial_backoff
        .saturating_mul(factor)
        .min(config.max_backoff)
}

/// 可即时取消的等待。
pub async fn cancellable_sleep(delay: Duration, cancel: &CancelToken) -> Result<(), CoreError> {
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

/// 在总截止时间约束下的可取消等待；若等待时长已达到或超过剩余预算，立即返回模型列表超时错误。
pub async fn cancellable_sleep_until(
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

/// 有界流式读取 2xx 响应体（同时校验 `Content-Length`、流累计字节数、取消与截止时间）。
pub async fn read_bounded_body(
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
            recovery: ProviderRecoveryAction::Fatal,
            retry_after_ms: None,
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
                        recovery: ProviderRecoveryAction::Fatal,
                        retry_after_ms: None,
                        status_code: Some(status),
                    });
                }
                buf.extend_from_slice(&chunk);
            }
            Some(Err(err)) => {
                if cancel.is_cancelled() {
                    return Err(CoreError::Cancelled);
                }
                return Err(map_transport_error(
                    &err,
                    ProviderRecoveryAction::TransientTransport,
                    active_secret,
                ));
            }
            None => return Ok(buf),
        }
    }
}

/// 有界读取非 2xx HTTP 错误响应体（上限 [`MAX_ERROR_BODY_BYTES`]）。
pub async fn read_error_body(
    response: reqwest::Response,
    cancel: &CancelToken,
) -> Result<Vec<u8>, CoreError> {
    read_error_body_with_deadline(response, cancel, None).await
}

/// 带可选截止时间的有界错误响应体读取（上限 [`MAX_ERROR_BODY_BYTES`]）。
pub async fn read_error_body_with_deadline(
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

/// 发起单次直出的流式 POST 建连请求（关闭传输层静默重试，`max_retries = 0`；受建连+响应头超时约束）。
pub async fn send_post_stream(
    client: &reqwest::Client,
    endpoint: &str,
    headers: &HeaderMap,
    body: Bytes,
    timeouts: StreamTimeoutConfig,
    cancel: &CancelToken,
    active_secret: Option<&SecretString>,
) -> Result<reqwest::Response, CoreError> {
    if cancel.is_cancelled() {
        return Err(CoreError::Cancelled);
    }

    let req = client.post(endpoint).headers(headers.clone()).body(body);
    let response_res = tokio::select! {
        biased;
        () = cancel.cancelled() => return Err(CoreError::Cancelled),
        () = tokio::time::sleep(timeouts.connect_and_headers) => {
            return Err(connect_timeout_error(timeouts.connect_and_headers));
        }
        res = req.send() => res,
    };

    match response_res {
        Ok(response) if response.status().is_success() => Ok(response),
        Ok(response) => {
            let status = response.status().as_u16();
            let retry_after_ms = parse_retry_after_ms(response.headers());
            let err_deadline = tokio::time::Instant::now() + timeouts.connect_and_headers;
            let err_body =
                read_error_body_with_deadline(response, cancel, Some(err_deadline)).await?;
            Err(map_http_error_with_retry_after(
                status,
                &err_body,
                retry_after_ms,
                active_secret,
            ))
        }
        Err(err) => {
            if cancel.is_cancelled() {
                return Err(CoreError::Cancelled);
            }
            let recovery = if err.is_builder() {
                ProviderRecoveryAction::Fatal
            } else {
                ProviderRecoveryAction::TransientTransport
            };
            Err(map_transport_error(&err, recovery, active_secret))
        }
    }
}

/// 有界 GET 重试请求选项（用于模型列表拉取，收束参数表）。
#[derive(Debug, Clone, Copy)]
pub struct BoundedGetOptions {
    pub max_bytes: usize,
    pub retry: RetryConfig,
    pub page_timeout: Duration,
    pub total_deadline: tokio::time::Instant,
}

/// 发起带单页超时、总截止时间、退避重试与字节上限的 GET 请求（用于各协议 `list_models`）。
pub async fn fetch_get_bounded_with_retry(
    client: &reqwest::Client,
    endpoint: &str,
    headers: &HeaderMap,
    options: BoundedGetOptions,
    cancel: &CancelToken,
    active_secret: Option<&SecretString>,
) -> Result<Vec<u8>, CoreError> {
    let BoundedGetOptions {
        max_bytes,
        retry,
        page_timeout,
        total_deadline,
    } = options;
    for attempt in 0..=retry.max_retries {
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

        let req = client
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
                    max_bytes,
                    cancel,
                    attempt_deadline,
                    active_secret,
                )
                .await;
            }
            Ok(response) => {
                let status = response.status().as_u16();
                let retry_after = parse_retry_after(response.headers());
                let retry_after_ms = parse_retry_after_ms(response.headers());
                let err_body =
                    read_error_body_with_deadline(response, cancel, Some(attempt_deadline)).await?;
                let err = map_http_error_with_retry_after(
                    status,
                    &err_body,
                    retry_after_ms,
                    active_secret,
                );
                let err_retryable = matches!(
                    err,
                    CoreError::Provider { recovery, .. } if recovery.is_retryable()
                );
                if err_retryable && attempt < retry.max_retries {
                    let delay = retry_after.unwrap_or_else(|| backoff_delay(&retry, attempt));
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
                if retryable && attempt < retry.max_retries {
                    let delay = backoff_delay(&retry, attempt);
                    cancellable_sleep_until(delay, total_deadline, cancel).await?;
                    continue;
                }
                let recovery = if retryable {
                    ProviderRecoveryAction::TransientTransport
                } else {
                    ProviderRecoveryAction::Fatal
                };
                return Err(map_transport_error(&err, recovery, active_secret));
            }
        }
    }

    Err(CoreError::Internal {
        message: "重试循环异常结束".into(),
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use agent_core::{CoreError, SecretString};
    use reqwest::header::{HeaderMap, HeaderValue, RETRY_AFTER};

    use super::{
        RetryConfig, active_secret_from_credential, backoff_delay, insert_bearer_auth_header,
        insert_x_api_key_auth_header, parse_retry_after, validate_base_url_non_empty,
    };

    #[test]
    fn parses_retry_after_and_computes_capped_backoff() {
        let mut h = HeaderMap::new();
        h.insert(RETRY_AFTER, HeaderValue::from_static("0"));
        assert_eq!(parse_retry_after(&h), Some(Duration::ZERO));

        h.insert(RETRY_AFTER, HeaderValue::from_static("30"));
        assert_eq!(parse_retry_after(&h), Some(Duration::from_secs(30)));

        h.insert(RETRY_AFTER, HeaderValue::from_static("1.5"));
        assert_eq!(parse_retry_after(&h), Some(Duration::from_millis(1500)));

        h.insert(RETRY_AFTER, HeaderValue::from_static("999999"));
        assert_eq!(parse_retry_after(&h), Some(Duration::from_secs(300)));

        h.insert(RETRY_AFTER, HeaderValue::from_static("-3"));
        assert_eq!(parse_retry_after(&h), None);

        h.insert(RETRY_AFTER, HeaderValue::from_static("NaN"));
        assert_eq!(parse_retry_after(&h), None);

        let cfg = RetryConfig {
            max_retries: 3,
            initial_backoff: Duration::from_millis(50),
            max_backoff: Duration::from_millis(300),
        };
        assert_eq!(backoff_delay(&cfg, 0), Duration::from_millis(50));
        assert_eq!(backoff_delay(&cfg, 1), Duration::from_millis(100));
        assert_eq!(backoff_delay(&cfg, 2), Duration::from_millis(200));
        assert_eq!(backoff_delay(&cfg, 3), Duration::from_millis(300));
        assert_eq!(backoff_delay(&cfg, 25), Duration::from_millis(300));
    }

    #[test]
    fn validates_base_url_and_builds_sensitive_auth_headers() {
        assert_eq!(
            validate_base_url_non_empty("  https://api.example.com/  ", "Test").unwrap(),
            "https://api.example.com"
        );
        assert!(matches!(
            validate_base_url_non_empty("   ", "Test"),
            Err(CoreError::InvalidInput { .. })
        ));

        let mut headers = HeaderMap::new();
        let secret = SecretString::new("gw-plain-secret-01");
        insert_x_api_key_auth_header(&mut headers, "k", &secret).unwrap();
        assert!(headers.get("x-api-key").unwrap().is_sensitive());

        let mut bearer_headers = HeaderMap::new();
        insert_bearer_auth_header(&mut bearer_headers, "k", &secret).unwrap();
        let auth = bearer_headers.get("authorization").unwrap();
        assert!(auth.is_sensitive());
        assert_eq!(auth.to_str().unwrap(), "Bearer gw-plain-secret-01");

        let invalid = SecretString::new("bad\r\nsecret");
        let err = insert_bearer_auth_header(&mut bearer_headers, "k", &invalid).unwrap_err();
        assert!(matches!(err, CoreError::InvalidInput { .. }));
        assert!(!format!("{err}").contains("bad"));

        assert!(active_secret_from_credential(&SecretString::new("abc")).is_none());
        assert_eq!(
            active_secret_from_credential(&SecretString::new("  abcd  "))
                .map(|s| s.expose().to_owned())
                .as_deref(),
            Some("abcd")
        );
    }
}
