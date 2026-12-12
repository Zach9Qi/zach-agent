//! 桌面壳上下文裁剪集成测试：验证 `ChatRuntime` 装配 `SqliteStorage`、`KeychainCredentialStore` 与
//! `TauriChannelSink` 时，裁剪只影响发往模型的请求体，而 SQLite 持久化层与 `get_session_detail` 完整保留全量历史与 `ReasoningOpaque`。
//! （无头协议编码与窗口注入测试归属 `crates/agent-runtime/tests/context_budget.rs`。）

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use agent_core::{
    ContentBlock, Message, ProtocolKind, ReasoningOpaque, Role, SessionRecord, Storage,
    StoredMessage,
};
use agent_runtime::{
    ChatRuntime, ChatStreamEnvelope, ChatStreamEvent, CustomConnectionDto, ModelOverrideDto,
    ProtocolKindDto, ProviderPresetIdDto, RunFinishedOutcomeDto, SaveProviderProfileInput,
    SendMessageInput, SessionIdInput, SetCompactionSettingsInput, StreamSink,
};
use storage_sqlite::SqliteStorage;
use tauri::ipc::{Channel, InvokeResponseBody};
use zach_agent_lib::{KeychainCredentialStore, TauriChannelSink};

use super::common::http_mock::{openai_chat_sse_text, spawn_sse_server};
use super::common::{MemoryDriver, TempDir, no_proxy_client};

fn temp_dir(tag: &str) -> TempDir {
    TempDir::uncreated("ctx-budget", tag, Some("config"))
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

async fn seed_two_long_turns_with_opaque(
    storage: &SqliteStorage,
    session_id: &str,
) -> ReasoningOpaque {
    storage
        .create_session(SessionRecord {
            id: session_id.into(),
            title: "长历史测试".into(),
            model: Some("gpt-4".into()),
            created_at_ms: 1000,
            updated_at_ms: 1000,
            workspace_root: None,
            approval_mode: Default::default(),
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
    expected_opaque
}

#[tokio::test]
async fn chat_runtime_with_sqlite_trims_outbound_request_but_retains_full_history_and_opaque() {
    let tmp = temp_dir("sqlite-retain");
    let (base_url, recorded) =
        spawn_sse_server(vec![openai_chat_sse_text("gpt-4", "最新一轮回答")]).await;

    let storage = Arc::new(SqliteStorage::open(tmp.db_path()).expect("打开 SQLite 失败"));
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-sqlite-ctx",
        driver,
    ));
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造 ChatRuntime 失败")
        .with_storage(Arc::clone(&storage) as Arc<dyn Storage>);

    // 使用默认 ContextManagerPlugin 并通过 modelOverrides 显式设定 8_192 窗口（25% 封顶预留 2_048 -> 输入预算 6_144）。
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
            model_overrides: BTreeMap::from([(
                "gpt-4".into(),
                ModelOverrideDto {
                    context_window: Some(8_192),
                    ..ModelOverrideDto::default()
                },
            )]),
        })
        .await
        .expect("保存 GPT-4 配置失败");
    // 关闭步前自动压缩，确保本用例仅隔离验证第 3 层确定性硬裁剪与 ReasoningOpaque 剔除。
    runtime
        .set_compaction_settings(SetCompactionSettingsInput {
            auto_compact_enabled: false,
            auto_compact_threshold_percent: 85,
        })
        .await
        .expect("关闭 autoCompactEnabled 失败");

    // 预置会话及两轮超长中文历史（总计超过 6_144 tokens），第 1 轮附带 ReasoningOpaque。
    let session_id = "sess_sqlite_trim";
    let expected_opaque = seed_two_long_turns_with_opaque(&storage, session_id).await;

    let (sink, events) = make_event_collector();
    let (_ack, handle) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: Some(session_id.into()),
                content: "TURN3_CURRENT_MARKER 请只回答最新问题".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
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
