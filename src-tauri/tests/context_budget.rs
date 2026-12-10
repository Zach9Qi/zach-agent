//! 桌面壳上下文裁剪集成测试：验证 `ChatRuntime` 装配 `SqliteStorage`、`KeychainCredentialStore` 与
//! `TauriChannelSink` 时，裁剪只影响发往模型的请求体，而 SQLite 持久化层与 `get_session_detail` 完整保留全量历史与 `ReasoningOpaque`。
//! （无头协议编码与窗口注入测试归属 `crates/agent-runtime/tests/context_budget.rs`。）

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use agent_core::{
    ContentBlock, Message, ProtocolKind, ReasoningOpaque, Role, SessionRecord, Storage,
    StoredMessage,
};
use agent_runtime::{
    ChatRuntime, ChatStreamEnvelope, ChatStreamEvent, CustomConnectionDto, ProtocolKindDto,
    ProviderPresetIdDto, RunFinishedOutcomeDto, SaveProviderProfileInput, SendMessageInput,
    SessionIdInput, StreamSink,
};
use storage_sqlite::SqliteStorage;
use tauri::ipc::{Channel, InvokeResponseBody};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use zach_agent_lib::{KeychainCredentialStore, TauriChannelSink};

use super::common::{MemoryDriver, TempDir, no_proxy_client};

fn temp_dir(tag: &str) -> TempDir {
    TempDir::uncreated("ctx-budget", tag, Some("config"))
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

fn openai_chat_text_sse(model: &str, text: &str) -> String {
    format!(
        "data: {{\"id\":\"chatcmpl_1\",\"model\":\"{model}\",\"choices\":[{{\"index\":0,\"delta\":{{\"role\":\"assistant\",\"content\":\"{text}\"}},\"finish_reason\":null}}]}}\n\n\
         data: {{\"id\":\"chatcmpl_1\",\"model\":\"{model}\",\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"stop\"}}],\"usage\":{{\"prompt_tokens\":12,\"completion_tokens\":4,\"total_tokens\":16}}}}\n\n\
         data: [DONE]\n\n"
    )
}

fn make_event_collector() -> (Arc<dyn StreamSink>, Arc<Mutex<Vec<ChatStreamEnvelope>>>) {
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
    (Arc::new(TauriChannelSink::new(channel)), events)
}

#[tokio::test]
async fn chat_runtime_with_sqlite_trims_outbound_request_but_retains_full_history_and_opaque() {
    let tmp = temp_dir("sqlite-retain");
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

    let (sink, events) = make_event_collector();
    let (_ack, handle) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: Some(session_id.into()),
                content: "TURN3_CURRENT_MARKER 请只回答最新问题".into(),
                workspace_root: None,
            },
            sink,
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
