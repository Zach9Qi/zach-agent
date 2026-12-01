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
use provider_openai_chat::{MaxTokensField, OpenAiChatConfig, OpenAiChatProvider, SystemRole};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, Notify};

const FIXTURE: &str = include_str!("fixtures/reasoning_multi_tool_calls_stream.sse");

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

fn provider_at(addr: std::net::SocketAddr, secret: &str) -> OpenAiChatProvider {
    OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr}"),
            ..OpenAiChatConfig::default()
        },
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

async fn first_stream_error(stream: &mut ModelStream) -> CoreError {
    while let Some(item) = next_event(stream).await {
        if let Err(err) = item {
            return err;
        }
    }
    panic!("流结束前未返回错误");
}

fn expect_stream_err(res: Result<ModelStream, CoreError>, msg: &str) -> CoreError {
    match res {
        Ok(_) => panic!("{msg}"),
        Err(err) => err,
    }
}

fn sample_request() -> ModelRequest {
    ModelRequest {
        model: "gpt-4.1-2025-04-14".into(),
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
                    text: "推理块不得出站".into(),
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

fn chunk_line(delta: &Value, finish_reason: Option<&str>) -> String {
    let payload = json!({
        "id": "chatcmpl-mock",
        "object": "chat.completion.chunk",
        "created": 1,
        "model": "gpt-4.1-2025-04-14",
        "choices": [{ "index": 0, "delta": delta, "finish_reason": finish_reason }],
        "usage": null,
    });
    format!("data: {payload}\n\n")
}

fn minimal_ok_sse() -> String {
    format!(
        "{}{}{}data: {}\n\ndata: [DONE]\n\n",
        chunk_line(&json!({ "role": "assistant", "content": "" }), None),
        chunk_line(&json!({ "content": "重试成功" }), None),
        chunk_line(&json!({}), Some("stop")),
        json!({
            "id": "chatcmpl-mock",
            "object": "chat.completion.chunk",
            "created": 1,
            "model": "gpt-4.1-2025-04-14",
            "choices": [],
            "usage": { "prompt_tokens": 50, "completion_tokens": 6, "total_tokens": 56 },
        }),
    )
}

fn http_response(status_line: &str, extra_headers: &str, content_type: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status_line}\r\n{extra_headers}Content-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// 不写 Content-Type 的响应，用于约束“缺失 Content-Type 时仍按 SSE 解码”。
fn http_response_without_content_type(body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK
Content-Length: {}
Connection: close

{body}",
        body.len()
    )
}

fn openai_error_body(message: &str, kind: &str, code: &str) -> String {
    json!({ "error": { "message": message, "type": kind, "param": null, "code": code } })
        .to_string()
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
        for idx in 0..2 {
            let (mut socket, _) = listener.accept().await.expect("accept 失败");
            let req = read_http_request(&mut socket).await;
            recorded_srv.lock().await.push(req);

            let header =
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
            socket.write_all(header.as_bytes()).await.expect("写头失败");
            socket.flush().await.expect("flush 头失败");

            // 首次用 \r\n 并按 7 字节小片写出，必然把 3 字节中文字符切开到不同 TCP 分片。
            let payload = if idx == 0 {
                FIXTURE
                    .replace("\r\n", "\n")
                    .replace('\n', "\r\n")
                    .into_bytes()
            } else {
                minimal_ok_sse().into_bytes()
            };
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
            extra_headers: vec![("OpenAI-Organization".into(), "org-test".into())],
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
    let response = collect_response(&mut stream).await;
    assert_eq!(response.stop_reason, StopReason::ToolUse);
    assert_eq!(response.usage.input_tokens, 1520);
    assert_eq!(response.usage.output_tokens, 230);
    assert_eq!(response.usage.cache_read_tokens, Some(1024));
    assert_eq!(response.usage.reasoning_tokens, Some(96));
    let json_text = serde_json::to_string(&response).expect("序列化失败");
    assert!(!json_text.contains('\u{FFFD}'));
    assert!(json_text.contains("配置/设置.json"));

    // 2. 旧网关兼容：system 角色、max_tokens 字段名、关闭 include_usage、自定义凭据键
    let compat_provider = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            provider_id: "legacy-gateway".into(),
            base_url: format!("http://{addr}"),
            credential_key: "gateway".into(),
            system_role: SystemRole::System,
            max_tokens_field: MaxTokensField::MaxTokens,
            include_usage: false,
            ..OpenAiChatConfig::default()
        },
        MemoryCredentials::with_key("gateway", "gw-token-abc"),
        no_proxy_client(),
    );
    let mut compat_stream = compat_provider
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("兼容模式建连应成功");
    let resp2 = collect_response(&mut compat_stream).await;
    assert_eq!(resp2.stop_reason, StopReason::EndTurn);
    assert_eq!(
        resp2.content,
        vec![ContentBlock::Text {
            text: "重试成功".into()
        }]
    );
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
        reqs[0]
            .headers
            .get("openai-organization")
            .map(String::as_str),
        Some("org-test")
    );
    assert_eq!(
        reqs[0].headers.get("accept").map(String::as_str),
        Some("text/event-stream")
    );
    let body0: Value = serde_json::from_str(&reqs[0].body).expect("请求体应为 JSON");
    assert_eq!(body0["stream"], true);
    assert_eq!(body0["stream_options"], json!({ "include_usage": true }));
    assert_eq!(body0["max_completion_tokens"], 1024);
    assert_eq!(
        body0["messages"],
        json!([
            { "role": "developer", "content": "你是桌面开发助手" },
            {
                "role": "user",
                "content": [
                    { "type": "text", "text": "请检查工作区配置" },
                    { "type": "text", "text": "顺便输出中文摘要" }
                ]
            }
        ]),
        "推理块被丢弃、变空 assistant 跳过且两侧 user 合并"
    );
    assert!(!reqs[0].body.contains("推理块不得出站"));

    assert_eq!(reqs[1].request_line, "POST /v1/chat/completions HTTP/1.1");
    assert_eq!(
        reqs[1].headers.get("authorization").map(String::as_str),
        Some("Bearer gw-token-abc")
    );
    let body1: Value = serde_json::from_str(&reqs[1].body).expect("请求体应为 JSON");
    let obj1 = body1.as_object().expect("请求体应为对象");
    assert_eq!(body1["messages"][0]["role"], "system");
    assert_eq!(body1["max_tokens"], 1024);
    assert!(!obj1.contains_key("max_completion_tokens"));
    assert!(!obj1.contains_key("stream_options"));
}

#[tokio::test]
async fn integrates_with_agent_runtime_for_two_step_tool_use_turn() {
    struct RecordingTool {
        name: &'static str,
        calls: Arc<std::sync::Mutex<Vec<Value>>>,
    }
    impl Tool for RecordingTool {
        fn definition(&self) -> ToolDefinition {
            ToolDefinition {
                name: self.name.into(),
                description: "测试工具".into(),
                input_schema: json!({ "type": "object" }),
                strict: Some(false),
            }
        }

        fn execute(
            &self,
            call: ToolCallContext,
            _cancel: agent_core::CancelToken,
        ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
            let calls = Arc::clone(&self.calls);
            Box::pin(async move {
                calls
                    .lock()
                    .expect("工具调用记录锁中毒")
                    .push(call.arguments.clone());
                Ok(ToolOutput {
                    content: vec![ToolResultContent::Text(format!(
                        "{} 已执行",
                        call.tool_name
                    ))],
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
        for body in [FIXTURE.to_owned(), minimal_ok_sse()] {
            let (mut socket, _) = listener.accept().await.expect("accept 失败");
            let req = read_http_request(&mut socket).await;
            recorded_srv.lock().await.push(req);
            let resp = http_response("200 OK", "", "text/event-stream", &body);
            socket.write_all(resp.as_bytes()).await.expect("写响应失败");
        }
    });

    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let provider = Arc::new(provider_at(addr, "sk-proj-rt-test-0001"));
    let runtime = AgentRuntime::new(provider).with_tools(vec![
        Arc::new(RecordingTool {
            name: "read_file",
            calls: Arc::clone(&calls),
        }),
        Arc::new(RecordingTool {
            name: "list_dir",
            calls: Arc::clone(&calls),
        }),
    ]);
    let result = runtime
        .run_turn(
            TurnRequest::new(
                "sess_rt",
                "gpt-4.1-2025-04-14",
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
        .expect("AgentRuntime 驱动 Chat Completions 适配器应成功");

    assert_eq!(result.outcome, RunOutcome::Completed);
    assert_eq!(result.steps_completed, 2);
    assert_eq!(result.usage.input_tokens, 1570);
    assert_eq!(result.usage.output_tokens, 236);
    assert_eq!(
        *calls.lock().expect("工具调用记录锁中毒"),
        vec![json!({ "path": "配置/设置.json", "full": true }), json!({})]
    );
    server.await.expect("mock server 失败");

    // 第二步请求必须携带第一步的 assistant tool_calls 与两条独立 tool 消息，且不回传推理。
    let reqs = recorded.lock().await;
    let step1: Value = serde_json::from_str(&reqs[1].body).expect("第二步请求体应为 JSON");
    let messages = step1["messages"].as_array().expect("messages 应为数组");
    let roles: Vec<&str> = messages
        .iter()
        .map(|m| m["role"].as_str().expect("role 应为字符串"))
        .collect();
    assert_eq!(roles, vec!["user", "assistant", "tool", "tool"]);
    assert_eq!(messages[1]["content"], "我将读取配置文件并列出目录。");
    assert_eq!(messages[1]["tool_calls"][0]["id"], "call_read_01Hq9");
    assert_eq!(messages[1]["tool_calls"][1]["id"], "call_list_02Zk7");
    assert_eq!(messages[2]["tool_call_id"], "call_read_01Hq9");
    assert_eq!(messages[2]["content"], "read_file 已执行");
    assert_eq!(messages[3]["tool_call_id"], "call_list_02Zk7");
    assert!(
        !reqs[1].body.contains("先检查工作区配置文件"),
        "推理不得回传"
    );
    let tool_names: Vec<&str> = step1["tools"]
        .as_array()
        .expect("tools 应为数组")
        .iter()
        .map(|t| t["function"]["name"].as_str().expect("name 应为字符串"))
        .collect();
    assert_eq!(tool_names.len(), 2);
    assert!(tool_names.contains(&"read_file") && tool_names.contains(&"list_dir"));
    assert_eq!(step1["tools"][0]["function"]["strict"], false);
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
            let resp = if attempt == 0 {
                http_response(
                    "429 Too Many Requests",
                    "Retry-After: 0\r\n",
                    "application/json",
                    &openai_error_body("限流中", "requests", "rate_limit_exceeded"),
                )
            } else {
                http_response("200 OK", "", "text/event-stream", &minimal_ok_sse())
            };
            socket.write_all(resp.as_bytes()).await.expect("写响应失败");
        }
    });

    let mut stream = provider_at(addr, "sk-proj-retry-test")
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("429 重试后二次 200 应成功");
    let resp = collect_response(&mut stream).await;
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
            ("429 Too Many Requests", "rate_limit_exceeded"),
            ("503 Service Unavailable", "service_unavailable"),
            ("503 Service Unavailable", "service_unavailable"),
        ];
        for (status, code) in statuses {
            let (mut socket, _) = listener.accept().await.expect("accept 失败");
            let _ = read_http_request(&mut socket).await;
            hits_srv.fetch_add(1, Ordering::SeqCst);
            // 不带 Retry-After，走指数退避分支。
            let resp = http_response(
                status,
                "",
                "application/json",
                &openai_error_body("busy", "server_error", code),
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
        let resp = http_response(
            "400 Bad Request",
            "",
            "application/json",
            &openai_error_body(
                "Invalid 'messages[1].content'",
                "invalid_request_error",
                "invalid_value",
            ),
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
            assert_eq!(code.as_deref(), Some("invalid_value"));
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

    let source = CancelSource::new();
    source.cancel();
    let err = expect_stream_err(
        provider_at(addr, "sk-proj-precancel")
            .stream(sample_request(), source.token())
            .await,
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
        let resp = http_response(
            "429 Too Many Requests",
            "Retry-After: 30\r\n",
            "application/json",
            &openai_error_body("wait 30s", "requests", "rate_limit_exceeded"),
        );
        socket
            .write_all(resp.as_bytes())
            .await
            .expect("写 429 失败");
        socket.flush().await.expect("flush 失败");
        sent_429_srv.notify_one();
    });

    let provider = Arc::new(provider_at(addr, "sk-proj-backoff-cancel"));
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
        let partial = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{}{}",
            chunk_line(&json!({ "role": "assistant", "content": "" }), None),
            chunk_line(&json!({ "content": "首块已送达" }), None),
        );
        socket
            .write_all(partial.as_bytes())
            .await
            .expect("写首块失败");
        socket.flush().await.expect("flush 失败");

        // 挂起保持连接，等待客户端取消并释放连接（观测到 EOF 或连接复位）。
        let mut sink = [0u8; 16];
        let _ = socket.read(&mut sink).await;
        disconnected_srv.notify_one();
    });

    let source = CancelSource::new();
    let mut stream = provider_at(addr, "sk-proj-hang-cancel")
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
async fn missing_done_or_mid_stream_disconnect_returns_error_without_silent_retry() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        // 第一次：完整收尾但缺失 [DONE]；第二次：声明 Content-Length 却半截断开。
        for idx in 0..2 {
            let (mut socket, _) = listener.accept().await.expect("accept 失败");
            let _ = read_http_request(&mut socket).await;
            hits_srv.fetch_add(1, Ordering::SeqCst);
            let body = format!(
                "{}{}",
                chunk_line(&json!({ "role": "assistant", "content": "半截" }), None),
                chunk_line(&json!({}), Some("stop")),
            );
            let resp = if idx == 0 {
                http_response("200 OK", "", "text/event-stream", &body)
            } else {
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 4096\r\nConnection: close\r\n\r\n{body}"
                )
            };
            socket.write_all(resp.as_bytes()).await.expect("写响应失败");
            socket.flush().await.expect("flush 失败");
            drop(socket);
        }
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

    let mut missing_done = provider
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("首包建连应成功");
    assert!(matches!(
        first_stream_error(&mut missing_done).await,
        CoreError::Provider {
            code: Some(ref c),
            retryable: true,
            ..
        } if c == "stream_disconnected"
    ));
    assert_eq!(hits.load(Ordering::SeqCst), 1, "缺失 [DONE] 不得静默重试");

    let mut truncated = provider
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("首包建连应成功");
    assert!(matches!(
        first_stream_error(&mut truncated).await,
        CoreError::Provider {
            code: Some(ref c),
            retryable: true,
            ..
        } if c == "transport_error"
    ));
    assert_eq!(hits.load(Ordering::SeqCst), 2, "首包后传输读错不得静默重试");
    server.await.expect("mock server 失败");
}

#[tokio::test]
async fn missing_credential_and_401_return_clear_redacted_errors() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let sk_probe = "sk-proj-leak-probe-987654321";
    let gateway_probe = "gw-token-custom-alpha-42";
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        // 401 响应体回显密钥：标准 OpenAI 结构与非标准网关结构各一次。
        let bodies = [
            openai_error_body(
                &format!("Incorrect API key provided: {sk_probe}."),
                "invalid_request_error",
                "invalid_api_key",
            ),
            json!({
                "detail": "bad auth",
                "authorization": gateway_probe,
                "hint": format!("Bearer \"{gateway_probe}\""),
            })
            .to_string(),
        ];
        for body in bodies {
            let (mut socket, _) = listener.accept().await.expect("accept 失败");
            let _ = read_http_request(&mut socket).await;
            hits_srv.fetch_add(1, Ordering::SeqCst);
            let resp = http_response("401 Unauthorized", "", "application/json", &body);
            socket
                .write_all(resp.as_bytes())
                .await
                .expect("写 401 失败");
        }
    });

    // 1. 缺失凭据：零网络请求直接返回 CoreError::Credential
    let missing = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            base_url: format!("http://{addr}"),
            ..OpenAiChatConfig::default()
        },
        MemoryCredentials::empty(),
        no_proxy_client(),
    );
    let missing_err = expect_stream_err(
        missing
            .stream(sample_request(), CancelSource::new().token())
            .await,
        "缺少密钥必须返回错误",
    );
    assert!(matches!(missing_err, CoreError::Credential { .. }));
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    // 2. HTTP 401：单次即败且 Display / Debug 均不含密钥原文
    for (credential_key, secret) in [("openai", sk_probe), ("gateway", gateway_probe)] {
        let provider = OpenAiChatProvider::with_client(
            OpenAiChatConfig {
                base_url: format!("http://{addr}"),
                credential_key: credential_key.into(),
                max_retries: 2,
                ..OpenAiChatConfig::default()
            },
            MemoryCredentials::with_key(credential_key, secret),
            no_proxy_client(),
        );
        let err = expect_stream_err(
            provider
                .stream(sample_request(), CancelSource::new().token())
                .await,
            "HTTP 401 必须返回错误",
        );
        assert!(matches!(
            err,
            CoreError::Provider {
                retryable: false,
                status_code: Some(401),
                ..
            }
        ));
        let text = format!("{err} {err:?}");
        assert!(!text.contains(secret), "错误泄露了密钥：{text}");
        assert!(text.contains("[REDACTED]"), "预期出现脱敏占位：{text}");
    }
    assert_eq!(hits.load(Ordering::SeqCst), 2, "每次 401 均不得触发重试");
    server.await.expect("mock server 失败");
}

#[tokio::test]
async fn sse_error_payload_after_first_chunk_surfaces_redacted_provider_error() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept 失败");
        let _ = read_http_request(&mut socket).await;
        let body = include_str!("fixtures/stream_error.sse");
        let resp = http_response("200 OK", "", "text/event-stream", body);
        socket.write_all(resp.as_bytes()).await.expect("写响应失败");
    });

    let mut stream = provider_at(addr, "sk-proj-sse-error")
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("首包建连应成功");
    match first_stream_error(&mut stream).await {
        CoreError::Provider {
            code,
            message,
            retryable,
            ..
        } => {
            assert_eq!(code.as_deref(), Some("server_error"));
            assert!(retryable);
            assert!(
                !message.contains("LeakedToken0123456789"),
                "未脱敏：{message}"
            );
        }
        other => panic!("预期 CoreError::Provider，实际：{other:?}"),
    }
    assert!(next_event(&mut stream).await.is_none(), "错误后流必须终止");
    server.await.expect("mock server 失败");
}

#[tokio::test]
async fn sse_error_echoing_non_pattern_gateway_secret_is_redacted() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let gateway_secret = "gw-token-custom-alpha-42";
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept 失败");
        let _ = read_http_request(&mut socket).await;
        let body = format!(
            "{}data: {}\n\n",
            chunk_line(&json!({ "role": "assistant", "content": "首帧" }), None),
            json!({ "error": { "message": format!("invalid token: {gateway_secret}"), "type": "invalid_request_error" } }),
        );
        let resp = http_response("200 OK", "", "text/event-stream", &body);
        socket.write_all(resp.as_bytes()).await.expect("写响应失败");
    });

    let mut stream = provider_at(addr, gateway_secret)
        .stream(sample_request(), CancelSource::new().token())
        .await
        .expect("首包建连应成功");
    let err = first_stream_error(&mut stream).await;
    assert!(matches!(
        err,
        CoreError::Provider {
            retryable: false,
            ..
        }
    ));
    let text = format!("{err} {err:?}");
    assert!(
        !text.contains(gateway_secret),
        "SSE 错误泄露了网关密钥：{text}"
    );
    assert!(text.contains("[REDACTED]"), "预期出现脱敏占位：{text}");
    server.await.expect("mock server 失败");
}

#[tokio::test]
async fn success_status_with_json_error_body_fails_fast_without_retry() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept 失败");
        let _ = read_http_request(&mut socket).await;
        hits_srv.fetch_add(1, Ordering::SeqCst);
        let body = openai_error_body(
            "model gpt-x not found; key sk-proj-echoed-in-200-body",
            "invalid_request_error",
            "model_not_found",
        );
        let resp = http_response("200 OK", "", "application/json; charset=utf-8", &body);
        socket.write_all(resp.as_bytes()).await.expect("写响应失败");
    });

    let err = expect_stream_err(
        provider_at(addr, "sk-proj-json200-test")
            .stream(sample_request(), CancelSource::new().token())
            .await,
        "200 + JSON 错误体必须在建连阶段报错",
    );
    match &err {
        CoreError::Provider {
            code,
            message,
            retryable,
            status_code,
        } => {
            assert_eq!(code.as_deref(), Some("model_not_found"));
            assert!(message.contains("model gpt-x not found"), "{message}");
            assert!(!message.contains("echoed-in-200-body"), "未脱敏：{message}");
            assert!(!retryable);
            assert_eq!(*status_code, Some(200));
        }
        other => panic!("预期 CoreError::Provider，实际：{other:?}"),
    }
    assert_eq!(hits.load(Ordering::SeqCst), 1, "200 JSON 错误不得重试");
    server.await.expect("mock server 失败");
}

#[tokio::test]
async fn success_status_sse_body_decodes_without_or_with_mislabeled_content_type() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let server = tokio::spawn(async move {
        let body = minimal_ok_sse();
        let responses = [
            http_response_without_content_type(&body),
            http_response("200 OK", "", "application/json", &body),
        ];
        for resp in responses {
            let (mut socket, _) = listener.accept().await.expect("accept 失败");
            let _ = read_http_request(&mut socket).await;
            socket.write_all(resp.as_bytes()).await.expect("写响应失败");
        }
    });

    let provider = provider_at(addr, "sk-proj-sniff-test");
    for case in ["缺失 Content-Type", "SSE 被错标为 application/json"] {
        let mut stream = provider
            .stream(sample_request(), CancelSource::new().token())
            .await
            .unwrap_or_else(|err| panic!("{case} 时应按 SSE 解码，实际报错：{err}"));
        let resp = collect_response(&mut stream).await;
        assert_eq!(
            resp.content,
            vec![ContentBlock::Text {
                text: "重试成功".into()
            }],
            "{case}"
        );
    }
    server.await.expect("mock server 失败");
}

#[tokio::test]
async fn success_status_non_envelope_json_with_mixed_case_content_type_keeps_reason() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定失败");
    let addr = listener.local_addr().expect("地址失败");
    let gateway_secret = "gw-token-json200-beta-7";
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept 失败");
        let _ = read_http_request(&mut socket).await;
        hits_srv.fetch_add(1, Ordering::SeqCst);
        let body =
            json!({ "error": format!("quota exhausted for key {gateway_secret}") }).to_string();
        let resp = http_response("200 OK", "", "Application/JSON;charset=UTF-8", &body);
        socket.write_all(resp.as_bytes()).await.expect("写响应失败");
    });

    let err = expect_stream_err(
        provider_at(addr, gateway_secret)
            .stream(sample_request(), CancelSource::new().token())
            .await,
        "200 + 非包络 JSON 必须在建连阶段报错",
    );
    match &err {
        CoreError::Provider {
            code,
            message,
            retryable,
            status_code,
        } => {
            assert_eq!(code.as_deref(), Some("unexpected_content_type"));
            assert!(message.contains("quota exhausted"), "{message}");
            assert!(!message.contains(gateway_secret), "未脱敏：{message}");
            assert!(!retryable);
            assert_eq!(*status_code, Some(200));
        }
        other => panic!("预期 CoreError::Provider，实际：{other:?}"),
    }
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    server.await.expect("mock server 失败");
}
