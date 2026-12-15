//! `provider-common` 公共流式 HTTP POST、退避重试、取消、截断传输、401 脱敏与超窗不重试集成测试。
//!
//! 承载从三协议 `tests/http_stream.rs` 下沉收口的公共传输层行为；各协议仅保留专有端点、请求体、头部与 SSE 事件映射测试。

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use agent_core::{
    CancelSource, CancelToken, CoreError, CredentialStore, ModelStream, ModelStreamEvent,
    SecretString, StopReason, StreamBlockDelta,
};
use provider_common::test_support::{
    MemoryCredentials, MockReply, RecordedHttp, expect_stream_err, next_event, no_proxy_client,
    read_http, spawn_http_server,
};
use provider_common::{
    ProviderRequestContext, RetryConfig, SseEventDecoder, SseFrame, SseLineFramer,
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

fn fast_retry() -> RetryConfig {
    RetryConfig {
        max_retries: 2,
        initial_backoff: Duration::from_millis(5),
        max_backoff: Duration::from_millis(10),
    }
}

async fn open_echo_stream(
    client: &reqwest::Client,
    creds: &dyn CredentialStore,
    key: &str,
    endpoint: &str,
    retry: RetryConfig,
    cancel: CancelToken,
) -> Result<ModelStream, CoreError> {
    let body = json!({ "stream": true });
    open_json_sse_stream(
        ProviderRequestContext {
            client,
            credentials: creds,
            credential_key: key,
            endpoint,
            retry,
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
async fn retries_429_with_retry_after_zero_and_succeeds_on_second_attempt() {
    let (base_url, reqs) = spawn_http_server(vec![
        MockReply::raw(
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 0\r\nContent-Type: application/json\r\nContent-Length: 48\r\nConnection: close\r\n\r\n{\"error\":{\"type\":\"rate_limit_error\",\"message\":\"x\"}}",
        ),
        MockReply::sse(minimal_sse("重试成功")),
    ])
    .await;
    let client = no_proxy_client();
    let creds = MemoryCredentials::with_key("k", "sk-retry-ok");
    let mut stream = open_echo_stream(
        &client,
        creds.as_ref(),
        "k",
        &format!("{base_url}/v1/stream"),
        RetryConfig {
            max_retries: 2,
            initial_backoff: Duration::from_secs(10),
            max_backoff: Duration::from_secs(10),
        },
        CancelSource::new().token(),
    )
    .await
    .expect("Retry-After: 0 重试后应建连成功");

    assert_eq!(collect_stream_text(&mut stream).await, "重试成功");
    assert_eq!(reqs.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn stops_retrying_after_max_retries_on_persistent_429_503_and_529() {
    let body = r#"{"error":{"type":"overloaded_error","message":"busy"}}"#;
    for status in [429u16, 503u16, 529u16] {
        let raw = format!(
            "HTTP/1.1 {status} Transient\r\nRetry-After: 0\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let (base_url, reqs) = spawn_http_server(vec![
            MockReply::raw(raw.clone()),
            MockReply::raw(raw.clone()),
            MockReply::raw(raw),
        ])
        .await;
        let client = no_proxy_client();
        let creds = MemoryCredentials::with_key("k", "sk-exhaust");
        let err = expect_stream_err(
            open_echo_stream(
                &client,
                creds.as_ref(),
                "k",
                &format!("{base_url}/v1/stream"),
                fast_retry(),
                CancelSource::new().token(),
            )
            .await,
            "持久瞬态错误耗尽重试必须报错",
        );
        assert_eq!(
            reqs.lock().unwrap().len(),
            3,
            "status={status} 应尝试 1+2 次"
        );
        assert!(matches!(
            err,
            CoreError::Provider {
                retryable: true,
                status_code: Some(s),
                ..
            } if s == status
        ));
    }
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
                fast_retry(),
                CancelSource::new().token(),
            )
            .await,
            "非重试状态码必须立即报错",
        );
        assert_eq!(
            reqs.lock().unwrap().len(),
            idx,
            "HTTP {expected_status} 不得重试"
        );
        match err {
            CoreError::Provider {
                code,
                message,
                retryable,
                status_code,
            } => {
                assert_eq!(status_code, Some(expected_status));
                assert!(!retryable);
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
            fast_retry(),
            source.token(),
        )
        .await,
        "预取消必须立即返回 Cancelled",
    );
    assert_eq!(err, CoreError::Cancelled);
    assert_eq!(creds.read_count(), 0);
}

#[tokio::test]
async fn cancel_during_retry_after_sleep_aborts_within_200ms() {
    let (base_url, reqs) = spawn_http_server(vec![MockReply::raw(
        "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 30\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
    )])
    .await;
    let client = no_proxy_client();
    let creds = MemoryCredentials::with_key("k", "sk-cancel-sleep");
    let source = CancelSource::new();
    let trigger = source.clone();

    let handle = tokio::spawn(async move {
        open_echo_stream(
            &client,
            creds.as_ref(),
            "k",
            &format!("{base_url}/v1/stream"),
            RetryConfig {
                max_retries: 2,
                initial_backoff: Duration::from_secs(30),
                max_backoff: Duration::from_secs(30),
            },
            source.token(),
        )
        .await
    });

    let deadline = Instant::now() + Duration::from_secs(2);
    while reqs.lock().unwrap().is_empty() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(reqs.lock().unwrap().len(), 1);
    let t0 = Instant::now();
    trigger.cancel();

    let err = expect_stream_err(handle.await.expect("任务 panic"), "sleep 取消必须报错");
    assert_eq!(err, CoreError::Cancelled);
    assert!(t0.elapsed() < Duration::from_millis(200));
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
            fast_retry(),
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
        fast_retry(),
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
async fn retries_pre_first_byte_transport_error_and_reports_retryable_on_exhaustion() {
    let listener1 = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr1 = listener1.local_addr().expect("地址失败");
    let hits1 = Arc::new(AtomicUsize::new(0));
    let hits1_srv = Arc::clone(&hits1);
    let srv1 = tokio::spawn(async move {
        for attempt in 0..2 {
            let (mut socket, _) = listener1.accept().await.expect("accept 失败");
            let _ = read_http(&mut socket).await;
            hits1_srv.fetch_add(1, Ordering::SeqCst);
            if attempt == 0 {
                drop(socket);
            } else {
                let sse = minimal_sse("恢复");
                let raw = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sse}",
                    sse.len()
                );
                let _ = socket.write_all(raw.as_bytes()).await;
            }
        }
    });
    let client = no_proxy_client();
    let creds = MemoryCredentials::with_key("k", "sk-tr-recover");
    let mut stream = open_echo_stream(
        &client,
        creds.as_ref(),
        "k",
        &format!("http://{addr1}/v1/stream"),
        fast_retry(),
        CancelSource::new().token(),
    )
    .await
    .expect("首包前断连重试后应成功");
    assert_eq!(collect_stream_text(&mut stream).await, "恢复");
    assert_eq!(hits1.load(Ordering::SeqCst), 2);
    srv1.await.expect("server1 失败");

    let listener2 = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr2 = listener2.local_addr().expect("地址失败");
    let hits2 = Arc::new(AtomicUsize::new(0));
    let hits2_srv = Arc::clone(&hits2);
    let srv2 = tokio::spawn(async move {
        for _ in 0..3 {
            let (mut socket, _) = listener2.accept().await.expect("accept 失败");
            let _ = read_http(&mut socket).await;
            hits2_srv.fetch_add(1, Ordering::SeqCst);
            drop(socket);
        }
    });
    let err = expect_stream_err(
        open_echo_stream(
            &client,
            creds.as_ref(),
            "k",
            &format!("http://{addr2}/v1/stream"),
            fast_retry(),
            CancelSource::new().token(),
        )
        .await,
        "持续首包前断连耗尽重试必须报错",
    );
    assert_eq!(hits2.load(Ordering::SeqCst), 3);
    assert!(matches!(
        err,
        CoreError::Provider {
            code: Some(ref c),
            retryable: true,
            ..
        } if c == "transport_error"
    ));
    srv2.await.expect("server2 失败");
}

#[tokio::test]
async fn retries_503_without_retry_after_using_exponential_backoff() {
    let err_503 = MockReply::error(
        503,
        r#"{"error":{"message":"temporarily unavailable","type":"server_error"}}"#,
    );
    let err_503_2 = MockReply::error(
        503,
        r#"{"error":{"message":"temporarily unavailable","type":"server_error"}}"#,
    );
    let (base_url, reqs) = spawn_http_server(vec![
        err_503,
        err_503_2,
        MockReply::sse(minimal_sse("退避恢复")),
    ])
    .await;
    let client = no_proxy_client();
    let creds = MemoryCredentials::with_key("k", "sk-backoff");

    let started = Instant::now();
    let mut stream = open_echo_stream(
        &client,
        creds.as_ref(),
        "k",
        &format!("{base_url}/v1/stream"),
        RetryConfig {
            max_retries: 2,
            initial_backoff: Duration::from_millis(25),
            max_backoff: Duration::from_millis(60),
        },
        CancelSource::new().token(),
    )
    .await
    .expect("503 指数退避重试后应成功");
    let elapsed = started.elapsed();

    assert_eq!(collect_stream_text(&mut stream).await, "退避恢复");
    assert_eq!(reqs.lock().unwrap().len(), 3);
    assert!(
        elapsed >= Duration::from_millis(50),
        "预期经过指数退避（>= 50ms），实际：{elapsed:?}"
    );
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
        fast_retry(),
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
            retryable: true,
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

    // 1. 缺失凭据：零网络请求直接报错
    let missing_err = expect_stream_err(
        open_echo_stream(
            &client,
            MemoryCredentials::empty().as_ref(),
            "k",
            &endpoint,
            fast_retry(),
            CancelSource::new().token(),
        )
        .await,
        "缺少凭据必须报错",
    );
    assert!(matches!(missing_err, CoreError::Credential { .. }));
    assert_eq!(reqs.lock().unwrap().len(), 0);

    // 2. sk-proj-... 与自定义无前缀密钥（标准及非标准 JSON）401 均不重试且全量脱敏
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
                fast_retry(),
                CancelSource::new().token(),
            )
            .await,
            "HTTP 401 必须报错",
        );
        assert!(matches!(
            err,
            CoreError::Provider {
                retryable: false,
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
            RetryConfig {
                max_retries: 3,
                ..fast_retry()
            },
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
            retryable: false,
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
        fast_retry(),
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
