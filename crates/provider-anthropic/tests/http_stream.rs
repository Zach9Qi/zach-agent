//! 本地 mock HTTP server 集成测试（`tokio::net::TcpListener`），不发起任何外网请求。

use std::collections::HashMap;
use std::future::poll_fn;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use agent_core::{
    AgentRuntime, BoxFuture, CancelSource, ContentBlock, CoreError, CredentialStore, Message,
    ModelProvider, ModelRequest, ModelStream, ModelStreamEvent, ProtocolKind, ReasoningOpaque,
    ResponseAccumulator, Role, RunOutcome, SecretString, StopReason, StreamBlockDelta, Tool,
    ToolCallContext, ToolDefinition, ToolOutput, ToolResultContent, TurnRequest,
};
use provider_anthropic::{ANTHROPIC_VERSION, AnthropicConfig, AnthropicProvider, AuthMode};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, Notify};

struct MemoryCredentials {
    entries: Mutex<HashMap<String, SecretString>>,
    reads: AtomicUsize,
}

impl MemoryCredentials {
    fn with_key(key: &str, secret: &str) -> Arc<Self> {
        let mut map = HashMap::new();
        map.insert(key.to_owned(), SecretString::new(secret));
        Arc::new(Self {
            entries: Mutex::new(map),
            reads: AtomicUsize::new(0),
        })
    }

    fn empty() -> Arc<Self> {
        Arc::new(Self {
            entries: Mutex::new(HashMap::new()),
            reads: AtomicUsize::new(0),
        })
    }

    fn read_count(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }
}

impl CredentialStore for MemoryCredentials {
    fn get_secret<'a>(
        &'a self,
        key: &'a str,
    ) -> BoxFuture<'a, Result<Option<SecretString>, CoreError>> {
        Box::pin(async move {
            self.reads.fetch_add(1, Ordering::SeqCst);
            let guard = self.entries.lock().await;
            Ok(guard.get(key).cloned())
        })
    }

    fn set_secret<'a>(
        &'a self,
        key: &'a str,
        secret: SecretString,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            let mut guard = self.entries.lock().await;
            guard.insert(key.to_owned(), secret);
            Ok(())
        })
    }

    fn delete_secret<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            let mut guard = self.entries.lock().await;
            guard.remove(key);
            Ok(())
        })
    }
}

#[derive(Debug, Clone)]
struct RecordedRequest {
    request_line: String,
    headers: HashMap<String, String>,
    body: String,
}

async fn read_http_request(socket: &mut TcpStream) -> RecordedRequest {
    let mut buf = Vec::new();
    let mut temp = [0u8; 4096];
    let header_end = loop {
        let n = socket.read(&mut temp).await.expect("读取客户端请求失败");
        assert!(n > 0, "客户端未发完 HTTP 请求头即关闭连接");
        buf.extend_from_slice(&temp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };

    let head = std::str::from_utf8(&buf[..header_end]).expect("HTTP 请求头非 UTF-8");
    let mut lines = head.split("\r\n");
    let request_line = lines.next().expect("缺少请求行").to_owned();
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    let content_length: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);

    while buf.len() - header_end < content_length {
        let n = socket.read(&mut temp).await.expect("读取请求体失败");
        assert!(n > 0, "客户端未发完 HTTP 请求体即关闭连接");
        buf.extend_from_slice(&temp[..n]);
    }
    let body = String::from_utf8(buf[header_end..header_end + content_length].to_vec())
        .expect("请求体非 UTF-8");
    RecordedRequest {
        request_line,
        headers,
        body,
    }
}

fn no_proxy_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("构造测试用 reqwest::Client 失败")
}

async fn next_event(stream: &mut ModelStream) -> Option<Result<ModelStreamEvent, CoreError>> {
    poll_fn(|cx| stream.as_mut().poll_next(cx)).await
}

fn expect_stream_err(res: Result<ModelStream, CoreError>, msg: &str) -> CoreError {
    match res {
        Ok(_) => panic!("{msg}"),
        Err(err) => err,
    }
}

fn sample_request() -> ModelRequest {
    ModelRequest {
        model: "claude-sonnet-4-5-20250929".into(),
        system: Some("你是桌面开发助手".into()),
        messages: vec![
            Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: "请检查工作区配置".into(),
                }],
            },
            Message {
                role: Role::Assistant,
                content: vec![ContentBlock::Thinking {
                    text: "异协议推理应过滤".into(),
                    opaque: Some(ReasoningOpaque {
                        protocol: ProtocolKind::OpenAiResponses,
                        payload: "enc_foreign".into(),
                        item_id: None,
                    }),
                }],
            },
            Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: "顺便输出中文摘要".into(),
                }],
            },
        ],
        tools: vec![],
        max_tokens: None,
        temperature: None,
        stop_sequences: vec![],
        reasoning: None,
    }
}

fn minimal_ok_sse() -> &'static str {
    concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_ok\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":10,\"cache_read_input_tokens\":40,\"output_tokens\":1}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"重试成功\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":6}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    )
}

#[tokio::test]
async fn stream_happy_path_verifies_headers_body_auth_modes_and_chunked_utf8_sse() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("绑定本地端口失败");
    let addr = listener.local_addr().expect("读取地址失败");
    let recorded = Arc::new(Mutex::new(Vec::<RecordedRequest>::new()));
    let recorded_srv = Arc::clone(&recorded);

    let server = tokio::spawn(async move {
        let fixture = include_str!("fixtures/thinking_tool_use_stream.sse");
        for idx in 0..2 {
            let (mut socket, _) = listener.accept().await.expect("accept 失败");
            let req = read_http_request(&mut socket).await;
            recorded_srv.lock().await.push(req);

            let header =
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
            socket.write_all(header.as_bytes()).await.expect("写头失败");
            socket.flush().await.expect("flush 头失败");

            // 第一次使用 \r\n 并按 7 字节小片写出，必然将 3 字节中文字符切开在不同 TCP 分片。
            let payload = if idx == 0 {
                fixture.replace('\n', "\r\n").into_bytes()
            } else {
                minimal_ok_sse().as_bytes().to_vec()
            };
            for chunk in payload.chunks(7) {
                socket.write_all(chunk).await.expect("写 SSE 分片失败");
                socket.flush().await.expect("flush 分片失败");
            }
            socket.shutdown().await.expect("关闭写半边失败");
        }
    });

    // 1. 默认 ApiKey 模式 + extra_headers + 尾部斜杠 base_url
    let provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr}/"),
            extra_headers: vec![(
                "anthropic-beta".into(),
                "interleaved-thinking-2025-05-14".into(),
            )],
            ..AnthropicConfig::default()
        },
        MemoryCredentials::with_key("anthropic", "sk-ant-test-key-001"),
        no_proxy_client(),
    );
    assert_eq!(provider.id(), "anthropic");
    assert_eq!(provider.protocol(), ProtocolKind::AnthropicMessages);

    let cancel = CancelSource::new();
    let mut stream = provider
        .stream(sample_request(), cancel.token())
        .await
        .expect("流式建连应成功");
    let mut acc = ResponseAccumulator::new();
    while let Some(item) = next_event(&mut stream).await {
        let ev = item.expect("合法流事件不应出错");
        acc.push(&ev).expect("ResponseAccumulator 推入失败");
    }
    let response = acc.finish().expect("ResponseAccumulator 收敛失败");
    assert_eq!(response.stop_reason, StopReason::ToolUse);
    assert_eq!(response.usage.input_tokens, 1500);
    assert_eq!(response.usage.output_tokens, 96);
    assert_eq!(response.usage.cache_read_tokens, Some(1000));
    assert_eq!(response.usage.cache_creation_tokens, Some(180));
    let json_text = serde_json::to_string(&response).expect("序列化失败");
    assert!(!json_text.contains('\u{FFFD}'));
    assert!(json_text.contains("配置/设置.json"));

    // 2. Bearer 认证模式
    let bearer_provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr}"),
            credential_key: "gateway".into(),
            auth_mode: AuthMode::Bearer,
            ..AnthropicConfig::default()
        },
        MemoryCredentials::with_key("gateway", "gw-token-abc"),
        no_proxy_client(),
    );
    let mut bearer_stream = bearer_provider
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("Bearer 模式建连应成功");
    let mut acc2 = ResponseAccumulator::new();
    while let Some(item) = next_event(&mut bearer_stream).await {
        acc2.push(&item.expect("事件不应报错")).expect("推入失败");
    }
    let resp2 = acc2.finish().expect("收敛失败");
    assert_eq!(resp2.stop_reason, StopReason::EndTurn);
    assert_eq!(resp2.usage.input_tokens, 50);

    server.await.expect("mock server 任务异常");

    let reqs = recorded.lock().await;
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].request_line, "POST /v1/messages HTTP/1.1");
    assert_eq!(
        reqs[0].headers.get("x-api-key").map(String::as_str),
        Some("sk-ant-test-key-001")
    );
    assert_eq!(
        reqs[0].headers.get("anthropic-version").map(String::as_str),
        Some(ANTHROPIC_VERSION)
    );
    assert_eq!(
        reqs[0].headers.get("anthropic-beta").map(String::as_str),
        Some("interleaved-thinking-2025-05-14")
    );
    let body0: Value = serde_json::from_str(&reqs[0].body).expect("请求体应为 JSON");
    assert_eq!(body0["stream"], true);
    // T-054：顶层自动缓存断点 + system 数组块稳定断点。
    assert_eq!(body0["cache_control"], json!({ "type": "ephemeral" }));
    assert_eq!(
        body0["system"],
        json!([{
            "type": "text",
            "text": "你是桌面开发助手",
            "cache_control": { "type": "ephemeral" }
        }])
    );
    assert_eq!(
        body0["messages"]
            .as_array()
            .expect("messages 应为数组")
            .len(),
        1,
        "中间变空的 Assistant 跳过后两侧 User 应合并为 1 条"
    );

    assert_eq!(
        reqs[1].headers.get("authorization").map(String::as_str),
        Some("Bearer gw-token-abc")
    );
    assert!(!reqs[1].headers.contains_key("x-api-key"));
}

#[tokio::test]
async fn integrates_with_agent_runtime_for_two_step_tool_use_turn() {
    struct EchoTool;
    impl Tool for EchoTool {
        fn definition(&self) -> ToolDefinition {
            ToolDefinition {
                name: "inspect_screen".into(),
                description: "读取配置".into(),
                input_schema: json!({"type": "object"}),
                strict: None,
            }
        }

        fn execute(
            &self,
            call: ToolCallContext,
            _cancel: agent_core::CancelToken,
            _progress: agent_core::ToolProgress,
        ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
            Box::pin(async move {
                Ok(ToolOutput {
                    content: vec![ToolResultContent::Text(format!(
                        "已读取 {}",
                        call.arguments["path"].as_str().unwrap_or("")
                    ))],
                    is_error: false,
                })
            })
        }
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let server = tokio::spawn(async move {
        let step0 = include_str!("fixtures/thinking_tool_use_stream.sse");
        let step1 = minimal_ok_sse();
        for body in [step0, step1] {
            let (mut socket, _) = listener.accept().await.expect("accept 失败");
            let _ = read_http_request(&mut socket).await;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            socket.write_all(resp.as_bytes()).await.expect("写响应失败");
        }
    });

    let provider = Arc::new(AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr}"),
            ..AnthropicConfig::default()
        },
        MemoryCredentials::with_key("anthropic", "sk-ant-rt-test"),
        no_proxy_client(),
    ));
    let runtime = AgentRuntime::new(provider).with_tools(vec![Arc::new(EchoTool)]);
    let result = runtime
        .run_turn(
            TurnRequest::new(
                "sess_rt",
                "claude-sonnet-4-5-20250929",
                vec![Message {
                    role: Role::User,
                    content: vec![ContentBlock::Text {
                        text: "检查配置".into(),
                    }],
                }],
            ),
            CancelSource::new().token(),
        )
        .await
        .expect("AgentRuntime 驱动 Anthropic 适配器应成功");

    assert_eq!(result.outcome, RunOutcome::Completed);
    assert_eq!(result.steps_completed, 2);
    assert_eq!(result.usage.input_tokens, 1550);
    assert_eq!(result.usage.output_tokens, 102);
    server.await.expect("mock server 失败");
}

#[tokio::test]
async fn retries_429_with_retry_after_zero_and_succeeds_on_second_attempt() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        for attempt in 0..2 {
            let (mut socket, _) = listener.accept().await.expect("accept 失败");
            let _ = read_http_request(&mut socket).await;
            hits_srv.fetch_add(1, Ordering::SeqCst);
            if attempt == 0 {
                let err_body =
                    r#"{"type":"error","error":{"type":"rate_limit_error","message":"限流中"}}"#;
                let resp = format!(
                    "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 0\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    err_body.len(),
                    err_body
                );
                socket
                    .write_all(resp.as_bytes())
                    .await
                    .expect("写 429 失败");
            } else {
                let sse = minimal_ok_sse();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    sse.len(),
                    sse
                );
                socket
                    .write_all(resp.as_bytes())
                    .await
                    .expect("写 200 失败");
            }
        }
    });

    let provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr}"),
            max_retries: 2,
            ..AnthropicConfig::default()
        },
        MemoryCredentials::with_key("anthropic", "sk-ant-retry-test"),
        no_proxy_client(),
    );

    let mut stream = provider
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("429 重试后二次 200 应成功");
    let mut acc = ResponseAccumulator::new();
    while let Some(item) = next_event(&mut stream).await {
        acc.push(&item.expect("事件不应失败")).expect("推入失败");
    }
    let resp = acc.finish().expect("收敛失败");
    assert_eq!(resp.stop_reason, StopReason::EndTurn);
    assert_eq!(hits.load(Ordering::SeqCst), 2);
    server.await.expect("mock server 失败");
}

#[tokio::test]
async fn stops_retrying_after_max_retries_on_persistent_429_and_529() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        let statuses = [
            (429, "Too Many Requests", "rate_limit_error"),
            (529, "Overloaded", "overloaded_error"),
            (529, "Overloaded", "overloaded_error"),
        ];
        for (code, reason, err_type) in statuses {
            let (mut socket, _) = listener.accept().await.expect("accept 失败");
            let _ = read_http_request(&mut socket).await;
            hits_srv.fetch_add(1, Ordering::SeqCst);
            let body =
                format!(r#"{{"type":"error","error":{{"type":"{err_type}","message":"busy"}}}}"#);
            let resp = format!(
                "HTTP/1.1 {code} {reason}\r\nRetry-After: 0\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            socket.write_all(resp.as_bytes()).await.expect("写响应失败");
        }
    });

    let provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr}"),
            max_retries: 2,
            initial_backoff: Duration::from_millis(5),
            max_backoff: Duration::from_millis(20),
            ..AnthropicConfig::default()
        },
        MemoryCredentials::with_key("anthropic", "sk-ant-exhaust-test"),
        no_proxy_client(),
    );

    let err = expect_stream_err(
        provider
            .stream(sample_request(), CancelSource::new().token())
            .await,
        "超过最大重试次数必须报错",
    );
    assert_eq!(hits.load(Ordering::SeqCst), 3);
    match err {
        CoreError::Provider {
            code,
            retryable,
            status_code,
            ..
        } => {
            assert_eq!(code.as_deref(), Some("overloaded_error"));
            assert!(retryable);
            assert_eq!(status_code, Some(529));
        }
        other => panic!("预期 CoreError::Provider(529)，实际：{other:?}"),
    }
    server.await.expect("mock server 失败");
}

#[tokio::test]
async fn http_400_fails_immediately_without_retry() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept 失败");
        let _ = read_http_request(&mut socket).await;
        hits_srv.fetch_add(1, Ordering::SeqCst);
        let body =
            r#"{"type":"error","error":{"type":"invalid_request_error","message":"bad messages"}}"#;
        let resp = format!(
            "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        socket
            .write_all(resp.as_bytes())
            .await
            .expect("写 400 失败");
    });

    let provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr}"),
            max_retries: 3,
            ..AnthropicConfig::default()
        },
        MemoryCredentials::with_key("anthropic", "sk-ant-400-test"),
        no_proxy_client(),
    );

    let err = expect_stream_err(
        provider
            .stream(sample_request(), CancelSource::new().token())
            .await,
        "HTTP 400 必须失败",
    );
    assert_eq!(hits.load(Ordering::SeqCst), 1, "HTTP 400 不得重试");
    match err {
        CoreError::Provider {
            code,
            retryable,
            status_code,
            ..
        } => {
            assert_eq!(code.as_deref(), Some("invalid_request_error"));
            assert!(!retryable);
            assert_eq!(status_code, Some(400));
        }
        other => panic!("预期 CoreError::Provider(400)，实际：{other:?}"),
    }
    server.await.expect("mock server 失败");
}

#[tokio::test]
async fn pre_cancelled_token_makes_zero_network_requests() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        if let Ok(Ok((_socket, _))) =
            tokio::time::timeout(Duration::from_millis(120), listener.accept()).await
        {
            hits_srv.fetch_add(1, Ordering::SeqCst);
        }
    });

    let provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr}"),
            ..AnthropicConfig::default()
        },
        MemoryCredentials::with_key("anthropic", "sk-ant-precancel"),
        no_proxy_client(),
    );

    let source = CancelSource::new();
    source.cancel();
    let err = expect_stream_err(
        provider.stream(sample_request(), source.token()).await,
        "建连前已取消必须返回 CoreError::Cancelled",
    );
    assert_eq!(err, CoreError::Cancelled);

    server.await.expect("监听任务异常");
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "建连前已取消不得发出网络请求"
    );
}

#[tokio::test]
async fn cancel_during_retry_after_sleep_aborts_within_200ms() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let sent_429 = Arc::new(Notify::new());
    let sent_429_srv = Arc::clone(&sent_429);
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept 失败");
        let _ = read_http_request(&mut socket).await;
        hits_srv.fetch_add(1, Ordering::SeqCst);
        let body = r#"{"type":"error","error":{"type":"rate_limit_error","message":"wait 30s"}}"#;
        let resp = format!(
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 30\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        socket
            .write_all(resp.as_bytes())
            .await
            .expect("写 429 失败");
        socket.flush().await.expect("flush 失败");
        sent_429_srv.notify_one();
    });

    let provider = Arc::new(AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr}"),
            max_retries: 2,
            ..AnthropicConfig::default()
        },
        MemoryCredentials::with_key("anthropic", "sk-ant-backoff-cancel"),
        no_proxy_client(),
    ));

    let source = CancelSource::new();
    let token = source.token();
    let handle = tokio::spawn(async move { provider.stream(sample_request(), token).await });

    tokio::time::timeout(Duration::from_secs(2), sent_429.notified())
        .await
        .expect("等待 mock server 发送 429 超时");
    tokio::time::sleep(Duration::from_millis(15)).await;
    let cancelled_at = Instant::now();
    source.cancel();

    let res = handle.await.expect("客户端任务 panic");
    let elapsed = cancelled_at.elapsed();
    assert_eq!(
        expect_stream_err(res, "退避期取消必须返回错误"),
        CoreError::Cancelled
    );
    assert!(
        elapsed < Duration::from_millis(200),
        "退避取消耗时过长：{elapsed:?}（预期 < 200ms）"
    );
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    server.await.expect("mock server 失败");
}

#[tokio::test]
async fn cancel_during_hanging_stream_aborts_and_releases_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let disconnected = Arc::new(Notify::new());
    let disconnected_srv = Arc::clone(&disconnected);

    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept 失败");
        let _ = read_http_request(&mut socket).await;
        let partial_sse = concat!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_hang\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":10,\"output_tokens\":1}}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"首块已送达\"}}\n\n",
        );
        socket
            .write_all(partial_sse.as_bytes())
            .await
            .expect("写首块失败");
        socket.flush().await.expect("flush 失败");

        // 挂起保持连接，等待客户端取消并释放连接（观测到 EOF 或连接复位）。
        let mut sink = [0u8; 16];
        let _ = socket.read(&mut sink).await;
        disconnected_srv.notify_one();
    });

    let provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr}"),
            ..AnthropicConfig::default()
        },
        MemoryCredentials::with_key("anthropic", "sk-ant-hang-cancel"),
        no_proxy_client(),
    );

    let source = CancelSource::new();
    let mut stream = provider
        .stream(sample_request(), source.token())
        .await
        .expect("建连应成功");

    // 读到首个文本增量
    let mut saw_first_text = false;
    while let Some(item) = next_event(&mut stream).await {
        if matches!(
            item.expect("首块不应出错"),
            ModelStreamEvent::BlockDelta {
                delta: StreamBlockDelta::Text(ref t),
                ..
            } if t == "首块已送达"
        ) {
            saw_first_text = true;
            break;
        }
    }
    assert!(saw_first_text, "应先收到首个文本增量");

    let cancelled_at = Instant::now();
    source.cancel();

    let next_item = tokio::time::timeout(Duration::from_millis(200), next_event(&mut stream))
        .await
        .expect("流挂起取消超时（> 200ms）");
    assert_eq!(next_item, Some(Err(CoreError::Cancelled)));
    assert!(cancelled_at.elapsed() < Duration::from_millis(200));

    tokio::time::timeout(Duration::from_millis(300), disconnected.notified())
        .await
        .expect("触发取消后服务端未在 300ms 内观测到连接释放");
    server.await.expect("mock server 失败");
}

#[tokio::test]
async fn mid_stream_disconnect_returns_error_without_silent_retry() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept 失败");
        let _ = read_http_request(&mut socket).await;
        hits_srv.fetch_add(1, Ordering::SeqCst);
        let partial = concat!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_drop\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":10,\"output_tokens\":1}}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"半截\"}}\n\n",
        );
        socket
            .write_all(partial.as_bytes())
            .await
            .expect("写半截响应失败");
        // 未发送 message_stop 直接关闭连接
        drop(socket);
    });

    let provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr}"),
            max_retries: 2,
            ..AnthropicConfig::default()
        },
        MemoryCredentials::with_key("anthropic", "sk-ant-disconnect"),
        no_proxy_client(),
    );

    let mut stream = provider
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("首包建连应成功");
    let mut saw_error = None;
    while let Some(item) = next_event(&mut stream).await {
        if let Err(err) = item {
            saw_error = Some(err);
            break;
        }
    }
    let err = saw_error.expect("中途断连必须在流内返回错误");
    assert!(matches!(
        err,
        CoreError::Provider {
            retryable: true,
            ..
        }
    ));
    assert_eq!(hits.load(Ordering::SeqCst), 1, "首包后断连不得静默重试");
    server.await.expect("mock server 失败");
}

#[tokio::test]
async fn missing_credential_and_401_return_clear_redacted_errors() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let secret_probe = "sk-ant-api03-leak-probe-987654321";
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept 失败");
        let _ = read_http_request(&mut socket).await;
        hits_srv.fetch_add(1, Ordering::SeqCst);
        // 故意在 401 响应体中回显非法密钥，验证适配器脱敏防泄露。
        let body = format!(
            r#"{{"type":"error","error":{{"type":"authentication_error","message":"invalid x-api-key: {secret_probe}"}}}}"#
        );
        let resp = format!(
            "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        socket
            .write_all(resp.as_bytes())
            .await
            .expect("写 401 失败");
    });

    // 1. 缺失凭据：零网络请求直接返回 CoreError::Credential
    let missing_provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr}"),
            ..AnthropicConfig::default()
        },
        MemoryCredentials::empty(),
        no_proxy_client(),
    );
    let missing_err = expect_stream_err(
        missing_provider
            .stream(sample_request(), CancelSource::new().token())
            .await,
        "缺少密钥必须返回错误",
    );
    assert!(matches!(missing_err, CoreError::Credential { .. }));
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    // 2. HTTP 401：单次即败且 Display / Debug 均不含密钥原文
    let auth_provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr}"),
            max_retries: 2,
            ..AnthropicConfig::default()
        },
        MemoryCredentials::with_key("anthropic", secret_probe),
        no_proxy_client(),
    );
    let err_401 = expect_stream_err(
        auth_provider
            .stream(sample_request(), CancelSource::new().token())
            .await,
        "HTTP 401 必须返回错误",
    );
    assert_eq!(hits.load(Ordering::SeqCst), 1, "HTTP 401 不得重试");
    match &err_401 {
        CoreError::Provider {
            code,
            retryable,
            status_code,
            ..
        } => {
            assert_eq!(code.as_deref(), Some("authentication_error"));
            assert!(!retryable);
            assert_eq!(*status_code, Some(401));
        }
        other => panic!("预期 CoreError::Provider(401)，实际：{other:?}"),
    }
    let display_text = format!("{err_401}");
    let debug_text = format!("{err_401:?}");
    assert!(
        !display_text.contains(secret_probe),
        "Display 泄露了密钥：{display_text}"
    );
    assert!(
        !debug_text.contains(secret_probe),
        "Debug 泄露了密钥：{debug_text}"
    );
    assert!(
        !display_text.contains("leak-probe"),
        "Display 包含密钥片段：{display_text}"
    );

    server.await.expect("mock server 失败");
}

#[tokio::test]
async fn bearer_non_sk_token_echoed_in_401_standard_and_nonstandard_json_is_redacted() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let gateway_secret = "gw-token-custom-alpha-42";
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        let bodies = [
            format!(
                r#"{{"type":"error","error":{{"type":"authentication_error","message":"invalid token: {gateway_secret}"}}}}"#
            ),
            format!(
                r#"{{"detail":"bad auth","x-api-key":"{gateway_secret}","hint":"Bearer \"{gateway_secret}\""}}"#
            ),
        ];
        for body in bodies {
            let (mut socket, _) = listener.accept().await.expect("accept 失败");
            let _ = read_http_request(&mut socket).await;
            hits_srv.fetch_add(1, Ordering::SeqCst);
            let resp = format!(
                "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            socket
                .write_all(resp.as_bytes())
                .await
                .expect("写 401 失败");
        }
    });

    let provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr}"),
            credential_key: "gateway".into(),
            auth_mode: AuthMode::Bearer,
            max_retries: 2,
            ..AnthropicConfig::default()
        },
        MemoryCredentials::with_key("gateway", gateway_secret),
        no_proxy_client(),
    );

    for _ in 0..2 {
        let err = expect_stream_err(
            provider
                .stream(sample_request(), CancelSource::new().token())
                .await,
            "Bearer 401 必须返回错误",
        );
        assert!(matches!(
            err,
            CoreError::Provider {
                retryable: false,
                status_code: Some(401),
                ..
            }
        ));
        let display_text = format!("{err}");
        let debug_text = format!("{err:?}");
        assert!(
            !display_text.contains(gateway_secret),
            "Display 泄露了 Bearer 网关密钥：{display_text}"
        );
        assert!(
            !debug_text.contains(gateway_secret),
            "Debug 泄露了 Bearer 网关密钥：{debug_text}"
        );
    }

    assert_eq!(hits.load(Ordering::SeqCst), 2, "每次 401 均不得触发重试");
    server.await.expect("mock server 失败");
}

#[tokio::test]
async fn mid_stream_truncated_content_length_triggers_transport_error_without_retry() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept 失败");
        let _ = read_http_request(&mut socket).await;
        hits_srv.fetch_add(1, Ordering::SeqCst);
        // 声明 Content-Length: 4096 却仅发送不足长度的半截响应后断开，触发 reqwest bytes_stream 读错分支。
        let partial_body = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_cl\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":10,\"output_tokens\":1}}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"半截传输\"}}\n\n",
        );
        let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 4096\r\nConnection: close\r\n\r\n";
        socket
            .write_all(head.as_bytes())
            .await
            .expect("写响应头失败");
        socket
            .write_all(partial_body.as_bytes())
            .await
            .expect("写半截响应体失败");
        socket.flush().await.expect("flush 失败");
        drop(socket);
    });

    let provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr}"),
            max_retries: 2,
            ..AnthropicConfig::default()
        },
        MemoryCredentials::with_key("anthropic", "sk-ant-trunc-cl"),
        no_proxy_client(),
    );

    let mut stream = provider
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("首包建连应成功");
    let mut saw_error = None;
    while let Some(item) = next_event(&mut stream).await {
        if let Err(err) = item {
            saw_error = Some(err);
            break;
        }
    }
    let err = saw_error.expect("Content-Length 截断必须触发流内传输错误");
    assert!(matches!(
        err,
        CoreError::Provider {
            code: Some(ref c),
            retryable: true,
            ..
        } if c == "transport_error"
    ));
    assert_eq!(hits.load(Ordering::SeqCst), 1, "首包后传输读错不得静默重试");
    server.await.expect("mock server 失败");
}

#[test]
fn anthropic_src_contains_no_legacy_budget_tokens() {
    let src_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for entry in std::fs::read_dir(&src_dir).expect("读取 provider-anthropic/src 失败") {
        let path = entry.expect("读取目录项失败").path();
        if path.extension().and_then(|s| s.to_str()) != Some("rs") {
            continue;
        }
        let content = std::fs::read_to_string(&path).expect("读取源码失败");
        assert!(
            !content.contains("budget_tokens"),
            "{} 不得再出现已废弃的 budget_tokens",
            path.display()
        );
    }
}

#[tokio::test]
async fn unsupported_effort_http_400_returns_provider_error_without_retry() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept 失败");
        let req = read_http_request(&mut socket).await;
        hits_srv.fetch_add(1, Ordering::SeqCst);
        let body: serde_json::Value = serde_json::from_str(&req.body).expect("请求体应为合法 JSON");
        assert_eq!(body["output_config"]["effort"], "xhigh");
        assert_eq!(body["thinking"]["type"], "adaptive");
        let err_json = r#"{"type":"error","error":{"type":"invalid_request_error","message":"This model does not support effort level xhigh"}}"#;
        let resp = format!(
            "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            err_json.len(),
            err_json
        );
        socket.write_all(resp.as_bytes()).await.expect("写响应失败");
        socket.flush().await.expect("flush 失败");
    });

    let provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr}"),
            max_retries: 2,
            ..AnthropicConfig::default()
        },
        MemoryCredentials::with_key("anthropic", "sk-ant-effort-400"),
        no_proxy_client(),
    );

    let mut req = sample_request();
    req.reasoning = Some(agent_core::ReasoningConfig {
        effort: agent_core::ReasoningEffort::XHigh,
    });
    let err = match provider.stream(req, CancelSource::new().token()).await {
        Ok(_) => panic!("上游 400 必须返回 Provider 错误"),
        Err(err) => err,
    };
    match err {
        CoreError::Provider {
            code,
            message,
            retryable,
            status_code,
        } => {
            assert_eq!(status_code, Some(400));
            assert!(!retryable);
            assert_eq!(code.as_deref(), Some("invalid_request_error"));
            assert!(
                message.contains("does not support effort level xhigh"),
                "应保留上游拒绝说明：{message}"
            );
        }
        other => panic!("预期 Provider 错误，实际：{other:?}"),
    }
    assert_eq!(hits.load(Ordering::SeqCst), 1, "上游 400 不得自动降档重试");
    server.await.expect("mock server 失败");
}

#[tokio::test]
async fn blank_base_url_fails_fast_without_reading_credentials() {
    let creds = MemoryCredentials::with_key("anthropic", "sk-ant-unused");
    let provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: "   ".into(),
            ..AnthropicConfig::default()
        },
        Arc::clone(&creds) as Arc<dyn CredentialStore>,
        no_proxy_client(),
    );

    let err = expect_stream_err(
        provider
            .stream(sample_request(), CancelSource::new().token())
            .await,
        "空白 base_url 必须快速返回 InvalidInput",
    );
    assert!(matches!(err, CoreError::InvalidInput { .. }));
    assert_eq!(creds.read_count(), 0, "空白 base_url 不得触发凭据读取");
}

#[tokio::test]
async fn http_501_and_505_do_not_retry_and_error_redaction_preserves_chinese_and_scrubs_dotted_sk()
{
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let cases = [
        (
            501u16,
            "Not Implemented",
            r#"{"type":"error","error":{"type":"not_implemented","message":"拒绝 Bearer tok_88失败原因 与 sk-proj.secret123"}}"#,
        ),
        (
            505u16,
            "HTTP Version Not Supported",
            r#"{"type":"error","error":{"type":"version_not_supported","message":"unsupported http version"}}"#,
        ),
    ];

    let server = tokio::spawn(async move {
        for (status, reason, body) in cases {
            let (mut socket, _) = listener.accept().await.expect("accept 失败");
            let _ = read_http_request(&mut socket).await;
            hits_srv.fetch_add(1, Ordering::SeqCst);
            let resp = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            socket
                .write_all(resp.as_bytes())
                .await
                .expect("写 501/505 失败");
        }
    });

    let provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr}"),
            max_retries: 2,
            initial_backoff: Duration::from_millis(5),
            max_backoff: Duration::from_millis(10),
            ..AnthropicConfig::default()
        },
        MemoryCredentials::with_key("anthropic", "sk-ant-501-test"),
        no_proxy_client(),
    );

    let err_501 = expect_stream_err(
        provider
            .stream(sample_request(), CancelSource::new().token())
            .await,
        "HTTP 501 必须立即报错",
    );
    assert_eq!(hits.load(Ordering::SeqCst), 1, "HTTP 501 不得重试");
    match err_501 {
        CoreError::Provider {
            code,
            message,
            retryable,
            status_code,
        } => {
            assert_eq!(code.as_deref(), Some("not_implemented"));
            assert!(!retryable);
            assert_eq!(status_code, Some(501));
            assert!(!message.contains("tok_88"));
            assert!(!message.contains("sk-proj.secret123"));
            assert!(message.contains("失败原因"));
            assert!(message.contains("[REDACTED]"));
        }
        other => panic!("预期 CoreError::Provider(501)，实际：{other:?}"),
    }

    let err_505 = expect_stream_err(
        provider
            .stream(sample_request(), CancelSource::new().token())
            .await,
        "HTTP 505 必须立即报错",
    );
    assert_eq!(hits.load(Ordering::SeqCst), 2, "HTTP 505 不得重试");
    assert!(matches!(
        err_505,
        CoreError::Provider {
            retryable: false,
            status_code: Some(505),
            ..
        }
    ));

    server.await.expect("mock server 失败");
}

#[tokio::test]
async fn post_200_sse_error_and_transport_error_redact_api_key_and_bearer_secrets() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let api_key_secret = "gw-anthropic-apikey-opaque-77";
    let bearer_secret = "gw-anthropic-bearer-opaque-88";

    let server = tokio::spawn(async move {
        // 1. ApiKey 模式：200 OK 后 SSE error 事件回显无前缀 x-api-key
        let sse1 = format!(
            "event: error\ndata: {{\"type\":\"error\",\"error\":{{\"type\":\"authentication_error\",\"message\":\"bad x-api-key value {api_key_secret}\"}}}}\n\n"
        );
        // 2. Bearer 模式：200 OK 后 SSE error 事件回显无前缀 bearer 密钥
        let sse2 = format!(
            "event: error\ndata: {{\"type\":\"error\",\"error\":{{\"type\":\"authentication_error\",\"message\":\"bad gateway key {bearer_secret}\"}}}}\n\n"
        );
        for body in [sse1, sse2] {
            let (mut socket, _) = listener.accept().await.expect("accept 失败");
            let _ = read_http_request(&mut socket).await;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            socket
                .write_all(resp.as_bytes())
                .await
                .expect("写 SSE 失败");
        }

        // 3. ApiKey 模式：200 OK 后 Content-Length 截断触发底层传输错误（URL 路径内含活跃密钥）
        let (mut socket, _) = listener.accept().await.expect("accept 失败");
        let _ = read_http_request(&mut socket).await;
        let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 4096\r\nConnection: close\r\n\r\n";
        let partial = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m_s\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n";
        socket.write_all(head.as_bytes()).await.expect("写头失败");
        socket
            .write_all(partial.as_bytes())
            .await
            .expect("写半截体失败");
        socket.flush().await.expect("flush 失败");
        drop(socket);
    });

    // 场景 1：ApiKey (x-api-key) 200 OK 后 SSE 错误擦除
    let api_key_provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr}"),
            credential_key: "gw-api".into(),
            auth_mode: AuthMode::ApiKey,
            ..AnthropicConfig::default()
        },
        MemoryCredentials::with_key("gw-api", api_key_secret),
        no_proxy_client(),
    );
    let mut s1 = api_key_provider
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("建连应成功");
    let mut err1 = None;
    while let Some(item) = next_event(&mut s1).await {
        if let Err(err) = item {
            err1 = Some(err);
            break;
        }
    }
    let err1 = err1.expect("必须产出流内错误");
    assert!(!format!("{err1}").contains(api_key_secret));
    assert!(!format!("{err1:?}").contains(api_key_secret));
    assert!(format!("{err1}").contains("[REDACTED]"));

    // 场景 2：Bearer (Authorization) 200 OK 后 SSE 错误擦除
    let bearer_provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr}"),
            credential_key: "gw-bearer".into(),
            auth_mode: AuthMode::Bearer,
            ..AnthropicConfig::default()
        },
        MemoryCredentials::with_key("gw-bearer", bearer_secret),
        no_proxy_client(),
    );
    let mut s2 = bearer_provider
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("建连应成功");
    let mut err2 = None;
    while let Some(item) = next_event(&mut s2).await {
        if let Err(err) = item {
            err2 = Some(err);
            break;
        }
    }
    let err2 = err2.expect("必须产出流内错误");
    assert!(!format!("{err2}").contains(bearer_secret));
    assert!(!format!("{err2:?}").contains(bearer_secret));
    assert!(format!("{err2}").contains("[REDACTED]"));

    // 场景 3：ApiKey (x-api-key) 200 OK 后传输错误不泄露活跃密钥
    let transport_provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr}/gw/{api_key_secret}"),
            credential_key: "gw-api".into(),
            auth_mode: AuthMode::ApiKey,
            ..AnthropicConfig::default()
        },
        MemoryCredentials::with_key("gw-api", api_key_secret),
        no_proxy_client(),
    );
    let mut s3 = transport_provider
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("建连应成功");
    let mut err3 = None;
    while let Some(item) = next_event(&mut s3).await {
        if let Err(err) = item {
            err3 = Some(err);
            break;
        }
    }
    let err3 = err3.expect("截断 Content-Length 必须产出传输错误");
    assert!(matches!(
        err3,
        CoreError::Provider {
            code: Some(ref c),
            retryable: true,
            ..
        } if c == "transport_error"
    ));
    assert!(!format!("{err3}").contains(api_key_secret));
    assert!(!format!("{err3:?}").contains(api_key_secret));

    server.await.expect("mock server 失败");
}

#[tokio::test]
async fn http_context_overflow_including_wrapped_500_fails_immediately_without_retry() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept 失败");
        let _ = read_http_request(&mut socket).await;
        hits_srv.fetch_add(1, Ordering::SeqCst);
        let body = r#"{"type":"error","error":{"type":"api_error","message":"prompt is too long: 213462 tokens > 200000 maximum"}}"#;
        let resp = format!(
            "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        socket
            .write_all(resp.as_bytes())
            .await
            .expect("写 500 失败");
    });

    let provider = AnthropicProvider::with_client(
        AnthropicConfig {
            base_url: format!("http://{addr}"),
            max_retries: 3,
            ..AnthropicConfig::default()
        },
        MemoryCredentials::with_key("anthropic", "sk-ant-500-overflow"),
        no_proxy_client(),
    );

    let err = expect_stream_err(
        provider
            .stream(sample_request(), CancelSource::new().token())
            .await,
        "HTTP 500 超窗必须立即报错",
    );
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "超窗归一化为 retryable=false 后不得重试 HTTP 500"
    );
    assert!(matches!(
        err,
        CoreError::Provider {
            code: Some(ref c),
            retryable: false,
            status_code: Some(500),
            ..
        } if c == "context_length_exceeded"
    ));
    server.await.expect("mock server 失败");
}
