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
use provider_openai_chat::{MaxTokensParam, OpenAiChatConfig, OpenAiChatProvider, SystemRole};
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
        model: "gpt-4o-2024-11-20".into(),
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
        max_tokens: Some(1024),
        temperature: None,
        stop_sequences: vec![],
        reasoning: None,
    }
}

fn minimal_ok_sse() -> &'static str {
    concat!(
        "data: {\"id\":\"chatcmpl-ok\",\"object\":\"chat.completion.chunk\",\"model\":\"gpt-4o\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"重试成功\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"chatcmpl-ok\",\"object\":\"chat.completion.chunk\",\"model\":\"gpt-4o\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: {\"id\":\"chatcmpl-ok\",\"object\":\"chat.completion.chunk\",\"model\":\"gpt-4o\",\"choices\":[],\"usage\":{\"prompt_tokens\":50,\"completion_tokens\":6,\"total_tokens\":56}}\n\n",
        "data: [DONE]\n\n",
    )
}

#[tokio::test]
async fn stream_happy_path_verifies_headers_body_compat_options_and_chunked_utf8_sse() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("绑定本地端口失败");
    let addr = listener.local_addr().expect("读取地址失败");
    let recorded = Arc::new(Mutex::new(Vec::<RecordedRequest>::new()));
    let recorded_srv = Arc::clone(&recorded);

    let server = tokio::spawn(async move {
        let fixture = include_str!("fixtures/reasoning_multi_tool_stream.sse");
        for idx in 0..2 {
            let (mut socket, _) = listener.accept().await.expect("accept 失败");
            let req = read_http_request(&mut socket).await;
            recorded_srv.lock().await.push(req);

            let header =
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
            socket.write_all(header.as_bytes()).await.expect("写头失败");
            socket.flush().await.expect("flush 头失败");

            let payload = if idx == 0 {
                fixture.replace('\n', "\r\n").into_bytes()
            } else {
                minimal_ok_sse().as_bytes().to_vec()
            };
            // 按 7 字节小片写出，必然将 3 字节中文字符切开在不同 TCP 分片。
            for chunk in payload.chunks(7) {
                socket.write_all(chunk).await.expect("写 SSE 分片失败");
                socket.flush().await.expect("flush 分片失败");
            }
            socket.shutdown().await.expect("关闭写半边失败");
        }
    });

    // 1. 默认配置 + extra_headers + 尾部斜杠 base_url
    let provider = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr}/"),
            extra_headers: vec![("X-Gateway-Tenant".into(), "team-alpha".into())],
            ..OpenAiChatConfig::default()
        },
        MemoryCredentials::with_key("openai", "sk-proj-test-key-001"),
        no_proxy_client(),
    );
    assert_eq!(provider.id(), "openai-chat");
    assert_eq!(provider.protocol(), ProtocolKind::OpenAiChatCompletions);

    let mut stream = provider
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("流式建连应成功");
    let mut acc = ResponseAccumulator::new();
    while let Some(item) = next_event(&mut stream).await {
        acc.push(&item.expect("合法流事件不应出错"))
            .expect("ResponseAccumulator 推入失败");
    }
    let response = acc.finish().expect("ResponseAccumulator 收敛失败");
    assert_eq!(response.stop_reason, StopReason::ToolUse);
    assert_eq!(response.usage.input_tokens, 1500);
    assert_eq!(response.usage.output_tokens, 96);
    assert_eq!(response.usage.cache_read_tokens, Some(1000));
    assert_eq!(response.usage.reasoning_tokens, Some(42));
    assert_eq!(response.usage.total_tokens, Some(1596));
    let json_text = serde_json::to_string(&response).expect("序列化失败");
    assert!(!json_text.contains('\u{FFFD}'));
    assert!(json_text.contains("配置/设置.json"));

    // 2. 兼容网关配置：system role + max_tokens 字段 + 关闭 stream_options
    let compat_provider = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            provider_id: "compat-gw".into(),
            base_url: format!("http://{addr}"),
            credential_key: "gateway".into(),
            system_role: SystemRole::System,
            max_tokens_param: MaxTokensParam::MaxTokens,
            include_usage: false,
            ..OpenAiChatConfig::default()
        },
        MemoryCredentials::with_key("gateway", "gw-token-abc"),
        no_proxy_client(),
    );
    let mut compat_stream = compat_provider
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("兼容网关建连应成功");
    let mut acc2 = ResponseAccumulator::new();
    while let Some(item) = next_event(&mut compat_stream).await {
        acc2.push(&item.expect("事件不应报错")).expect("推入失败");
    }
    let resp2 = acc2.finish().expect("收敛失败");
    assert_eq!(resp2.stop_reason, StopReason::EndTurn);
    assert_eq!(resp2.usage.input_tokens, 50);

    server.await.expect("mock server 任务异常");

    let reqs = recorded.lock().await;
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].request_line, "POST /v1/chat/completions HTTP/1.1");
    assert_eq!(
        reqs[0].headers.get("authorization").map(String::as_str),
        Some("Bearer sk-proj-test-key-001")
    );
    assert_eq!(
        reqs[0].headers.get("x-gateway-tenant").map(String::as_str),
        Some("team-alpha")
    );
    let body0: Value = serde_json::from_str(&reqs[0].body).expect("请求体应为 JSON");
    assert_eq!(body0["stream"], true);
    assert_eq!(body0["stream_options"], json!({ "include_usage": true }));
    assert_eq!(body0["max_completion_tokens"], 1024);
    assert_eq!(body0["messages"][0]["role"], "developer");
    // 中间变空的 Assistant 必须跳过 -> developer + user + user = 3 条
    assert_eq!(
        body0["messages"]
            .as_array()
            .expect("messages 应为数组")
            .len(),
        3
    );

    assert_eq!(
        reqs[1].headers.get("authorization").map(String::as_str),
        Some("Bearer gw-token-abc")
    );
    let body1: Value = serde_json::from_str(&reqs[1].body).expect("请求体应为 JSON");
    assert_eq!(body1["messages"][0]["role"], "system");
    assert_eq!(body1["max_tokens"], 1024);
    assert!(body1.get("max_completion_tokens").is_none());
    assert!(body1.get("stream_options").is_none());
}

#[tokio::test]
async fn integrates_with_agent_runtime_for_two_step_tool_use_turn() {
    struct ReadFileTool;
    impl Tool for ReadFileTool {
        fn definition(&self) -> ToolDefinition {
            ToolDefinition {
                name: "read_file".into(),
                description: "读取配置".into(),
                input_schema: json!({"type": "object"}),
                strict: Some(true),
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

    struct GetStatusTool;
    impl Tool for GetStatusTool {
        fn definition(&self) -> ToolDefinition {
            ToolDefinition {
                name: "get_status".into(),
                description: "获取状态".into(),
                input_schema: json!({"type": "object"}),
                strict: None,
            }
        }

        fn execute(
            &self,
            _call: ToolCallContext,
            _cancel: agent_core::CancelToken,
            _progress: agent_core::ToolProgress,
        ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
            Box::pin(async move {
                Ok(ToolOutput {
                    content: vec![ToolResultContent::Text("运行正常".into())],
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
        let step0 = include_str!("fixtures/reasoning_multi_tool_stream.sse");
        let step1 = minimal_ok_sse();
        for body in [step0, step1] {
            let (mut socket, _) = listener.accept().await.expect("accept 失败");
            let req = read_http_request(&mut socket).await;
            recorded_srv.lock().await.push(req);
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            socket.write_all(resp.as_bytes()).await.expect("写响应失败");
        }
    });

    let provider = Arc::new(OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr}"),
            ..OpenAiChatConfig::default()
        },
        MemoryCredentials::with_key("openai", "sk-proj-rt-test"),
        no_proxy_client(),
    ));
    let runtime = AgentRuntime::new(provider)
        .with_tools(vec![Arc::new(ReadFileTool), Arc::new(GetStatusTool)]);
    let result = runtime
        .run_turn(
            TurnRequest::new(
                "sess_rt",
                "gpt-4o-2024-11-20",
                vec![Message {
                    role: Role::User,
                    content: vec![ContentBlock::Text {
                        text: "检查配置与状态".into(),
                    }],
                }],
            ),
            CancelSource::new().token(),
        )
        .await
        .expect("AgentRuntime 驱动 OpenAI Chat 适配器应成功");

    assert_eq!(result.outcome, RunOutcome::Completed);
    assert_eq!(result.steps_completed, 2);
    assert_eq!(result.usage.input_tokens, 1550);
    assert_eq!(result.usage.output_tokens, 102);
    server.await.expect("mock server 失败");

    // 校验第二轮请求：不含第一轮的 Thinking 推理文本，且拆出两条 role="tool" 消息
    let reqs = recorded.lock().await;
    assert_eq!(reqs.len(), 2);
    assert!(!reqs[1].body.contains("先分析目录结构"));
    let second_body: Value = serde_json::from_str(&reqs[1].body).expect("第二轮请求应为 JSON");
    let msgs = second_body["messages"]
        .as_array()
        .expect("messages 应为数组");
    assert_eq!(msgs.len(), 4);
    assert_eq!(msgs[0]["role"], "user");
    assert_eq!(msgs[1]["role"], "assistant");
    assert_eq!(
        msgs[1]["tool_calls"].as_array().expect("tool_calls").len(),
        2
    );
    assert_eq!(msgs[2]["role"], "tool");
    assert_eq!(msgs[2]["tool_call_id"], "call_01read");
    assert_eq!(msgs[2]["content"], "已读取 配置/设置.json");
    assert_eq!(msgs[3]["role"], "tool");
    assert_eq!(msgs[3]["tool_call_id"], "call_02noop");
    assert_eq!(msgs[3]["content"], "运行正常");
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
                let err_body = r#"{"error":{"message":"Rate limit reached","type":"requests","code":"rate_limit_exceeded"}}"#;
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

    let provider = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr}"),
            max_retries: 2,
            ..OpenAiChatConfig::default()
        },
        MemoryCredentials::with_key("openai", "sk-proj-retry-test"),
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
async fn stops_retrying_after_max_retries_on_persistent_429_and_503() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        let statuses = [
            (429, "Too Many Requests", "rate_limit_exceeded"),
            (503, "Service Unavailable", "service_unavailable"),
            (503, "Service Unavailable", "service_unavailable"),
        ];
        for (code, reason, err_code) in statuses {
            let (mut socket, _) = listener.accept().await.expect("accept 失败");
            let _ = read_http_request(&mut socket).await;
            hits_srv.fetch_add(1, Ordering::SeqCst);
            let body = format!(
                r#"{{"error":{{"message":"busy","type":"server_error","code":"{err_code}"}}}}"#
            );
            let resp = format!(
                "HTTP/1.1 {code} {reason}\r\nRetry-After: 0\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            socket.write_all(resp.as_bytes()).await.expect("写响应失败");
        }
    });

    let provider = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr}"),
            max_retries: 2,
            initial_backoff: Duration::from_millis(5),
            max_backoff: Duration::from_millis(20),
            ..OpenAiChatConfig::default()
        },
        MemoryCredentials::with_key("openai", "sk-proj-exhaust-test"),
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
            assert_eq!(code.as_deref(), Some("service_unavailable"));
            assert!(retryable);
            assert_eq!(status_code, Some(503));
        }
        other => panic!("预期 CoreError::Provider(503)，实际：{other:?}"),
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
        let body = r#"{"error":{"message":"invalid messages","type":"invalid_request_error","code":null}}"#;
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

    let provider = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr}"),
            max_retries: 3,
            ..OpenAiChatConfig::default()
        },
        MemoryCredentials::with_key("openai", "sk-proj-400-test"),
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

    let provider = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr}"),
            ..OpenAiChatConfig::default()
        },
        MemoryCredentials::with_key("openai", "sk-proj-precancel"),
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
        let body =
            r#"{"error":{"message":"wait 30s","type":"requests","code":"rate_limit_exceeded"}}"#;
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

    let provider = Arc::new(OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr}"),
            max_retries: 2,
            ..OpenAiChatConfig::default()
        },
        MemoryCredentials::with_key("openai", "sk-proj-backoff-cancel"),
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
            "data: {\"id\":\"chatcmpl-hang\",\"model\":\"gpt-4o\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"首块已送达\"},\"finish_reason\":null}]}\n\n",
        );
        socket
            .write_all(partial_sse.as_bytes())
            .await
            .expect("写首块失败");
        socket.flush().await.expect("flush 失败");

        let mut sink = [0u8; 16];
        let _ = socket.read(&mut sink).await;
        disconnected_srv.notify_one();
    });

    let provider = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr}"),
            ..OpenAiChatConfig::default()
        },
        MemoryCredentials::with_key("openai", "sk-proj-hang-cancel"),
        no_proxy_client(),
    );

    let source = CancelSource::new();
    let mut stream = provider
        .stream(sample_request(), source.token())
        .await
        .expect("建连应成功");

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
async fn mid_stream_disconnect_without_done_returns_error_without_silent_retry() {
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
            "data: {\"id\":\"chatcmpl-drop\",\"model\":\"gpt-4o\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"半截\"},\"finish_reason\":null}]}\n\n",
        );
        socket
            .write_all(partial.as_bytes())
            .await
            .expect("写半截响应失败");
        // 未发送 [DONE] 直接关闭连接
        drop(socket);
    });

    let provider = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr}"),
            max_retries: 2,
            ..OpenAiChatConfig::default()
        },
        MemoryCredentials::with_key("openai", "sk-proj-disconnect"),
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
    let err = saw_error.expect("未收到 [DONE] 提前断连必须在流内返回错误");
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
async fn mid_stream_truncated_content_length_triggers_transport_error_without_retry() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept 失败");
        let _ = read_http_request(&mut socket).await;
        hits_srv.fetch_add(1, Ordering::SeqCst);
        let partial_body = "data: {\"id\":\"chatcmpl-cl\",\"model\":\"gpt-4o\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"半截传输\"},\"finish_reason\":null}]}\n\n";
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

    let provider = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr}"),
            max_retries: 2,
            ..OpenAiChatConfig::default()
        },
        MemoryCredentials::with_key("openai", "sk-proj-trunc-cl"),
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

#[tokio::test]
async fn missing_credential_and_401_return_clear_redacted_errors() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let secret_probe = "sk-proj-leak-probe-987654321";
    let custom_gw_secret = "gw-token-custom-alpha-42";
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        let bodies = [
            format!(
                r#"{{"error":{{"message":"Incorrect API key provided: {secret_probe}","type":"invalid_request_error","code":"invalid_api_key"}}}}"#
            ),
            format!(
                r#"{{"error":{{"message":"rejected custom token {custom_gw_secret}","type":"authentication_error"}}}}"#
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

    // 1. 缺失凭据：零网络请求直接返回 CoreError::Credential
    let missing_provider = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr}"),
            ..OpenAiChatConfig::default()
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

    // 2. sk-proj-... 密钥 401 回显脱敏
    let auth_provider = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr}"),
            max_retries: 2,
            ..OpenAiChatConfig::default()
        },
        MemoryCredentials::with_key("openai", secret_probe),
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
            assert_eq!(code.as_deref(), Some("invalid_api_key"));
            assert!(!retryable);
            assert_eq!(*status_code, Some(401));
        }
        other => panic!("预期 CoreError::Provider(401)，实际：{other:?}"),
    }
    let display_text = format!("{err_401}");
    let debug_text = format!("{err_401:?}");
    assert!(!display_text.contains(secret_probe));
    assert!(!debug_text.contains(secret_probe));
    assert!(!display_text.contains("leak-probe"));

    // 3. 自定义非 sk- 网关令牌 401 回显精确脱敏
    let gw_provider = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr}"),
            credential_key: "gateway".into(),
            max_retries: 2,
            ..OpenAiChatConfig::default()
        },
        MemoryCredentials::with_key("gateway", custom_gw_secret),
        no_proxy_client(),
    );
    let gw_err = expect_stream_err(
        gw_provider
            .stream(sample_request(), CancelSource::new().token())
            .await,
        "网关 401 必须返回错误",
    );
    assert_eq!(hits.load(Ordering::SeqCst), 2, "网关 401 不得重试");
    assert!(!format!("{gw_err}").contains(custom_gw_secret));
    assert!(!format!("{gw_err:?}").contains(custom_gw_secret));

    server.await.expect("mock server 失败");
}

#[tokio::test]
async fn retries_pre_first_byte_transport_error_and_reports_retryable_on_exhaustion() {
    // 1. 首包前服务端直接断连，第二次 200 恢复成功
    let listener1 = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr1 = listener1.local_addr().expect("地址失败");
    let hits1 = Arc::new(AtomicUsize::new(0));
    let hits1_srv = Arc::clone(&hits1);

    let server1 = tokio::spawn(async move {
        for attempt in 0..2 {
            let (mut socket, _) = listener1.accept().await.expect("accept 失败");
            let _ = read_http_request(&mut socket).await;
            hits1_srv.fetch_add(1, Ordering::SeqCst);
            if attempt == 0 {
                // 不发任何 HTTP 状态行直接断连，触发 req.send() 传输错误。
                drop(socket);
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

    let provider1 = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr1}"),
            max_retries: 2,
            initial_backoff: Duration::from_millis(5),
            max_backoff: Duration::from_millis(10),
            ..OpenAiChatConfig::default()
        },
        MemoryCredentials::with_key("openai", "sk-proj-transport-recover"),
        no_proxy_client(),
    );

    let mut stream = provider1
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("首包前传输断连重试后第二次应成功");
    let mut acc = ResponseAccumulator::new();
    while let Some(item) = next_event(&mut stream).await {
        acc.push(&item.expect("事件不应失败")).expect("推入失败");
    }
    let resp = acc.finish().expect("收敛失败");
    assert_eq!(resp.stop_reason, StopReason::EndTurn);
    assert_eq!(hits1.load(Ordering::SeqCst), 2);
    server1.await.expect("mock server 失败");

    // 2. 首包前持续断连耗尽 max_retries，返回可重试 transport_error
    let listener2 = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr2 = listener2.local_addr().expect("地址失败");
    let hits2 = Arc::new(AtomicUsize::new(0));
    let hits2_srv = Arc::clone(&hits2);

    let server2 = tokio::spawn(async move {
        for _ in 0..3 {
            let (mut socket, _) = listener2.accept().await.expect("accept 失败");
            let _ = read_http_request(&mut socket).await;
            hits2_srv.fetch_add(1, Ordering::SeqCst);
            drop(socket);
        }
    });

    let provider2 = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr2}"),
            max_retries: 2,
            initial_backoff: Duration::from_millis(5),
            max_backoff: Duration::from_millis(10),
            ..OpenAiChatConfig::default()
        },
        MemoryCredentials::with_key("openai", "sk-proj-transport-exhaust"),
        no_proxy_client(),
    );

    let err = expect_stream_err(
        provider2
            .stream(sample_request(), CancelSource::new().token())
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
    server2.await.expect("mock server 失败");
}

#[tokio::test]
async fn retries_503_without_retry_after_using_exponential_backoff() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        for attempt in 0..3 {
            let (mut socket, _) = listener.accept().await.expect("accept 失败");
            let _ = read_http_request(&mut socket).await;
            hits_srv.fetch_add(1, Ordering::SeqCst);
            if attempt < 2 {
                // 故意不返回 Retry-After 头，迫使客户端走 backoff_delay 指数退避路径。
                let body =
                    r#"{"error":{"message":"temporarily unavailable","type":"server_error"}}"#;
                let resp = format!(
                    "HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                socket
                    .write_all(resp.as_bytes())
                    .await
                    .expect("写 503 失败");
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

    let provider = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr}"),
            max_retries: 2,
            initial_backoff: Duration::from_millis(25),
            max_backoff: Duration::from_millis(60),
            ..OpenAiChatConfig::default()
        },
        MemoryCredentials::with_key("openai", "sk-proj-backoff-503"),
        no_proxy_client(),
    );

    let started = Instant::now();
    let mut stream = provider
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("无 Retry-After 的 503 退避后应成功");
    let elapsed = started.elapsed();

    let mut acc = ResponseAccumulator::new();
    while let Some(item) = next_event(&mut stream).await {
        acc.push(&item.expect("事件不应失败")).expect("推入失败");
    }
    let resp = acc.finish().expect("收敛失败");
    assert_eq!(resp.stop_reason, StopReason::EndTurn);
    assert_eq!(hits.load(Ordering::SeqCst), 3);
    // 两次指数退避理论耗时 25ms + 50ms = 75ms，断言 >= 50ms 证明未短路为 0。
    assert!(
        elapsed >= Duration::from_millis(50),
        "预期经过指数退避（>= 50ms），实际耗时：{elapsed:?}"
    );
    server.await.expect("mock server 失败");
}

#[tokio::test]
async fn cancel_while_waiting_for_response_headers_aborts_within_200ms() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let received_req = Arc::new(Notify::new());
    let received_req_srv = Arc::clone(&received_req);
    let disconnected = Arc::new(Notify::new());
    let disconnected_srv = Arc::clone(&disconnected);

    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept 失败");
        let _ = read_http_request(&mut socket).await;
        received_req_srv.notify_one();
        // 挂起不回发任何响应头，等待客户端取消并断开连接。
        let mut sink = [0u8; 16];
        let _ = socket.read(&mut sink).await;
        disconnected_srv.notify_one();
    });

    let provider = Arc::new(OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr}"),
            ..OpenAiChatConfig::default()
        },
        MemoryCredentials::with_key("openai", "sk-proj-wait-headers-cancel"),
        no_proxy_client(),
    ));

    let source = CancelSource::new();
    let token = source.token();
    let handle = tokio::spawn(async move { provider.stream(sample_request(), token).await });

    tokio::time::timeout(Duration::from_secs(2), received_req.notified())
        .await
        .expect("等待 mock server 收到请求超时");
    let cancelled_at = Instant::now();
    source.cancel();

    let res = handle.await.expect("客户端任务 panic");
    let elapsed = cancelled_at.elapsed();
    assert_eq!(
        expect_stream_err(res, "等待响应头期取消必须返回错误"),
        CoreError::Cancelled
    );
    assert!(
        elapsed < Duration::from_millis(200),
        "等待响应头期取消耗时过长：{elapsed:?}"
    );
    tokio::time::timeout(Duration::from_millis(300), disconnected.notified())
        .await
        .expect("取消后服务端未在 300ms 内观测到连接释放");
    server.await.expect("mock server 失败");
}

#[tokio::test]
async fn blank_base_url_fails_fast_without_reading_credentials() {
    let creds = MemoryCredentials::with_key("openai", "sk-proj-unused");
    let provider = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: "   ".into(),
            ..OpenAiChatConfig::default()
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
async fn http_501_and_505_do_not_retry_and_numeric_code_and_529_retry_work() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        // 1. 501 + 数值型 error.code -> 不重试且提取数值 code
        let (mut sock1, _) = listener.accept().await.expect("accept 失败");
        let _ = read_http_request(&mut sock1).await;
        hits_srv.fetch_add(1, Ordering::SeqCst);
        let body501 =
            r#"{"error":{"code":5010,"type":"not_implemented","message":"feature unavailable"}}"#;
        let resp501 = format!(
            "HTTP/1.1 501 Not Implemented\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body501.len(),
            body501
        );
        sock1
            .write_all(resp501.as_bytes())
            .await
            .expect("写 501 失败");

        // 2. 505 -> 不重试
        let (mut sock2, _) = listener.accept().await.expect("accept 失败");
        let _ = read_http_request(&mut sock2).await;
        hits_srv.fetch_add(1, Ordering::SeqCst);
        let body505 = r#"{"error":{"type":"version_not_supported","message":"bad http version"}}"#;
        let resp505 = format!(
            "HTTP/1.1 505 HTTP Version Not Supported\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body505.len(),
            body505
        );
        sock2
            .write_all(resp505.as_bytes())
            .await
            .expect("写 505 失败");

        // 3. 529 -> 可重试，第二次 200 成功
        for attempt in 0..2 {
            let (mut sock, _) = listener.accept().await.expect("accept 失败");
            let _ = read_http_request(&mut sock).await;
            hits_srv.fetch_add(1, Ordering::SeqCst);
            if attempt == 0 {
                let body529 = r#"{"error":{"type":"overloaded_error","message":"busy"}}"#;
                let resp529 = format!(
                    "HTTP/1.1 529 Overloaded\r\nRetry-After: 0\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body529.len(),
                    body529
                );
                sock.write_all(resp529.as_bytes())
                    .await
                    .expect("写 529 失败");
            } else {
                let sse = minimal_ok_sse();
                let resp200 = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    sse.len(),
                    sse
                );
                sock.write_all(resp200.as_bytes())
                    .await
                    .expect("写 200 失败");
            }
        }
    });

    let provider = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr}"),
            max_retries: 2,
            initial_backoff: Duration::from_millis(5),
            max_backoff: Duration::from_millis(10),
            ..OpenAiChatConfig::default()
        },
        MemoryCredentials::with_key("openai", "sk-proj-status-matrix"),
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
            retryable,
            status_code,
            ..
        } => {
            assert_eq!(code.as_deref(), Some("5010"));
            assert!(!retryable);
            assert_eq!(status_code, Some(501));
        }
        other => panic!("预期 Provider(501)，实际：{other:?}"),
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

    let mut stream_529 = provider
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("HTTP 529 应按配置重试并成功");
    let mut acc = ResponseAccumulator::new();
    while let Some(item) = next_event(&mut stream_529).await {
        acc.push(&item.expect("事件不应失败")).expect("推入失败");
    }
    assert_eq!(
        acc.finish().expect("收敛失败").stop_reason,
        StopReason::EndTurn
    );
    assert_eq!(hits.load(Ordering::SeqCst), 4);
    server.await.expect("mock server 失败");
}

#[tokio::test]
async fn post_200_sse_error_and_transport_error_redact_unprefixed_custom_secret() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let custom_secret = "gw-chat-opaque-stream-secret-55";

    let server = tokio::spawn(async move {
        // 1. 200 OK 后 SSE 内嵌 error 回显无前缀自定义网关密钥
        let (mut s1, _) = listener.accept().await.expect("accept 失败");
        let _ = read_http_request(&mut s1).await;
        let sse = format!(
            "data: {{\"error\":{{\"code\":\"authentication_error\",\"message\":\"denied key {custom_secret}\"}}}}\n\n"
        );
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            sse.len(),
            sse
        );
        s1.write_all(resp.as_bytes()).await.expect("写 SSE 失败");

        // 2. 200 OK 后 Content-Length 截断触发底层传输错误
        let (mut s2, _) = listener.accept().await.expect("accept 失败");
        let _ = read_http_request(&mut s2).await;
        let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 4096\r\nConnection: close\r\n\r\n";
        let partial = "data: {\"id\":\"chatcmpl-tr\",\"model\":\"gpt-4o\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":null}]}\n\n";
        s2.write_all(head.as_bytes()).await.expect("写头失败");
        s2.write_all(partial.as_bytes())
            .await
            .expect("写半截体失败");
        s2.flush().await.expect("flush 失败");
        drop(s2);
    });

    let provider1 = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr}"),
            credential_key: "gw".into(),
            ..OpenAiChatConfig::default()
        },
        MemoryCredentials::with_key("gw", custom_secret),
        no_proxy_client(),
    );
    let mut stream1 = provider1
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("建连应成功");
    let mut err1 = None;
    while let Some(item) = next_event(&mut stream1).await {
        if let Err(err) = item {
            err1 = Some(err);
            break;
        }
    }
    let err1 = err1.expect("必须产出 SSE 内嵌错误");
    assert!(!format!("{err1}").contains(custom_secret));
    assert!(!format!("{err1:?}").contains(custom_secret));
    assert!(format!("{err1}").contains("[REDACTED]"));

    let provider2 = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr}/gw/{custom_secret}"),
            credential_key: "gw".into(),
            ..OpenAiChatConfig::default()
        },
        MemoryCredentials::with_key("gw", custom_secret),
        no_proxy_client(),
    );
    let mut stream2 = provider2
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("建连应成功");
    let mut err2 = None;
    while let Some(item) = next_event(&mut stream2).await {
        if let Err(err) = item {
            err2 = Some(err);
            break;
        }
    }
    let err2 = err2.expect("截断 Content-Length 必须产出传输错误");
    assert!(matches!(
        err2,
        CoreError::Provider {
            code: Some(ref c),
            retryable: true,
            ..
        } if c == "transport_error"
    ));
    assert!(!format!("{err2}").contains(custom_secret));
    assert!(!format!("{err2:?}").contains(custom_secret));

    server.await.expect("mock server 失败");
}

#[tokio::test]
async fn stream_applies_api_path_prefix_and_omits_max_tokens_when_unset() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let recorded = Arc::new(Mutex::new(Vec::<RecordedRequest>::new()));
    let recorded_srv = Arc::clone(&recorded);

    let cases = [
        ("", "POST /chat/completions HTTP/1.1"),
        ("/v1", "POST /v1/chat/completions HTTP/1.1"),
        ("/v4", "POST /v4/chat/completions HTTP/1.1"),
    ];

    let server = tokio::spawn(async move {
        let sse = minimal_ok_sse();
        for _ in 0..cases.len() {
            let (mut socket, _) = listener.accept().await.expect("accept 失败");
            let req = read_http_request(&mut socket).await;
            recorded_srv.lock().await.push(req);
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                sse.len(),
                sse
            );
            socket.write_all(resp.as_bytes()).await.expect("写响应失败");
            let _ = socket.shutdown().await;
        }
    });

    for (prefix, _) in cases {
        let provider = OpenAiChatProvider::with_client(
            OpenAiChatConfig {
                base_url: format!("http://{addr}"),
                api_path_prefix: prefix.to_owned(),
                ..OpenAiChatConfig::default()
            },
            MemoryCredentials::with_key("openai", "sk-prefix-test"),
            no_proxy_client(),
        );
        let mut req = sample_request();
        req.max_tokens = None;
        let mut stream = provider
            .stream(req, CancelSource::new().token())
            .await
            .expect("带自定义前缀建连应成功");
        let mut acc = ResponseAccumulator::new();
        while let Some(item) = next_event(&mut stream).await {
            acc.push(&item.expect("事件不应报错")).expect("推入失败");
        }
        let resp = acc.finish().expect("收敛失败");
        assert_eq!(resp.stop_reason, StopReason::EndTurn);
    }

    server.await.expect("mock server 失败");

    let reqs = recorded.lock().await;
    assert_eq!(reqs.len(), cases.len());
    for ((_, expected_line), req) in cases.iter().zip(reqs.iter()) {
        assert_eq!(req.request_line, *expected_line);
        let body: Value = serde_json::from_str(&req.body).expect("请求体应为 JSON");
        assert!(
            body.get("max_tokens").is_none(),
            "未设置 max_tokens 时请求体不得含 max_tokens"
        );
        assert!(
            body.get("max_completion_tokens").is_none(),
            "未设置 max_tokens 时请求体不得含 max_completion_tokens"
        );
    }
}
