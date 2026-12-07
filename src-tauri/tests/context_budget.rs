//! T-025 集成测试：验证 `ChatRuntime` 挂载 `ContextBudgetPlugin`、按 `(protocol, active_model)`
//! 注入 `TurnRequest.max_context_tokens`、三协议适配器真实 HTTP 编码往返合法性，以及
//! 裁剪后发往模型请求已缩减而 `SqliteStorage` 与 `get_session_detail` 完整保留全量历史与 `ReasoningOpaque`。

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use agent_core::{
    BoxFuture, CancelSource, ContentBlock, Context, ContextInput, CoreError, CredentialStore,
    Message, ModelProvider, ModelRequest, PreparedContext, ProtocolKind, ReasoningOpaque, Role,
    SessionRecord, Storage, StoredMessage, ToolDefinition, ToolResultContent,
};
use context_budget::{
    COMPACT_TRUNCATION_NOTICE, ContextBudgetConfig, ContextBudgetPlugin, TRUNCATION_NOTICE,
};
use provider_anthropic::{AnthropicConfig, AnthropicProvider};
use provider_openai_chat::{OpenAiChatConfig, OpenAiChatProvider};
use provider_openai_responses::{OpenAiResponsesConfig, OpenAiResponsesProvider};
use serde_json::{Value, json};
use storage_sqlite::SqliteStorage;
use tauri::ipc::{Channel, InvokeResponseBody};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use zach_agent_lib::{
    AuthModeDto, ChatRuntime, ChatStreamEnvelope, ChatStreamEvent, CustomConnectionDto,
    DATABASE_FILENAME, KeychainCredentialStore, KeychainDriver, ProtocolKindDto,
    ProviderPresetIdDto, ReasoningEffortDto, RunFinishedOutcomeDto, SaveProviderProfileInput,
    SendMessageInput, SessionIdInput, SetModelReasoningEffortInput,
};

#[derive(Default)]
struct MemoryDriver {
    entries: Mutex<HashMap<(String, String), String>>,
}

impl KeychainDriver for MemoryDriver {
    fn get_password(&self, service: &str, user: &str) -> keyring::Result<String> {
        self.entries
            .lock()
            .expect("测试驱动锁中毒")
            .get(&(service.to_owned(), user.to_owned()))
            .cloned()
            .ok_or(keyring::Error::NoEntry)
    }

    fn set_password(&self, service: &str, user: &str, password: &str) -> keyring::Result<()> {
        self.entries
            .lock()
            .expect("测试驱动锁中毒")
            .insert((service.to_owned(), user.to_owned()), password.to_owned());
        Ok(())
    }

    fn delete_credential(&self, service: &str, user: &str) -> keyring::Result<()> {
        self.entries
            .lock()
            .expect("测试驱动锁中毒")
            .remove(&(service.to_owned(), user.to_owned()))
            .map(|_| ())
            .ok_or(keyring::Error::NoEntry)
    }
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "zach-agent-ctx-budget-{tag}-{}-{id}",
            std::process::id()
        ));
        Self { path }
    }

    fn config_dir(&self) -> PathBuf {
        self.path.join("config")
    }

    fn db_path(&self) -> PathBuf {
        self.path.join("data").join(DATABASE_FILENAME)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn no_proxy_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("构造测试 reqwest::Client 失败")
}

#[derive(Debug, Clone)]
struct RecordedRequest {
    body: String,
}

async fn read_http_request(socket: &mut TcpStream) -> RecordedRequest {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let n = socket.read(&mut chunk).await.expect("读取 HTTP 请求头失败");
        assert!(n > 0, "客户端提前关闭连接");
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let head = std::str::from_utf8(&buf[..header_end]).expect("HTTP 请求头非 UTF-8");
    let mut content_len: usize = 0;
    for line in head.split("\r\n").skip(1) {
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            content_len = v.trim().parse().unwrap_or(0);
        }
    }
    while buf.len() - header_end < content_len {
        let n = socket.read(&mut chunk).await.expect("读取 HTTP 请求体失败");
        assert!(n > 0, "请求体未发完即关闭连接");
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = String::from_utf8(buf[header_end..header_end + content_len].to_vec())
        .expect("HTTP 请求体非 UTF-8");
    RecordedRequest { body }
}

async fn spawn_sse_mock_server(
    responses: Vec<String>,
) -> (String, Arc<Mutex<Vec<RecordedRequest>>>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("绑定本地 mock TcpListener 失败");
    let base_url = format!(
        "http://{}",
        listener.local_addr().expect("读取本地监听地址失败")
    );
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let recorded_clone = Arc::clone(&recorded);
    let queue = Arc::new(tokio::sync::Mutex::new(VecDeque::from(responses)));

    tokio::spawn(async move {
        loop {
            let next_sse = {
                let mut q = queue.lock().await;
                q.pop_front()
            };
            let Some(sse) = next_sse else {
                break;
            };
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let recorded_req = Arc::clone(&recorded_clone);
            tokio::spawn(async move {
                let req = read_http_request(&mut socket).await;
                recorded_req.lock().expect("记录请求锁中毒").push(req);
                let raw = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    sse.len(),
                    sse
                );
                let _ = socket.write_all(raw.as_bytes()).await;
            });
        }
    });

    (base_url, recorded)
}

fn anthropic_text_sse(text: &str) -> String {
    format!(
        "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_1\",\"model\":\"claude-sonnet-4-5\",\"usage\":{{\"input_tokens\":10,\"output_tokens\":0}}}}}}\n\n\
         event: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\n\
         event: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"text_delta\",\"text\":\"{text}\"}}}}\n\n\
         event: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n\
         event: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"end_turn\"}},\"usage\":{{\"output_tokens\":5}}}}\n\n\
         event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n"
    )
}

fn openai_chat_text_sse(model: &str, text: &str) -> String {
    format!(
        "data: {{\"id\":\"chatcmpl_1\",\"model\":\"{model}\",\"choices\":[{{\"index\":0,\"delta\":{{\"role\":\"assistant\",\"content\":\"{text}\"}},\"finish_reason\":null}}]}}\n\n\
         data: {{\"id\":\"chatcmpl_1\",\"model\":\"{model}\",\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"stop\"}}],\"usage\":{{\"prompt_tokens\":12,\"completion_tokens\":4,\"total_tokens\":16}}}}\n\n\
         data: [DONE]\n\n"
    )
}

fn openai_responses_text_sse(model: &str, text: &str) -> String {
    format!(
        "event: response.created\ndata: {{\"type\":\"response.created\",\"response\":{{\"id\":\"resp_1\",\"model\":\"{model}\",\"status\":\"in_progress\"}}}}\n\n\
         event: response.output_item.added\ndata: {{\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[]}}}}\n\n\
         event: response.output_text.delta\ndata: {{\"type\":\"response.output_text.delta\",\"output_index\":0,\"content_index\":0,\"delta\":\"{text}\"}}\n\n\
         event: response.output_item.done\ndata: {{\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[{{\"type\":\"output_text\",\"text\":\"{text}\"}}]}}}}\n\n\
         event: response.completed\ndata: {{\"type\":\"response.completed\",\"response\":{{\"id\":\"resp_1\",\"model\":\"{model}\",\"status\":\"completed\",\"usage\":{{\"input_tokens\":12,\"output_tokens\":4,\"total_tokens\":16}}}}}}\n\n"
    )
}

fn make_event_collector() -> (
    Channel<ChatStreamEnvelope>,
    Arc<Mutex<Vec<ChatStreamEnvelope>>>,
) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let events_clone = Arc::clone(&events);
    let channel = Channel::new(move |body| {
        if let InvokeResponseBody::Json(raw) = body {
            let env: ChatStreamEnvelope =
                serde_json::from_str(&raw).expect("反序列化 ChatStreamEnvelope 失败");
            events_clone.lock().expect("事件锁中毒").push(env);
        }
        Ok(())
    });
    (channel, events)
}

type RecordedBudgetValues = Arc<Mutex<Vec<Option<u64>>>>;

struct RecordingContext {
    inner: ContextBudgetPlugin,
    seen_windows: RecordedBudgetValues,
    seen_max_output_tokens: RecordedBudgetValues,
}

impl RecordingContext {
    fn new() -> (Self, RecordedBudgetValues, RecordedBudgetValues) {
        let seen_windows = Arc::new(Mutex::new(Vec::new()));
        let seen_max_output_tokens = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                inner: ContextBudgetPlugin::default(),
                seen_windows: Arc::clone(&seen_windows),
                seen_max_output_tokens: Arc::clone(&seen_max_output_tokens),
            },
            seen_windows,
            seen_max_output_tokens,
        )
    }
}

impl Context for RecordingContext {
    fn prepare(&self, input: ContextInput) -> BoxFuture<'_, Result<PreparedContext, CoreError>> {
        self.seen_windows
            .lock()
            .expect("seen_windows 锁中毒")
            .push(input.max_context_tokens);
        self.seen_max_output_tokens
            .lock()
            .expect("seen_max_output_tokens 锁中毒")
            .push(input.max_output_tokens);
        self.inner.prepare(input)
    }
}

async fn drain_stream_to_end(mut stream: agent_core::ModelStream) {
    use std::future::poll_fn;
    use std::task::Poll;

    loop {
        let next = poll_fn(|cx| match stream.as_mut().poll_next(cx) {
            Poll::Ready(item) => Poll::Ready(item),
            Poll::Pending => Poll::Pending,
        })
        .await;
        match next {
            Some(Ok(_)) => {}
            Some(Err(err)) => panic!("流式响应意外报错: {err}"),
            None => break,
        }
    }
}

#[tokio::test]
async fn chat_runtime_resolves_and_injects_model_window_across_three_protocols() {
    let tmp = TempDir::new("window-inject");
    let (base_url, _recorded) = spawn_sse_mock_server(vec![
        anthropic_text_sse("a-ok"),
        openai_chat_text_sse("gpt-4", "c-ok"),
        openai_responses_text_sse("gpt-5", "r-ok"),
        openai_chat_text_sse("custom-local-llm", "u-ok"),
    ])
    .await;

    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-ctx-test",
        driver,
    ));
    let (recording_ctx, seen_windows, seen_max_outputs) = RecordingContext::new();
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造 ChatRuntime 失败")
        .with_context(Arc::new(recording_ctx));

    let cases = [
        (
            "p-anth",
            ProtocolKindDto::AnthropicMessages,
            Some(AuthModeDto::ApiKey),
            None,
            "claude-sonnet-4-5",
            200_000u64,
        ),
        (
            "p-chat",
            ProtocolKindDto::OpenAiChatCompletions,
            None,
            Some(true),
            "gpt-4",
            8_192u64,
        ),
        (
            "p-resp",
            ProtocolKindDto::OpenAiResponses,
            None,
            None,
            "gpt-5",
            400_000u64,
        ),
        (
            "p-unk",
            ProtocolKindDto::OpenAiChatCompletions,
            None,
            Some(true),
            "custom-local-llm",
            32_768u64,
        ),
    ];

    for (id, protocol, auth_mode, include_usage, model, _expected_window) in cases {
        runtime
            .save_provider_profile(SaveProviderProfileInput {
                id: id.into(),
                name: id.into(),
                preset: ProviderPresetIdDto::Custom,
                custom: Some(CustomConnectionDto {
                    protocol,
                    base_url: base_url.clone(),
                    auth_mode,
                    include_usage,
                }),
                max_output_tokens: None,
                synced_models: Vec::new(),
                custom_models: vec![model.into()],
                api_key: Some(agent_core::SecretString::new("sk-test-key")),
                clear_api_key: false,
                activate: Some(true),
                preferred_model: Some(model.into()),
            })
            .await
            .expect("保存测试配置失败");

        let (channel, events) = make_event_collector();
        let (_ack, handle) = runtime
            .spawn_message_run(
                SendMessageInput {
                    session_id: None,
                    content: format!("测试模型 {model}"),
                    workspace_root: None,
                },
                channel,
            )
            .await
            .expect("启动对话失败");
        handle.await.expect("后台任务异常退出");

        let finished_ok = events.lock().expect("事件锁中毒").iter().any(|e| {
            matches!(
                e.event,
                ChatStreamEvent::RunFinished {
                    outcome: RunFinishedOutcomeDto::Completed,
                    ..
                }
            )
        });
        assert!(finished_ok, "模型 {model} 应正常完成对话");
    }

    let recorded_windows = seen_windows.lock().expect("seen_windows 锁中毒").clone();
    assert_eq!(
        recorded_windows,
        vec![Some(200_000), Some(8_192), Some(400_000), Some(32_768)]
    );
    let recorded_outputs = seen_max_outputs
        .lock()
        .expect("seen_max_output_tokens 锁中毒")
        .clone();
    assert_eq!(recorded_outputs, vec![Some(32_000), None, None, None]);
}

#[tokio::test]
async fn anthropic_max_tokens_aligns_context_input_and_wire_body_across_effort_and_override() {
    let tmp = TempDir::new("anthropic-max-tokens-invariant");
    let (base_url, recorded) = spawn_sse_mock_server(vec![
        anthropic_text_sse("high-ok"),
        anthropic_text_sse("xhigh-ok"),
        anthropic_text_sse("override-ok"),
    ])
    .await;

    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-ctx-anthropic-max",
        driver,
    ));
    let (recording_ctx, seen_windows, seen_max_outputs) = RecordingContext::new();
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造 ChatRuntime 失败")
        .with_context(Arc::new(recording_ctx));

    // 1. Anthropic 200k 窗口、未填 maxOutputTokens、effort = high -> 32_000。
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "ant-200k".into(),
            name: "Anthropic 200k".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: base_url.clone(),
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: Vec::new(),
            custom_models: vec!["claude-sonnet-4-5".into()],
            api_key: Some(agent_core::SecretString::new("sk-ant-ctx-max")),
            clear_api_key: false,
            activate: Some(true),
            preferred_model: Some("claude-sonnet-4-5".into()),
        })
        .await
        .expect("保存 Anthropic 配置失败");

    runtime
        .set_model_reasoning_effort(SetModelReasoningEffortInput {
            profile_id: "ant-200k".into(),
            model: "claude-sonnet-4-5".into(),
            effort: Some(ReasoningEffortDto::High),
        })
        .await
        .expect("设置 high 档位失败");

    let (ch1, _) = make_event_collector();
    let (_ack1, h1) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "第一轮 high".into(),
                workspace_root: None,
            },
            ch1,
        )
        .await
        .expect("启动 high 运行失败");
    h1.await.expect("high 运行异常退出");

    // 2. 切到 xhigh -> 受 200k * 25% - 1024 = 48_976 封顶，output_config.effort 仍为 xhigh。
    runtime
        .set_model_reasoning_effort(SetModelReasoningEffortInput {
            profile_id: "ant-200k".into(),
            model: "claude-sonnet-4-5".into(),
            effort: Some(ReasoningEffortDto::XHigh),
        })
        .await
        .expect("设置 xhigh 档位失败");

    let (ch2, _) = make_event_collector();
    let (_ack2, h2) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "第二轮 xhigh".into(),
                workspace_root: None,
            },
            ch2,
        )
        .await
        .expect("启动 xhigh 运行失败");
    h2.await.expect("xhigh 运行异常退出");

    // 3. 填 maxOutputTokens = 8192，保留 xhigh -> 发送 8192，output_config.effort 仍为 xhigh。
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "ant-200k".into(),
            name: "Anthropic 200k".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url,
                auth_mode: Some(AuthModeDto::ApiKey),
                include_usage: None,
            }),
            max_output_tokens: Some(8_192),
            synced_models: Vec::new(),
            custom_models: vec!["claude-sonnet-4-5".into()],
            api_key: None,
            clear_api_key: false,
            activate: Some(true),
            preferred_model: Some("claude-sonnet-4-5".into()),
        })
        .await
        .expect("保存 maxOutputTokens 失败");

    let (ch3, _) = make_event_collector();
    let (_ack3, h3) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "第三轮 8192".into(),
                workspace_root: None,
            },
            ch3,
        )
        .await
        .expect("启动 8192 运行失败");
    h3.await.expect("8192 运行异常退出");

    let windows = seen_windows.lock().expect("windows 锁中毒").clone();
    assert_eq!(windows, vec![Some(200_000), Some(200_000), Some(200_000)]);

    let context_outputs = seen_max_outputs.lock().expect("max_outputs 锁中毒").clone();
    assert_eq!(
        context_outputs,
        vec![Some(32_000), Some(48_976), Some(8_192)]
    );

    let reqs = recorded.lock().expect("recorded 锁中毒").clone();
    assert_eq!(reqs.len(), 3);
    for ((req, expected_max), expected_effort) in reqs
        .iter()
        .zip([32_000u64, 48_976, 8_192])
        .zip(["high", "xhigh", "xhigh"])
    {
        let body: Value = serde_json::from_str(&req.body).expect("解析请求 JSON 失败");
        assert_eq!(body["max_tokens"], expected_max);
        assert_eq!(body["thinking"], json!({ "type": "adaptive" }));
        assert_eq!(body["output_config"], json!({ "effort": expected_effort }));
    }
}

#[tokio::test]
async fn pruned_parallel_tool_history_encodes_cleanly_across_all_three_providers() {
    let plugin = ContextBudgetPlugin::new(ContextBudgetConfig::default());
    let tools = vec![ToolDefinition {
        name: "file_read".into(),
        description: "读取文件内容".into(),
        input_schema: json!({
            "type": "object",
            "properties": { "path": { "type": "string" } },
            "required": ["path"]
        }),
        strict: None,
    }];

    // 构造带前导碎片、旧轮次、以及末轮两组并行工具调用（每组 1 Assistant[2 ToolUse] + 2 拆分 Role::Tool，且最新组含超大中英+Emoji 输出）的复杂历史。
    let dirty_history = vec![
        Message {
            role: Role::Assistant,
            content: vec![ContentBlock::Text {
                text: "前导孤立助手消息".into(),
            }],
        },
        Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "orphan_pre".into(),
                content: vec![ToolResultContent::Text("前导孤立结果".into())],
                is_error: false,
            }],
        },
        Message {
            role: Role::User,
            content: vec![ContentBlock::Text {
                text: format!("OLD_TURN {}", "旧轮内容".repeat(100)),
            }],
        },
        Message {
            role: Role::Assistant,
            content: vec![ContentBlock::Text {
                text: format!("OLD_REPLY {}", "旧回复".repeat(100)),
            }],
        },
        Message {
            role: Role::User,
            content: vec![ContentBlock::Text {
                text: "ANCHOR_USER 请并行读取两个配置文件并总结".into(),
            }],
        },
        // 末轮第 1 组并行工具调用（将被裁掉）
        Message {
            role: Role::Assistant,
            content: vec![
                ContentBlock::ToolUse {
                    id: "old_p1".into(),
                    name: "file_read".into(),
                    input: json!({ "path": "old1.toml" }),
                },
                ContentBlock::ToolUse {
                    id: "old_p2".into(),
                    name: "file_read".into(),
                    input: json!({ "path": "old2.toml" }),
                },
            ],
        },
        Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "old_p1".into(),
                content: vec![ToolResultContent::Text("旧工具结果1".repeat(80))],
                is_error: false,
            }],
        },
        Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "old_p2".into(),
                content: vec![ToolResultContent::Text("旧工具结果2".repeat(80))],
                is_error: false,
            }],
        },
        // 末轮第 2 组并行工具调用（拆成 2 条 Role::Tool 返回，且含超大输出触发第 4 阶段 UTF-8 截断）
        Message {
            role: Role::Assistant,
            content: vec![
                ContentBlock::Thinking {
                    text: "读取最新配置".into(),
                    opaque: Some(ReasoningOpaque {
                        protocol: ProtocolKind::AnthropicMessages,
                        payload: "sig_xyz".into(),
                        item_id: None,
                    }),
                },
                ContentBlock::ToolUse {
                    id: "new_p1".into(),
                    name: "file_read".into(),
                    input: json!({ "path": "Cargo.toml" }),
                },
                ContentBlock::ToolUse {
                    id: "new_p2".into(),
                    name: "file_read".into(),
                    input: json!({ "path": "README.md" }),
                },
            ],
        },
        Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "new_p1".into(),
                content: vec![ToolResultContent::Text("短结果 ok".into())],
                is_error: false,
            }],
        },
        Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "new_p2".into(),
                content: vec![ToolResultContent::Text(
                    "超长文档内容\u{1F680}\u{2728}".repeat(160),
                )],
                is_error: false,
            }],
        },
    ];

    // 窗口 800 -> input_budget = 600：裁掉旧轮与旧并行组，并安全截断最新组超大工具输出。
    let prepared = plugin
        .prepare_sync(ContextInput {
            session_id: "tri-proto".into(),
            system: Some("你是严谨的桌面助手".into()),
            history: dirty_history,
            tools: tools.clone(),
            max_context_tokens: Some(800),
            max_output_tokens: None,
        })
        .expect("裁剪失败");

    assert_eq!(prepared.messages.len(), 4);
    assert_eq!(prepared.messages[0].role, Role::User);
    let serialized = serde_json::to_string(&prepared.messages).expect("序列化失败");
    assert!(!serialized.contains("OLD_TURN"));
    assert!(!serialized.contains("old_p1"));
    assert!(serialized.contains("new_p1"));
    assert!(serialized.contains("new_p2"));
    assert!(matches!(
        &prepared.messages[2].content[0],
        ContentBlock::ToolResult {
            tool_use_id,
            content,
            ..
        } if tool_use_id == "new_p1"
            && matches!(content.first(), Some(ToolResultContent::Text(t)) if t == "短结果 ok")
    ));
    let ContentBlock::ToolResult {
        tool_use_id,
        content,
        ..
    } = &prepared.messages[3].content[0]
    else {
        panic!("第 4 条应为 new_p2 的 ToolResult");
    };
    assert_eq!(tool_use_id, "new_p2");
    let ToolResultContent::Text(truncated_text) = &content[0] else {
        panic!("new_p2 应保留截断后的文本");
    };
    assert!(
        truncated_text.ends_with(TRUNCATION_NOTICE)
            || truncated_text.ends_with(COMPACT_TRUNCATION_NOTICE),
        "超长工具输出应以截断提示结尾，实际结尾={:?}",
        truncated_text
            .chars()
            .rev()
            .take(24)
            .collect::<String>()
            .chars()
            .rev()
            .collect::<String>()
    );

    let (base_url, recorded) = spawn_sse_mock_server(vec![
        anthropic_text_sse("anth-done"),
        openai_chat_text_sse("gpt-4o", "chat-done"),
        openai_responses_text_sse("gpt-5", "resp-done"),
    ])
    .await;

    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-tri-test",
        driver,
    ));
    creds
        .set_secret("tri-key", agent_core::SecretString::new("sk-tri-test"))
        .await
        .expect("写入测试密钥失败");

    let base_request = ModelRequest {
        model: "claude-sonnet-4-5".into(),
        system: prepared.system.clone(),
        messages: prepared.messages.clone(),
        tools: tools.clone(),
        max_tokens: Some(512),
        temperature: None,
        stop_sequences: Vec::new(),
        reasoning: None,
    };

    // 1) Anthropic Messages
    let anth = AnthropicProvider::with_client(
        AnthropicConfig {
            provider_id: "anth".into(),
            base_url: base_url.clone(),
            credential_key: "tri-key".into(),
            ..AnthropicConfig::default()
        },
        Arc::clone(&creds) as Arc<dyn agent_core::CredentialStore>,
        no_proxy_client(),
    );
    let cancel = CancelSource::new();
    let stream = anth
        .stream(base_request.clone(), cancel.token())
        .await
        .expect("Anthropic 编码与请求必须成功");
    drain_stream_to_end(stream).await;

    // 2) OpenAI Chat Completions
    let mut chat_req = base_request.clone();
    chat_req.model = "gpt-4o".into();
    let chat = OpenAiChatProvider::with_client(
        OpenAiChatConfig {
            provider_id: "chat".into(),
            base_url: base_url.clone(),
            credential_key: "tri-key".into(),
            ..OpenAiChatConfig::default()
        },
        Arc::clone(&creds) as Arc<dyn agent_core::CredentialStore>,
        no_proxy_client(),
    );
    let stream = chat
        .stream(chat_req, cancel.token())
        .await
        .expect("OpenAI Chat 编码与请求必须成功");
    drain_stream_to_end(stream).await;

    // 3) OpenAI Responses
    let mut resp_req = base_request;
    resp_req.model = "gpt-5".into();
    let resp = OpenAiResponsesProvider::with_client(
        OpenAiResponsesConfig {
            provider_id: "resp".into(),
            base_url,
            credential_key: "tri-key".into(),
            ..OpenAiResponsesConfig::default()
        },
        creds as Arc<dyn agent_core::CredentialStore>,
        no_proxy_client(),
    );
    let stream = resp
        .stream(resp_req, cancel.token())
        .await
        .expect("OpenAI Responses 编码与请求必须成功");
    drain_stream_to_end(stream).await;

    let reqs = recorded.lock().expect("记录锁中毒");
    assert_eq!(reqs.len(), 3);

    // 验证 Anthropic 线格式：首条必为 user，tool_use 与 tool_result ID 一一配对。
    let anth_json: Value = serde_json::from_str(&reqs[0].body).expect("解析 Anthropic 请求体失败");
    let anth_msgs = anth_json["messages"].as_array().expect("messages 数组");
    assert_eq!(anth_msgs[0]["role"], "user");
    let anth_use_ids: HashSet<&str> = anth_msgs[1]["content"]
        .as_array()
        .expect("assistant content")
        .iter()
        .filter(|b| b["type"] == "tool_use")
        .filter_map(|b| b["id"].as_str())
        .collect();
    let anth_res_ids: HashSet<&str> = anth_msgs[2]["content"]
        .as_array()
        .expect("tool_result user content")
        .iter()
        .filter(|b| b["type"] == "tool_result")
        .filter_map(|b| b["tool_use_id"].as_str())
        .collect();
    assert_eq!(anth_use_ids, HashSet::from(["new_p1", "new_p2"]));
    assert_eq!(anth_res_ids, anth_use_ids);

    // 验证 OpenAI Chat 线格式：assistant.tool_calls 与后续 role=tool 的 tool_call_id 一一配对。
    let chat_json: Value = serde_json::from_str(&reqs[1].body).expect("解析 Chat 请求体失败");
    let chat_msgs = chat_json["messages"].as_array().expect("messages 数组");
    let chat_use_ids: HashSet<&str> = chat_msgs
        .iter()
        .filter(|m| m["role"] == "assistant")
        .flat_map(|m| m["tool_calls"].as_array().into_iter().flatten())
        .filter_map(|tc| tc["id"].as_str())
        .collect();
    let chat_res_ids: HashSet<&str> = chat_msgs
        .iter()
        .filter(|m| m["role"] == "tool")
        .filter_map(|m| m["tool_call_id"].as_str())
        .collect();
    assert_eq!(chat_use_ids, HashSet::from(["new_p1", "new_p2"]));
    assert_eq!(chat_res_ids, chat_use_ids);

    // 验证 OpenAI Responses 线格式：function_call 与 function_call_output 的 call_id 一一配对。
    let resp_json: Value = serde_json::from_str(&reqs[2].body).expect("解析 Responses 请求体失败");
    let resp_input = resp_json["input"].as_array().expect("input 数组");
    let resp_call_ids: HashSet<&str> = resp_input
        .iter()
        .filter(|item| item["type"] == "function_call")
        .filter_map(|item| item["call_id"].as_str())
        .collect();
    let resp_out_ids: HashSet<&str> = resp_input
        .iter()
        .filter(|item| item["type"] == "function_call_output")
        .filter_map(|item| item["call_id"].as_str())
        .collect();
    assert_eq!(resp_call_ids, HashSet::from(["new_p1", "new_p2"]));
    assert_eq!(resp_out_ids, resp_call_ids);
}

#[tokio::test]
async fn chat_runtime_with_sqlite_trims_outbound_request_but_retains_full_history_and_opaque() {
    let tmp = TempDir::new("sqlite-retain");
    let (base_url, recorded) =
        spawn_sse_mock_server(vec![openai_chat_text_sse("gpt-4", "最新一轮回答")]).await;

    let storage = Arc::new(SqliteStorage::open(tmp.db_path()).expect("打开 SQLite 失败"));
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-sqlite-ctx",
        driver,
    ));
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造 ChatRuntime 失败")
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>);

    // 使用默认 ContextBudgetPlugin 与 gpt-4（窗口 8_192 -> 25% 封顶预留 2_048 -> 输入预算 6_144）。
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "openai-gpt4".into(),
            name: "OpenAI GPT-4".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::OpenAiChatCompletions,
                base_url,
                auth_mode: None,
                include_usage: Some(true),
            }),
            max_output_tokens: None,
            synced_models: Vec::new(),
            custom_models: vec!["gpt-4".into()],
            api_key: Some(agent_core::SecretString::new("sk-gpt4-test")),
            clear_api_key: false,
            activate: Some(true),
            preferred_model: Some("gpt-4".into()),
        })
        .await
        .expect("保存 GPT-4 配置失败");

    // 预置会话及两轮超长中文历史（总计超过 6_144 tokens），第 1 轮附带 ReasoningOpaque。
    let session_id = "sess_sqlite_trim";
    storage
        .create_session(SessionRecord {
            id: session_id.into(),
            title: "长历史测试".into(),
            model: Some("gpt-4".into()),
            created_at_ms: 1000,
            updated_at_ms: 1000,
            workspace_root: None,
        })
        .await
        .expect("创建测试会话失败");

    let expected_opaque = ReasoningOpaque {
        protocol: ProtocolKind::AnthropicMessages,
        payload: "sig_persisted_opaque_token_12345".into(),
        item_id: Some("rs_keep_me".into()),
    };

    let seed_messages = vec![
        StoredMessage {
            id: "m1".into(),
            session_id: session_id.into(),
            seq: 1,
            created_at_ms: 1001,
            message: Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: format!("TURN1_OLD_MARKER {}", "第一轮中文历史消息".repeat(250)),
                }],
            },
        },
        StoredMessage {
            id: "m2".into(),
            session_id: session_id.into(),
            seq: 2,
            created_at_ms: 1002,
            message: Message {
                role: Role::Assistant,
                content: vec![
                    ContentBlock::Thinking {
                        text: "第一轮隐藏思考".into(),
                        opaque: Some(expected_opaque.clone()),
                    },
                    ContentBlock::Text {
                        text: format!("TURN1_REPLY_MARKER {}", "第一轮中文助手回复".repeat(250)),
                    },
                ],
            },
        },
        StoredMessage {
            id: "m3".into(),
            session_id: session_id.into(),
            seq: 3,
            created_at_ms: 1003,
            message: Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: format!("TURN2_RECENT_MARKER {}", "第二轮近期问题".repeat(120)),
                }],
            },
        },
        StoredMessage {
            id: "m4".into(),
            session_id: session_id.into(),
            seq: 4,
            created_at_ms: 1004,
            message: Message {
                role: Role::Assistant,
                content: vec![ContentBlock::Text {
                    text: format!("TURN2_REPLY_MARKER {}", "第二轮近期回复".repeat(120)),
                }],
            },
        },
    ];
    storage
        .append_messages(session_id, &seed_messages)
        .await
        .expect("写入初始历史失败");

    let (channel, events) = make_event_collector();
    let (_ack, handle) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: Some(session_id.into()),
                content: "TURN3_CURRENT_MARKER 请只回答最新问题".into(),
                workspace_root: None,
            },
            channel,
        )
        .await
        .expect("发起第 3 轮对话失败");
    handle.await.expect("后台任务异常退出");

    assert!(events.lock().expect("事件锁中毒").iter().any(|e| {
        matches!(
            e.event,
            ChatStreamEvent::RunFinished {
                outcome: RunFinishedOutcomeDto::Completed,
                ..
            }
        )
    }));

    // 1) 发往 mock provider 的 HTTP 请求体必须已裁掉第 1 轮，同时保留第 2、3 轮。
    let reqs = recorded.lock().expect("记录锁中毒").clone();
    assert_eq!(reqs.len(), 1);
    let sent_body = &reqs[0].body;
    assert!(
        !sent_body.contains("TURN1_OLD_MARKER"),
        "最早轮次应已按 gpt-4 8192 窗口裁去"
    );
    assert!(!sent_body.contains("TURN1_REPLY_MARKER"));
    assert!(sent_body.contains("TURN2_RECENT_MARKER"));
    assert!(sent_body.contains("TURN3_CURRENT_MARKER"));

    // 2) `get_session_detail` 仍完整返回全部 3 轮（6 条用户/助手消息）。
    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: session_id.into(),
        })
        .await
        .expect("查询会话详情失败");
    assert_eq!(detail.messages.len(), 6);
    assert!(detail.messages[0].content.contains("TURN1_OLD_MARKER"));
    assert!(detail.messages[4].content.contains("TURN3_CURRENT_MARKER"));
    assert_eq!(detail.messages[5].content, "最新一轮回答");

    // 3) 底层 `SqliteStorage::load_messages` 仍完整保留全部 6 条原始 IR 消息与 `ReasoningOpaque`。
    let stored = storage
        .load_messages(session_id)
        .await
        .expect("读取 SQLite 原始消息失败");
    assert_eq!(stored.len(), 6);
    let has_persisted_opaque = stored[1].message.content.iter().any(|block| {
        matches!(
            block,
            ContentBlock::Thinking {
                opaque: Some(op),
                ..
            } if op == &expected_opaque
        )
    });
    assert!(
        has_persisted_opaque,
        "裁剪不得修改或丢失持久化层中保存的 ReasoningOpaque"
    );
}
