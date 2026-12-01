//! 本地 mock HTTP server 集成测试（`tokio::net::TcpListener`），不发起任何外网请求。

use std::collections::HashMap;
use std::future::poll_fn;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use agent_core::{
    AgentRuntime, BoxFuture, CancelSource, CancelToken, ContentBlock, CoreError, CredentialStore,
    Message, ModelProvider, ModelRequest, ModelStream, ModelStreamEvent, ProtocolKind,
    ReasoningConfig, ReasoningEffort, ReasoningOpaque, ResponseAccumulator, Role, RunOutcome,
    SecretString, StopReason, StreamBlockDelta, Tool, ToolCallContext, ToolDefinition, ToolOutput,
    ToolResultContent, TurnRequest,
};
use provider_openai_responses::{OpenAiResponsesConfig, OpenAiResponsesProvider};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, Notify};

const MAIN_FIXTURE: &str = include_str!("fixtures/reasoning_tool_call_stream.sse");
const TEXT_FIXTURE: &str = include_str!("fixtures/text_completed.sse");

struct MemoryCredentials {
    entries: Mutex<HashMap<String, SecretString>>,
}

impl MemoryCredentials {
    fn with_key(key: &str, secret: &str) -> Arc<Self> {
        let mut map = HashMap::new();
        map.insert(key.to_owned(), SecretString::new(secret));
        Arc::new(Self {
            entries: Mutex::new(map),
        })
    }

    fn empty() -> Arc<Self> {
        Arc::new(Self {
            entries: Mutex::new(HashMap::new()),
        })
    }
}

impl CredentialStore for MemoryCredentials {
    fn get_secret<'a>(
        &'a self,
        key: &'a str,
    ) -> BoxFuture<'a, Result<Option<SecretString>, CoreError>> {
        Box::pin(async move { Ok(self.entries.lock().await.get(key).cloned()) })
    }

    fn set_secret<'a>(
        &'a self,
        key: &'a str,
        secret: SecretString,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            self.entries.lock().await.insert(key.to_owned(), secret);
            Ok(())
        })
    }

    fn delete_secret<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            self.entries.lock().await.remove(key);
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

impl RecordedRequest {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).expect("请求体应为 JSON")
    }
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

async fn write_sse_response(socket: &mut TcpStream, body: &str) {
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    socket.write_all(resp.as_bytes()).await.expect("写响应失败");
}

async fn write_json_error(socket: &mut TcpStream, status_line: &str, extra: &str, body: &str) {
    let resp = format!(
        "HTTP/1.1 {status_line}\r\n{extra}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    socket
        .write_all(resp.as_bytes())
        .await
        .expect("写错误响应失败");
}

fn no_proxy_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("构造测试用 reqwest::Client 失败")
}

fn provider_at(
    addr: std::net::SocketAddr,
    secret: &str,
    tweak: impl FnOnce(&mut OpenAiResponsesConfig),
) -> OpenAiResponsesProvider {
    let mut config = OpenAiResponsesConfig {
        base_url: format!("http://{addr}"),
        ..OpenAiResponsesConfig::default()
    };
    tweak(&mut config);
    OpenAiResponsesProvider::with_client(
        config,
        MemoryCredentials::with_key("openai", secret),
        no_proxy_client(),
    )
}

async fn next_event(stream: &mut ModelStream) -> Option<Result<ModelStreamEvent, CoreError>> {
    poll_fn(|cx| stream.as_mut().poll_next(cx)).await
}

async fn collect_response(stream: &mut ModelStream) -> agent_core::ModelResponse {
    let mut acc = ResponseAccumulator::new();
    while let Some(item) = next_event(stream).await {
        acc.push(&item.expect("合法流事件不应出错"))
            .expect("ResponseAccumulator 推入失败");
    }
    acc.finish().expect("ResponseAccumulator 收敛失败")
}

fn expect_stream_err(res: Result<ModelStream, CoreError>, msg: &str) -> CoreError {
    match res {
        Ok(_) => panic!("{msg}"),
        Err(err) => err,
    }
}

async fn first_stream_err(stream: &mut ModelStream) -> CoreError {
    while let Some(item) = next_event(stream).await {
        if let Err(err) = item {
            return err;
        }
    }
    panic!("流结束前未返回错误");
}

fn sample_request() -> ModelRequest {
    ModelRequest {
        model: "gpt-5-2025-08-07".into(),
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
                        protocol: ProtocolKind::AnthropicMessages,
                        payload: "sig_foreign".into(),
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
        reasoning: Some(ReasoningConfig {
            effort: Some(ReasoningEffort::Low),
            budget_tokens: None,
        }),
    }
}

#[tokio::test]
async fn stream_happy_path_verifies_wire_request_and_chunked_crlf_utf8_sse() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let recorded = Arc::new(Mutex::new(Vec::<RecordedRequest>::new()));
    let recorded_srv = Arc::clone(&recorded);

    let server = tokio::spawn(async move {
        for idx in 0..2 {
            let (mut socket, _) = listener.accept().await.expect("accept 失败");
            recorded_srv
                .lock()
                .await
                .push(read_http_request(&mut socket).await);
            let head =
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
            socket.write_all(head.as_bytes()).await.expect("写头失败");
            // 首次以 \r\n 换行并按 7 字节小片写出，必然把 3 字节中文切到不同 TCP 分片。
            let payload = if idx == 0 {
                MAIN_FIXTURE.replace('\n', "\r\n").into_bytes()
            } else {
                TEXT_FIXTURE.as_bytes().to_vec()
            };
            for chunk in payload.chunks(7) {
                socket.write_all(chunk).await.expect("写 SSE 分片失败");
                socket.flush().await.expect("flush 失败");
            }
            socket.shutdown().await.expect("关闭写半边失败");
        }
    });

    // 1. 默认无状态模式 + extra_headers + 尾部斜杠 base_url。
    let provider = provider_at(addr, "sk-proj-test-key-001", |c| {
        c.base_url.push('/');
        c.extra_headers = vec![("OpenAI-Project".into(), "proj_local".into())];
    });
    assert_eq!(provider.id(), "openai-responses");
    assert_eq!(provider.protocol(), ProtocolKind::OpenAiResponses);
    let mut stream = provider
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("流式建连应成功");
    let response = collect_response(&mut stream).await;
    assert_eq!(response.stop_reason, StopReason::ToolUse);
    assert_eq!(response.usage.input_tokens, 2048);
    assert_eq!(response.usage.output_tokens, 412);
    assert_eq!(response.usage.cache_read_tokens, Some(1536));
    assert_eq!(response.usage.reasoning_tokens, Some(256));
    assert_eq!(response.usage.total_tokens, Some(2460));
    let json_text = serde_json::to_string(&response).expect("序列化失败");
    assert!(!json_text.contains('\u{FFFD}'));
    assert!(json_text.contains("配置/设置.json"));

    // 2. 显式有状态模式透传 store 与 previous_response_id。
    let stateful = provider_at(addr, "sk-proj-test-key-002", |c| {
        c.store = Some(true);
        c.previous_response_id = Some("resp_prev_42".into());
    });
    let mut stream2 = stateful
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("有状态模式建连应成功");
    assert_eq!(
        collect_response(&mut stream2).await.stop_reason,
        StopReason::EndTurn
    );

    server.await.expect("mock server 任务异常");

    let reqs = recorded.lock().await;
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].request_line, "POST /v1/responses HTTP/1.1");
    assert_eq!(
        reqs[0].headers.get("authorization").map(String::as_str),
        Some("Bearer sk-proj-test-key-001")
    );
    assert_eq!(
        reqs[0].headers.get("openai-project").map(String::as_str),
        Some("proj_local")
    );
    assert_eq!(
        reqs[0].headers.get("accept").map(String::as_str),
        Some("text/event-stream")
    );
    let body0 = reqs[0].json();
    assert_eq!(
        body0,
        json!({
            "model": "gpt-5-2025-08-07",
            "stream": true,
            "store": false,
            "instructions": "你是桌面开发助手",
            "input": [
                { "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "请检查工作区配置" }] },
                { "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "顺便输出中文摘要" }] }
            ],
            "reasoning": { "effort": "low", "summary": "auto" },
            "include": ["reasoning.encrypted_content"]
        }),
        "异协议推理被丢弃后空 Assistant 消息应静默跳过"
    );

    let body1 = reqs[1].json();
    assert_eq!(body1["store"], true);
    assert_eq!(body1["previous_response_id"], "resp_prev_42");
}

#[tokio::test]
async fn integrates_with_agent_runtime_and_echoes_reasoning_and_tool_outputs() {
    struct FsTool {
        name: &'static str,
    }
    impl Tool for FsTool {
        fn definition(&self) -> ToolDefinition {
            ToolDefinition {
                name: self.name.into(),
                description: "本地文件工具".into(),
                input_schema: json!({ "type": "object" }),
                strict: None,
            }
        }

        fn execute(
            &self,
            call: ToolCallContext,
            _cancel: CancelToken,
        ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
            Box::pin(async move {
                let text = match call.arguments.get("path").and_then(Value::as_str) {
                    Some(path) => format!("已读取 {path}"),
                    None => "src/ docs/".to_owned(),
                };
                Ok(ToolOutput {
                    content: vec![ToolResultContent::Text(text)],
                    is_error: false,
                })
            })
        }
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let recorded = Arc::new(Mutex::new(Vec::<RecordedRequest>::new()));
    let recorded_srv = Arc::clone(&recorded);
    let server = tokio::spawn(async move {
        for body in [MAIN_FIXTURE, TEXT_FIXTURE] {
            let (mut socket, _) = listener.accept().await.expect("accept 失败");
            recorded_srv
                .lock()
                .await
                .push(read_http_request(&mut socket).await);
            write_sse_response(&mut socket, body).await;
        }
    });

    let provider = Arc::new(provider_at(addr, "sk-proj-runtime-test", |_| {}));
    let runtime = AgentRuntime::new(provider).with_tools(vec![
        Arc::new(FsTool { name: "read_file" }),
        Arc::new(FsTool {
            name: "list_workspace",
        }),
    ]);
    let mut turn = TurnRequest::new(
        "sess_rt",
        "gpt-5-2025-08-07",
        vec![Message {
            role: Role::User,
            content: vec![ContentBlock::Text {
                text: "检查配置并列出工作区".into(),
            }],
        }],
    );
    turn.reasoning = Some(ReasoningConfig {
        effort: Some(ReasoningEffort::Medium),
        budget_tokens: None,
    });
    let result = runtime
        .run_turn(turn, CancelSource::new().token())
        .await
        .expect("AgentRuntime 驱动 Responses 适配器应成功");

    assert_eq!(result.outcome, RunOutcome::Completed);
    assert_eq!(result.steps_completed, 2);
    assert_eq!(result.usage.input_tokens, 2048 + 120);
    assert_eq!(result.usage.output_tokens, 412 + 8);
    server.await.expect("mock server 失败");

    let reqs = recorded.lock().await;
    assert_eq!(reqs.len(), 2);
    let second = reqs[1].json();
    let input = second["input"].as_array().expect("input 应为数组");
    let non_user: Vec<&Value> = input
        .iter()
        .filter(|item| !(item["type"] == "message" && item["role"] == "user"))
        .collect();
    assert_eq!(
        non_user,
        vec![
            &json!({
                "type": "reasoning",
                "id": "rs_01summary",
                "summary": [{ "type": "summary_text", "text": "先读取工作区配置，再列出目录。\n\n注意编码边界。" }],
                "encrypted_content": "gAAAAABpEncSummary01=="
            }),
            &json!({
                "type": "reasoning",
                "id": "rs_02opaque",
                "summary": [],
                "encrypted_content": "gAAAAABpEncOpaque02=="
            }),
            &json!({
                "type": "message",
                "role": "assistant",
                "content": [{ "type": "output_text", "text": "我先读取配置/设置.json。" }]
            }),
            &json!({
                "type": "function_call",
                "call_id": "call_read_01",
                "name": "read_file",
                "arguments": "{\"path\":\"配置/设置.json\"}"
            }),
            &json!({
                "type": "function_call",
                "call_id": "call_list_02",
                "name": "list_workspace",
                "arguments": "{}"
            }),
            &json!({ "type": "function_call_output", "call_id": "call_read_01", "output": "已读取 配置/设置.json" }),
            &json!({ "type": "function_call_output", "call_id": "call_list_02", "output": "src/ docs/" }),
        ]
    );
    assert_eq!(second["store"], false);
    assert_eq!(second["include"], json!(["reasoning.encrypted_content"]));
    let tool_names: Vec<&str> = second["tools"]
        .as_array()
        .expect("tools 应为数组")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(tool_names, vec!["read_file", "list_workspace"]);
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
                write_json_error(
                    &mut socket,
                    "429 Too Many Requests",
                    "Retry-After: 0\r\n",
                    r#"{"error":{"message":"Rate limit reached","type":"requests","code":"rate_limit_exceeded"}}"#,
                )
                .await;
            } else {
                write_sse_response(&mut socket, TEXT_FIXTURE).await;
            }
        }
    });

    let provider = provider_at(addr, "sk-proj-retry-test", |c| c.max_retries = 2);
    let mut stream = provider
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("429 重试后二次 200 应成功");
    assert_eq!(
        collect_response(&mut stream).await.stop_reason,
        StopReason::EndTurn
    );
    assert_eq!(hits.load(Ordering::SeqCst), 2);
    server.await.expect("mock server 失败");
}

#[tokio::test]
async fn honors_retry_after_header_over_short_exponential_backoff() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let arrivals = Arc::new(Mutex::new(Vec::<Instant>::new()));
    let arrivals_srv = Arc::clone(&arrivals);

    let server = tokio::spawn(async move {
        for attempt in 0..2 {
            let (mut socket, _) = listener.accept().await.expect("accept 失败");
            let _ = read_http_request(&mut socket).await;
            arrivals_srv.lock().await.push(Instant::now());
            if attempt == 0 {
                write_json_error(
                    &mut socket,
                    "429 Too Many Requests",
                    "Retry-After: 1\r\n",
                    r#"{"error":{"message":"slow down","type":"requests","code":"rate_limit_exceeded"}}"#,
                )
                .await;
            } else {
                write_sse_response(&mut socket, TEXT_FIXTURE).await;
            }
        }
    });

    // 指数退避只有 5～10ms；若忽略 Retry-After，第二次请求会在 1s 之前到达。
    let provider = provider_at(addr, "sk-proj-retry-after", |c| {
        c.max_retries = 2;
        c.initial_backoff = Duration::from_millis(5);
        c.max_backoff = Duration::from_millis(10);
    });
    let mut stream = provider
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("Retry-After 等待后重试应成功");
    assert_eq!(
        collect_response(&mut stream).await.stop_reason,
        StopReason::EndTurn
    );
    server.await.expect("mock server 失败");

    let times = arrivals.lock().await;
    assert_eq!(times.len(), 2);
    let gap = times[1].duration_since(times[0]);
    assert!(
        gap >= Duration::from_millis(900),
        "未遵守 Retry-After: 1，两次请求间隔仅 {gap:?}"
    );
    assert!(
        gap < Duration::from_secs(3),
        "Retry-After 等待过长：{gap:?}"
    );
}

#[tokio::test]
async fn connection_closed_after_request_sent_is_not_replayed() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        // 收完整请求体后不回响应头直接断开；上游可能已开始生成，重发会重复计费。
        let (mut socket, _) = listener.accept().await.expect("accept 失败");
        let _ = read_http_request(&mut socket).await;
        hits_srv.fetch_add(1, Ordering::SeqCst);
        drop(socket);
        if let Ok(Ok((mut socket, _))) =
            tokio::time::timeout(Duration::from_millis(300), listener.accept()).await
        {
            let _ = read_http_request(&mut socket).await;
            hits_srv.fetch_add(1, Ordering::SeqCst);
            write_sse_response(&mut socket, TEXT_FIXTURE).await;
        }
    });

    let provider = provider_at(addr, "sk-proj-no-replay", |c| {
        c.max_retries = 2;
        c.initial_backoff = Duration::from_millis(5);
        c.max_backoff = Duration::from_millis(10);
    });
    let err = expect_stream_err(
        provider
            .stream(sample_request(), CancelSource::new().token())
            .await,
        "请求已发出后断连必须报错而非重发",
    );
    assert!(matches!(
        err,
        CoreError::Provider { code: Some(ref c), .. } if c == "transport_error"
    ));
    server.await.expect("mock server 失败");
    assert_eq!(hits.load(Ordering::SeqCst), 1, "已发出的 POST 不得重发");
}

#[tokio::test]
async fn stops_retrying_after_max_retries_on_persistent_429_and_503() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        let statuses = [
            ("429 Too Many Requests", "rate_limit_exceeded"),
            ("503 Service Unavailable", "server_error"),
            ("503 Service Unavailable", "server_error"),
        ];
        for (status, code) in statuses {
            let (mut socket, _) = listener.accept().await.expect("accept 失败");
            let _ = read_http_request(&mut socket).await;
            hits_srv.fetch_add(1, Ordering::SeqCst);
            let body =
                format!(r#"{{"error":{{"message":"busy","type":"server","code":"{code}"}}}}"#);
            write_json_error(&mut socket, status, "", &body).await;
        }
    });

    // 无 Retry-After 时走指数退避（5ms 起步、20ms 封顶）。
    let provider = provider_at(addr, "sk-proj-exhaust-test", |c| {
        c.max_retries = 2;
        c.initial_backoff = Duration::from_millis(5);
        c.max_backoff = Duration::from_millis(20);
    });
    let err = expect_stream_err(
        provider
            .stream(sample_request(), CancelSource::new().token())
            .await,
        "超过最大重试次数必须报错",
    );
    assert_eq!(hits.load(Ordering::SeqCst), 3);
    assert!(matches!(
        err,
        CoreError::Provider { code: Some(ref c), retryable: true, status_code: Some(503), .. }
            if c == "server_error"
    ));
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
        write_json_error(
            &mut socket,
            "400 Bad Request",
            "",
            r#"{"error":{"message":"Unknown parameter: 'stop'.","type":"invalid_request_error","param":"stop","code":"unknown_parameter"}}"#,
        )
        .await;
    });

    let provider = provider_at(addr, "sk-proj-400-test", |c| c.max_retries = 3);
    let err = expect_stream_err(
        provider
            .stream(sample_request(), CancelSource::new().token())
            .await,
        "HTTP 400 必须失败",
    );
    assert_eq!(hits.load(Ordering::SeqCst), 1, "HTTP 400 不得重试");
    assert!(matches!(
        err,
        CoreError::Provider { code: Some(ref c), retryable: false, status_code: Some(400), .. }
            if c == "unknown_parameter"
    ));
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

    let provider = provider_at(addr, "sk-proj-precancel", |_| {});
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
        write_json_error(
            &mut socket,
            "429 Too Many Requests",
            "Retry-After: 30\r\n",
            r#"{"error":{"message":"wait 30s","type":"requests","code":"rate_limit_exceeded"}}"#,
        )
        .await;
        socket.flush().await.expect("flush 失败");
        sent_429_srv.notify_one();
    });

    let provider = Arc::new(provider_at(addr, "sk-proj-backoff-cancel", |c| {
        c.max_retries = 2;
    }));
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
        "退避取消耗时过长：{elapsed:?}"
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
        let partial = concat!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            "event: response.created\n",
            "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_hang\",\"model\":\"gpt-5\"}}\n\n",
            "event: response.output_item.added\n",
            "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"msg_h\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[]}}\n\n",
            "event: response.output_text.delta\n",
            "data: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"content_index\":0,\"delta\":\"首块已送达\"}\n\n",
        );
        socket
            .write_all(partial.as_bytes())
            .await
            .expect("写首块失败");
        socket.flush().await.expect("flush 失败");
        // 挂起保持连接，直到客户端取消后释放连接（读到 EOF 或连接复位）。
        let mut sink = [0u8; 16];
        let _ = socket.read(&mut sink).await;
        disconnected_srv.notify_one();
    });

    let provider = provider_at(addr, "sk-proj-hang-cancel", |_| {});
    let source = CancelSource::new();
    let mut stream = provider
        .stream(sample_request(), source.token())
        .await
        .expect("建连应成功");

    let mut saw_first_text = false;
    while let Some(item) = next_event(&mut stream).await {
        if matches!(
            item.expect("首块不应出错"),
            ModelStreamEvent::BlockDelta { delta: StreamBlockDelta::Text(ref t), .. } if t == "首块已送达"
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
async fn mid_stream_disconnect_returns_retryable_error_without_silent_retry() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        // 第一次：Connection: close 无长度，半截后正常关闭（EOF 前无终止事件）；
        // 第二次：声明 Content-Length 4096 但提前断开（传输层读错）。
        let partial_body = concat!(
            "event: response.created\n",
            "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_drop\",\"model\":\"gpt-5\"}}\n\n",
            "event: response.output_text.delta\n",
            "data: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"content_index\":0,\"delta\":\"半截\"}\n\n",
        );
        for head in [
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 4096\r\nConnection: close\r\n\r\n",
        ] {
            let (mut socket, _) = listener.accept().await.expect("accept 失败");
            let _ = read_http_request(&mut socket).await;
            hits_srv.fetch_add(1, Ordering::SeqCst);
            socket.write_all(head.as_bytes()).await.expect("写头失败");
            socket
                .write_all(partial_body.as_bytes())
                .await
                .expect("写半截响应失败");
            socket.flush().await.expect("flush 失败");
            drop(socket);
        }
    });

    let provider = provider_at(addr, "sk-proj-disconnect", |c| c.max_retries = 2);
    let mut eof_stream = provider
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("首包建连应成功");
    assert!(matches!(
        first_stream_err(&mut eof_stream).await,
        CoreError::Provider { code: Some(ref c), retryable: true, .. } if c == "stream_disconnected"
    ));
    assert_eq!(hits.load(Ordering::SeqCst), 1, "首包后断流不得静默重试");

    let mut cut_stream = provider
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("首包建连应成功");
    assert!(matches!(
        first_stream_err(&mut cut_stream).await,
        CoreError::Provider { code: Some(ref c), retryable: true, .. } if c == "transport_error"
    ));
    assert_eq!(hits.load(Ordering::SeqCst), 2, "传输读错不得静默重试");
    server.await.expect("mock server 失败");
}

#[tokio::test]
async fn missing_credential_401_and_failed_event_errors_never_leak_secret() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let secret_probe = "gw-leak-probe-987654321";
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        // 1) 401 响应体回显完整密钥；2) 200 后 response.failed 回显密钥。
        let (mut socket, _) = listener.accept().await.expect("accept 失败");
        let _ = read_http_request(&mut socket).await;
        hits_srv.fetch_add(1, Ordering::SeqCst);
        let body = format!(
            r#"{{"error":{{"message":"Incorrect API key provided: {secret_probe}.","type":"invalid_request_error","param":null,"code":"invalid_api_key"}}}}"#
        );
        write_json_error(&mut socket, "401 Unauthorized", "", &body).await;

        let (mut socket, _) = listener.accept().await.expect("accept 失败");
        let _ = read_http_request(&mut socket).await;
        hits_srv.fetch_add(1, Ordering::SeqCst);
        let failed = format!(
            "event: response.failed\ndata: {{\"type\":\"response.failed\",\"response\":{{\"id\":\"resp_f\",\"status\":\"failed\",\"error\":{{\"code\":\"invalid_prompt\",\"message\":\"token {secret_probe} rejected\"}}}}}}\n\n"
        );
        write_sse_response(&mut socket, &failed).await;
    });

    // 缺失凭据：零网络请求直接返回 CoreError::Credential。
    let missing = OpenAiResponsesProvider::with_client(
        OpenAiResponsesConfig {
            base_url: format!("http://{addr}"),
            ..OpenAiResponsesConfig::default()
        },
        MemoryCredentials::empty(),
        no_proxy_client(),
    );
    assert!(matches!(
        expect_stream_err(
            missing
                .stream(sample_request(), CancelSource::new().token())
                .await,
            "缺少密钥必须返回错误",
        ),
        CoreError::Credential { .. }
    ));
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    let provider = provider_at(addr, secret_probe, |c| c.max_retries = 2);
    let err_401 = expect_stream_err(
        provider
            .stream(sample_request(), CancelSource::new().token())
            .await,
        "HTTP 401 必须返回错误",
    );
    assert_eq!(hits.load(Ordering::SeqCst), 1, "HTTP 401 不得重试");
    assert!(matches!(
        err_401,
        CoreError::Provider { code: Some(ref c), retryable: false, status_code: Some(401), .. }
            if c == "invalid_api_key"
    ));

    let mut failed_stream = provider
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("200 建连应成功");
    let err_failed = first_stream_err(&mut failed_stream).await;
    assert!(matches!(
        err_failed,
        CoreError::Provider { code: Some(ref c), retryable: false, .. } if c == "invalid_prompt"
    ));

    for err in [&err_401, &err_failed] {
        for text in [format!("{err}"), format!("{err:?}")] {
            assert!(!text.contains(secret_probe), "错误消息泄露密钥：{text}");
        }
    }
    server.await.expect("mock server 失败");
}
