//! `provider-common` 公共流式 HTTP POST 单次直出、三阶段超时、伪 429 剔除、可重置客户端、取消与脱敏集成测试。
//!
//! 承载从三协议 `tests/http_stream.rs` 下沉收口的公共传输层行为；各协议仅保留专有端点、请求体、头部与 SSE 事件映射测试。

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use agent_core::{
    CancelSource, CancelToken, CoreError, CredentialStore, ModelStream, ModelStreamEvent,
    ProviderRecoveryAction, SecretString, StopReason, StreamBlockDelta,
};
use provider_common::test_support::{
    MemoryCredentials, MockReply, RecordedHttp, expect_stream_err, next_event, no_proxy_client,
    read_http, spawn_http_server,
};
use provider_common::{
    CONNECT_TIMEOUT_CODE, INSUFFICIENT_QUOTA_CODE, ResettableHttpClient, STREAM_IDLE_TIMEOUT_CODE,
    SseEventDecoder, SseFrame, SseLineFramer, StreamRequestContext, StreamTimeoutConfig,
    build_bearer_headers, invalid_sse_json_error, invalid_utf8_error, open_json_sse_stream,
    stream_disconnected_error,
};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::sync::Notify;

#[derive(Default)]
struct EchoSseDecoder {
    framer: SseLineFramer,
    done: bool,
}

impl EchoSseDecoder {
    fn handle_frame(
        &mut self,
        frame: &SseFrame,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        if frame.data.trim() == "[DONE]" {
            self.done = true;
            out.push_back(Ok(ModelStreamEvent::MessageDelta {
                stop_reason: Some(StopReason::EndTurn),
                usage: None,
            }));
            return;
        }
        match serde_json::from_str::<Value>(&frame.data) {
            Ok(val) => {
                let text = val["text"].as_str().unwrap_or_default().to_owned();
                out.push_back(Ok(ModelStreamEvent::BlockDelta {
                    index: 0,
                    delta: StreamBlockDelta::Text(text),
                }));
            }
            Err(err) => out.push_back(Err(invalid_sse_json_error("Test", &err))),
        }
    }
}

impl SseEventDecoder for EchoSseDecoder {
    fn push_bytes(
        &mut self,
        chunk: &[u8],
        _active_secret: Option<&SecretString>,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        self.framer.push_chunk(chunk);
        loop {
            match self.framer.next_frame() {
                Ok(Some(frame)) => self.handle_frame(&frame, out),
                Ok(None) => break,
                Err(_) => {
                    out.push_back(Err(invalid_utf8_error("Test")));
                    break;
                }
            }
        }
    }

    fn finish_eof(
        &mut self,
        _active_secret: Option<&SecretString>,
        out: &mut VecDeque<Result<ModelStreamEvent, CoreError>>,
    ) {
        if let Some(frame) = self.framer.finish_eof() {
            self.handle_frame(&frame, out);
        }
        if !self.done {
            out.push_back(Err(stream_disconnected_error("测试 SSE 未收到 [DONE]")));
        }
    }
}

fn minimal_sse(text: &str) -> String {
    format!("data: {}\n\ndata: [DONE]\n\n", json!({ "text": text }))
}

async fn open_echo_stream(
    client: &reqwest::Client,
    creds: &dyn CredentialStore,
    key: &str,
    endpoint: &str,
    timeouts: StreamTimeoutConfig,
    cancel: CancelToken,
) -> Result<ModelStream, CoreError> {
    let body = json!({ "stream": true });
    open_json_sse_stream(
        StreamRequestContext {
            client,
            credentials: creds,
            credential_key: key,
            endpoint,
            timeouts,
        },
        &body,
        cancel,
        |secret| build_bearer_headers(&[], key, secret, "text/event-stream"),
        EchoSseDecoder::default(),
    )
    .await
}

async fn collect_stream_text(stream: &mut ModelStream) -> String {
    let mut out = String::new();
    while let Some(item) = next_event(stream).await {
        if let ModelStreamEvent::BlockDelta {
            delta: StreamBlockDelta::Text(t),
            ..
        } = item.expect("合法流事件不应出错")
        {
            out.push_str(&t);
        }
    }
    out
}

async fn collect_first_stream_err(stream: &mut ModelStream) -> CoreError {
    while let Some(item) = next_event(stream).await {
        if let Err(err) = item {
            return err;
        }
    }
    panic!("流结束前必须产出错误");
}

#[tokio::test]
async fn streaming_post_performs_single_attempt_and_preserves_retry_after_above_60s() {
    for (status, expected_recovery, raw_retry_after, expected_ms) in [
        (
            429u16,
            ProviderRecoveryAction::RateLimitedOrOverloaded,
            Some("120"),
            Some(120_000u64),
        ),
        (
            529u16,
            ProviderRecoveryAction::RateLimitedOrOverloaded,
            Some("95"),
            Some(95_000u64),
        ),
        (
            503u16,
            ProviderRecoveryAction::TransientTransport,
            None,
            None,
        ),
    ] {
        let body = r#"{"error":{"type":"overloaded_error","message":"upstream busy"}}"#;
        let retry_hdr = raw_retry_after
            .map(|v| format!("Retry-After: {v}\r\n"))
            .unwrap_or_default();
        let raw = format!(
            "HTTP/1.1 {status} Transient\r\n{retry_hdr}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let (base_url, reqs) = spawn_http_server(vec![
            MockReply::raw(raw),
            MockReply::sse(minimal_sse("不应到达")),
        ])
        .await;
        let client = no_proxy_client();
        let creds = MemoryCredentials::with_key("k", "sk-single-attempt");

        let err = expect_stream_err(
            open_echo_stream(
                &client,
                creds.as_ref(),
                "k",
                &format!("{base_url}/v1/stream"),
                StreamTimeoutConfig::default(),
                CancelSource::new().token(),
            )
            .await,
            "流式 POST 遇瞬态/限流错误应直接上抛",
        );
        assert_eq!(
            reqs.lock().unwrap().len(),
            1,
            "status={status} 流式 POST 必须仅发起 1 次请求（max_retries = 0）"
        );
        assert!(
            matches!(
                err,
                CoreError::Provider {
                    recovery,
                    retry_after_ms,
                    status_code: Some(s),
                    ..
                } if s == status && recovery == expected_recovery && retry_after_ms == expected_ms
            ),
            "status={status} 实际错误：{err:?}"
        );
    }
}

#[tokio::test]
async fn streaming_post_classifies_http_billing_pseudo_429_as_fatal_without_retry() {
    let cases = [
        (
            r#"{"error":{"code":"insufficient_quota","type":"rate_limit_error","message":"You exceeded your current quota"}}"#,
            INSUFFICIENT_QUOTA_CODE,
        ),
        (
            r#"{"error":{"code":5001,"type":"rate_limit_error","message":"quota exceeded"}}"#,
            INSUFFICIENT_QUOTA_CODE,
        ),
        (
            r#"{"error":{"code":"billing_hard_limit_reached","type":"rate_limit_error","message":"Billing hard limit has been reached"}}"#,
            "billing_hard_limit_reached",
        ),
    ];
    for (body, expected_code) in cases {
        let raw = format!(
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 120\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let (base_url, reqs) = spawn_http_server(vec![MockReply::raw(raw)]).await;
        let client = no_proxy_client();
        let creds = MemoryCredentials::with_key("k", "sk-billing");

        let err = expect_stream_err(
            open_echo_stream(
                &client,
                creds.as_ref(),
                "k",
                &format!("{base_url}/v1/stream"),
                StreamTimeoutConfig::default(),
                CancelSource::new().token(),
            )
            .await,
            "伪 429 欠费必须直接报错",
        );
        assert_eq!(reqs.lock().unwrap().len(), 1);
        assert!(
            matches!(
                err,
                CoreError::Provider {
                    code: Some(ref c),
                    recovery: ProviderRecoveryAction::Fatal,
                    retry_after_ms: None,
                    status_code: Some(429),
                    ..
                } if c == expected_code
            ),
            "欠费伪 429 必须判 Fatal 且规范化 code={expected_code}，实际：{err:?}"
        );
    }
}

#[tokio::test]
async fn streaming_post_enforces_connect_headers_ttfb_and_stream_idle_timeouts() {
    let client = no_proxy_client();
    let creds = MemoryCredentials::with_key("k", "sk-timeouts");

    // 1. 阶段 1：建连 + 响应头超时 -> connect_timeout + TransientTransport
    let (base_hdr, reqs_hdr) = spawn_http_server(vec![MockReply::HangUntilDrop {
        arrived: None,
        disconnected: None,
    }])
    .await;
    let err_hdr = expect_stream_err(
        open_echo_stream(
            &client,
            creds.as_ref(),
            "k",
            &format!("{base_hdr}/v1/stream"),
            StreamTimeoutConfig {
                connect_and_headers: Duration::from_millis(80),
                first_event: Duration::from_secs(5),
                idle: Duration::from_secs(5),
            },
            CancelSource::new().token(),
        )
        .await,
        "建连等待响应头超时必须报错",
    );
    assert_eq!(reqs_hdr.lock().unwrap().len(), 1);
    assert!(matches!(
        err_hdr,
        CoreError::Provider {
            code: Some(ref c),
            recovery: ProviderRecoveryAction::TransientTransport,
            ..
        } if c == CONNECT_TIMEOUT_CODE
    ));

    // 2. 阶段 2：200 OK 后未产出首事件（TTFB 超时）-> stream_idle_timeout + TransientTransport
    let listener_ttfb = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr_ttfb = listener_ttfb.local_addr().expect("地址失败");
    let srv_ttfb = tokio::spawn(async move {
        let (mut socket, _) = listener_ttfb.accept().await.expect("accept 失败");
        let _ = read_http(&mut socket).await;
        let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n: keepalive\n\n";
        let _ = socket.write_all(head.as_bytes()).await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    });
    let mut ttfb_stream = open_echo_stream(
        &client,
        creds.as_ref(),
        "k",
        &format!("http://{addr_ttfb}/v1/stream"),
        StreamTimeoutConfig {
            connect_and_headers: Duration::from_secs(5),
            first_event: Duration::from_millis(80),
            idle: Duration::from_secs(5),
        },
        CancelSource::new().token(),
    )
    .await
    .expect("200 响应头应建连成功");
    let err_ttfb = collect_first_stream_err(&mut ttfb_stream).await;
    assert!(matches!(
        err_ttfb,
        CoreError::Provider {
            code: Some(ref c),
            recovery: ProviderRecoveryAction::TransientTransport,
            ..
        } if c == STREAM_IDLE_TIMEOUT_CODE
    ));
    srv_ttfb.abort();

    // 3. 阶段 3：收到首事件后帧间空闲超时 -> stream_idle_timeout + TransientTransport
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (base_idle, _) = spawn_http_server(vec![MockReply::GatedSse {
        first_chunk: "data: {\"text\":\"首事件\"}\n\n".into(),
        entered: Arc::clone(&entered),
        release: Arc::clone(&release),
        tail_chunk: "data: [DONE]\n\n".into(),
    }])
    .await;
    let mut idle_stream = open_echo_stream(
        &client,
        creds.as_ref(),
        "k",
        &format!("{base_idle}/v1/stream"),
        StreamTimeoutConfig {
            connect_and_headers: Duration::from_secs(5),
            first_event: Duration::from_secs(5),
            idle: Duration::from_millis(80),
        },
        CancelSource::new().token(),
    )
    .await
    .expect("首包建连应成功");
    assert!(matches!(
        next_event(&mut idle_stream).await,
        Some(Ok(ModelStreamEvent::BlockDelta { .. }))
    ));
    let err_idle = collect_first_stream_err(&mut idle_stream).await;
    assert!(matches!(
        err_idle,
        CoreError::Provider {
            code: Some(ref c),
            recovery: ProviderRecoveryAction::TransientTransport,
            ..
        } if c == STREAM_IDLE_TIMEOUT_CODE
    ));
    release.notify_one();
}

#[test]
fn resettable_http_client_rebuilds_in_factory_mode_and_preserves_fixed_client() {
    let build_calls = Arc::new(AtomicUsize::new(0));
    let build_calls_ref = Arc::clone(&build_calls);
    let factory_client = ResettableHttpClient::with_factory(move || {
        build_calls_ref.fetch_add(1, Ordering::SeqCst);
        Ok(no_proxy_client())
    })
    .expect("工厂模式构造应成功");
    assert!(factory_client.is_reconstructible());
    assert_eq!(build_calls.load(Ordering::SeqCst), 1);
    assert_eq!(factory_client.reset_count(), 0);

    let cloned = factory_client.clone();
    assert!(cloned.reset());
    assert_eq!(build_calls.load(Ordering::SeqCst), 2);
    assert_eq!(factory_client.reset_count(), 1);
    assert_eq!(cloned.reset_count(), 1);

    let fixed = ResettableHttpClient::from_fixed_client(no_proxy_client());
    assert!(!fixed.is_reconstructible());
    assert!(!fixed.reset());
    assert_eq!(fixed.reset_count(), 0);
}

#[tokio::test]
async fn non_retryable_4xx_and_501_505_fail_immediately_with_numeric_code_and_redaction() {
    let (base_url, reqs) = spawn_http_server(vec![
        MockReply::error(400, r#"{"error":{"type":"invalid_request_error","message":"bad param"}}"#),
        MockReply::error(403, r#"{"error":{"code":"permission_denied","message":"forbidden"}}"#),
        MockReply::error(404, r#"{"error":{"code":"not_found_error","message":"missing"}}"#),
        MockReply::error(
            501,
            r#"{"error":{"code":5012,"type":"not_implemented","message":"拒绝 Bearer tok_88失败原因 与 sk-proj.secret123"}}"#,
        ),
        MockReply::error(
            505,
            r#"{"error":{"type":"version_not_supported","message":"bad http version"}}"#,
        ),
    ])
    .await;
    let client = no_proxy_client();
    let creds = MemoryCredentials::with_key("k", "sk-non-retryable");
    let endpoint = format!("{base_url}/v1/stream");

    for (idx, expected_status, expected_code) in [
        (1usize, 400u16, Some("invalid_request_error")),
        (2, 403, Some("permission_denied")),
        (3, 404, Some("not_found_error")),
        (4, 501, Some("5012")),
        (5, 505, Some("version_not_supported")),
    ] {
        let err = expect_stream_err(
            open_echo_stream(
                &client,
                creds.as_ref(),
                "k",
                &endpoint,
                StreamTimeoutConfig::default(),
                CancelSource::new().token(),
            )
            .await,
            "非重试状态码必须立即报错",
        );
        assert_eq!(reqs.lock().unwrap().len(), idx);
        match err {
            CoreError::Provider {
                code,
                message,
                recovery,
                status_code,
                ..
            } => {
                assert_eq!(status_code, Some(expected_status));
                assert_eq!(recovery, ProviderRecoveryAction::Fatal);
                assert_eq!(code.as_deref(), expected_code);
                if expected_status == 501 {
                    assert!(!message.contains("tok_88"));
                    assert!(!message.contains("sk-proj.secret123"));
                    assert!(message.contains("失败原因"));
                    assert!(message.contains("[REDACTED]"));
                }
            }
            other => panic!("预期 Provider 错误，实际：{other:?}"),
        }
    }
}

#[tokio::test]
async fn pre_cancelled_token_makes_zero_credential_reads_and_zero_requests() {
    let client = no_proxy_client();
    let creds = MemoryCredentials::with_key("k", "sk-precancel");
    let source = CancelSource::new();
    source.cancel();

    let err = expect_stream_err(
        open_echo_stream(
            &client,
            creds.as_ref(),
            "k",
            "http://127.0.0.1:9/v1/stream",
            StreamTimeoutConfig::default(),
            source.token(),
        )
        .await,
        "预取消必须立即返回 Cancelled",
    );
    assert_eq!(err, CoreError::Cancelled);
    assert_eq!(creds.read_count(), 0);
}

#[tokio::test]
async fn cancel_while_waiting_for_response_headers_aborts_within_200ms() {
    let arrived = Arc::new(Notify::new());
    let disconnected = Arc::new(Notify::new());
    let (base_url, _reqs) = spawn_http_server(vec![MockReply::HangUntilDrop {
        arrived: Some(Arc::clone(&arrived)),
        disconnected: Some(Arc::clone(&disconnected)),
    }])
    .await;

    let client = no_proxy_client();
    let creds = MemoryCredentials::with_key("k", "sk-wait-hdr-cancel");
    let source = CancelSource::new();
    let token = source.token();
    let handle = tokio::spawn(async move {
        open_echo_stream(
            &client,
            creds.as_ref(),
            "k",
            &format!("{base_url}/v1/stream"),
            StreamTimeoutConfig::default(),
            token,
        )
        .await
    });

    tokio::time::timeout(Duration::from_secs(2), arrived.notified())
        .await
        .expect("等待服务端收到请求超时");
    let t0 = Instant::now();
    source.cancel();

    let err = expect_stream_err(handle.await.expect("任务 panic"), "等待响应头取消必须报错");
    assert_eq!(err, CoreError::Cancelled);
    assert!(t0.elapsed() < Duration::from_millis(200));
    tokio::time::timeout(Duration::from_millis(300), disconnected.notified())
        .await
        .expect("取消后 300ms 内未释放连接");
}

#[tokio::test]
async fn cancel_during_hanging_stream_aborts_and_releases_connection() {
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (base_url, _reqs) = spawn_http_server(vec![MockReply::GatedSse {
        first_chunk: "data: {\"text\":\"首包\"}\n\n".into(),
        entered: Arc::clone(&entered),
        release: Arc::clone(&release),
        tail_chunk: "data: [DONE]\n\n".into(),
    }])
    .await;

    let client = no_proxy_client();
    let creds = MemoryCredentials::with_key("k", "sk-hang-stream");
    let source = CancelSource::new();
    let mut stream = open_echo_stream(
        &client,
        creds.as_ref(),
        "k",
        &format!("{base_url}/v1/stream"),
        StreamTimeoutConfig::default(),
        source.token(),
    )
    .await
    .expect("首包建连应成功");

    tokio::time::timeout(Duration::from_secs(2), entered.notified())
        .await
        .expect("等待流挂起超时");
    assert!(matches!(
        next_event(&mut stream).await,
        Some(Ok(ModelStreamEvent::BlockDelta { .. }))
    ));

    let t0 = Instant::now();
    source.cancel();
    let next = tokio::time::timeout(Duration::from_millis(300), next_event(&mut stream))
        .await
        .expect("取消挂起流超时");
    assert!(t0.elapsed() < Duration::from_millis(200));
    assert!(matches!(next, Some(Err(CoreError::Cancelled))));
    drop(stream);
    release.notify_one();
}

#[tokio::test]
async fn pre_first_byte_transport_error_does_not_silently_retry_and_returns_transient() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);
    let srv = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept 失败");
        let _ = read_http(&mut socket).await;
        hits_srv.fetch_add(1, Ordering::SeqCst);
        drop(socket);
    });
    let client = no_proxy_client();
    let creds = MemoryCredentials::with_key("k", "sk-tr-once");
    let err = expect_stream_err(
        open_echo_stream(
            &client,
            creds.as_ref(),
            "k",
            &format!("http://{addr}/v1/stream"),
            StreamTimeoutConfig::default(),
            CancelSource::new().token(),
        )
        .await,
        "首包前断连必须直接报错而不静默重试",
    );
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    assert!(matches!(
        err,
        CoreError::Provider {
            code: Some(ref c),
            recovery: ProviderRecoveryAction::TransientTransport,
            ..
        } if c == "transport_error"
    ));
    srv.await.expect("server 失败");
}

#[tokio::test]
async fn mid_stream_truncated_content_length_triggers_transport_error_without_retry_and_redacts_secret()
 {
    let custom_secret = "gw-opaque-stream-secret-66";
    let partial = "data: {\"text\":\"半截\"}\n\n";
    let raw = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 4096\r\nConnection: close\r\n\r\n{partial}"
    );
    let (base_url, reqs) = spawn_http_server(vec![MockReply::raw(raw)]).await;
    let client = no_proxy_client();
    let creds = MemoryCredentials::with_key("gw", custom_secret);

    let mut stream = open_echo_stream(
        &client,
        creds.as_ref(),
        "gw",
        &format!("{base_url}/gw/{custom_secret}"),
        StreamTimeoutConfig::default(),
        CancelSource::new().token(),
    )
    .await
    .expect("首包建连应成功");
    let err = collect_first_stream_err(&mut stream).await;
    assert_eq!(reqs.lock().unwrap().len(), 1, "首包后传输错误不得静默重试");
    assert!(matches!(
        err,
        CoreError::Provider {
            code: Some(ref c),
            recovery: ProviderRecoveryAction::TransientTransport,
            ..
        } if c == "transport_error"
    ));
    assert!(!format!("{err}").contains(custom_secret));
    assert!(!format!("{err:?}").contains(custom_secret));
}

#[tokio::test]
async fn missing_credential_and_401_return_clear_redacted_errors_for_sk_and_custom_secrets() {
    let sk_secret = "sk-proj-leak-probe-987654321";
    let custom_secret = "gw-token-custom-alpha-42";
    let (base_url, reqs) = spawn_http_server(vec![
        MockReply::error(
            401,
            format!(r#"{{"error":{{"message":"Incorrect API key: {sk_secret}","code":"invalid_api_key"}}}}"#),
        ),
        MockReply::error(
            401,
            format!(r#"{{"error":{{"type":"authentication_error","message":"invalid token: {custom_secret}"}}}}"#),
        ),
        MockReply::error(
            401,
            format!(r#"{{"detail":"bad auth","x-api-key":"{custom_secret}","hint":"Bearer \"{custom_secret}\""}}"#),
        ),
    ])
    .await;
    let client = no_proxy_client();
    let endpoint = format!("{base_url}/v1/stream");

    let missing_err = expect_stream_err(
        open_echo_stream(
            &client,
            MemoryCredentials::empty().as_ref(),
            "k",
            &endpoint,
            StreamTimeoutConfig::default(),
            CancelSource::new().token(),
        )
        .await,
        "缺少凭据必须报错",
    );
    assert!(matches!(missing_err, CoreError::Credential { .. }));
    assert_eq!(reqs.lock().unwrap().len(), 0);

    for (creds, leaked) in [
        (MemoryCredentials::with_key("k", sk_secret), sk_secret),
        (
            MemoryCredentials::with_key("gw", custom_secret),
            custom_secret,
        ),
        (
            MemoryCredentials::with_key("gw", custom_secret),
            custom_secret,
        ),
    ] {
        let err = expect_stream_err(
            open_echo_stream(
                &client,
                creds.as_ref(),
                if leaked == sk_secret { "k" } else { "gw" },
                &endpoint,
                StreamTimeoutConfig::default(),
                CancelSource::new().token(),
            )
            .await,
            "HTTP 401 必须报错",
        );
        assert!(matches!(
            err,
            CoreError::Provider {
                recovery: ProviderRecoveryAction::Fatal,
                status_code: Some(401),
                ..
            }
        ));
        assert!(!format!("{err}").contains(leaked));
        assert!(!format!("{err:?}").contains(leaked));
    }
    assert_eq!(reqs.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn http_context_overflow_including_wrapped_500_fails_immediately_without_retry() {
    let (base_url, reqs) = spawn_http_server(vec![MockReply::error(
        500,
        r#"{"type":"error","error":{"type":"api_error","message":"prompt is too long: 213462 tokens > 200000 maximum"}}"#,
    )])
    .await;
    let client = no_proxy_client();
    let creds = MemoryCredentials::with_key("k", "sk-500-overflow");

    let err = expect_stream_err(
        open_echo_stream(
            &client,
            creds.as_ref(),
            "k",
            &format!("{base_url}/v1/stream"),
            StreamTimeoutConfig::default(),
            CancelSource::new().token(),
        )
        .await,
        "HTTP 500 超窗必须立即报错",
    );
    assert_eq!(reqs.lock().unwrap().len(), 1);
    assert!(matches!(
        err,
        CoreError::Provider {
            code: Some(ref c),
            recovery: ProviderRecoveryAction::ContextOverflow,
            status_code: Some(500),
            ..
        } if c == "context_length_exceeded"
    ));
}

#[tokio::test]
async fn chunked_utf8_sse_frames_preserve_multibyte_chars_across_arbitrary_splits() {
    let expected = "工作区/配置/设置.json 中文多字节边界";
    let payload = minimal_sse(expected).replace('\n', "\r\n").into_bytes();
    let (base_url, reqs) = spawn_http_server(vec![MockReply::ChunkedBytes {
        content_type: "text/event-stream",
        body: payload,
        chunk_size: 7,
    }])
    .await;
    let client = no_proxy_client();
    let creds = MemoryCredentials::with_key("k", "sk-utf8");
    let mut stream = open_echo_stream(
        &client,
        creds.as_ref(),
        "k",
        &format!("{base_url}/v1/stream"),
        StreamTimeoutConfig::default(),
        CancelSource::new().token(),
    )
    .await
    .expect("7B 分片流建连应成功");

    let text = collect_stream_text(&mut stream).await;
    assert_eq!(text, expected);
    assert!(!text.contains('\u{FFFD}'));
    let recorded: Vec<RecordedHttp> = reqs.lock().unwrap().clone();
    assert_eq!(recorded.len(), 1);
}
