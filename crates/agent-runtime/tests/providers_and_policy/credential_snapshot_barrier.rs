use std::sync::Arc;
use std::time::Duration;

use agent_core::{
    BoxFuture, CancelToken, CompactionHookContext, CompactionHookDecision, ContentBlock, CoreError,
    CredentialStore, Hook, Message, Role, SecretString, SessionRecord, StoredMessage, Tool,
    ToolCallContext, ToolDefinition, ToolOutput, ToolProgress, ToolResultContent,
};
use agent_runtime::{
    AuthModeDto, ChatRuntime, ChatStreamEvent, CompactSessionInput, CompactSessionOutcomeDto,
    CustomConnectionDto, DeleteProviderProfileInput, IpcErrorCode, ProtocolKindDto,
    ProviderPresetIdDto, RunFinishedOutcomeDto, SendMessageInput, SyncProviderModelsInput,
    profile_credential_key,
};
use serde_json::json;
use tokio::sync::Notify;

use crate::common::http_mock::{
    MockReply, anthropic_sse_text, anthropic_sse_tool_use, capture_channel, json_ok_http_response,
    openai_chat_sse_text, spawn_http_server,
};
use crate::common::no_proxy_client;

use super::support::{
    GatedCredentialStore, custom_anthropic_profile_input, custom_chat_profile_input, temp_dir,
};

async fn seed_two_turn_session(runtime: &ChatRuntime, sid: &str, model: &str) {
    let storage = runtime.storage();
    storage
        .create_session(SessionRecord {
            id: sid.into(),
            title: "跨源快照测试会话".into(),
            model: Some(model.into()),
            workspace_root: None,
            approval_mode: agent_core::ApprovalMode::default(),
            created_at_ms: 1_000,
            updated_at_ms: 2_000,
        })
        .await
        .expect("创建测试会话失败");
    storage
        .append_messages(
            sid,
            &[
                StoredMessage {
                    id: format!("{sid}:msg:0"),
                    session_id: sid.into(),
                    seq: 0,
                    message: Message {
                        role: Role::User,
                        content: vec![ContentBlock::Text {
                            text: "第一轮用户输入".into(),
                        }],
                    },
                    created_at_ms: 1_100,
                },
                StoredMessage {
                    id: format!("{sid}:msg:1"),
                    session_id: sid.into(),
                    seq: 1,
                    message: Message {
                        role: Role::Assistant,
                        content: vec![ContentBlock::Text {
                            text: "第一轮助手完整分析结论".into(),
                        }],
                    },
                    created_at_ms: 1_200,
                },
                StoredMessage {
                    id: format!("{sid}:msg:2"),
                    session_id: sid.into(),
                    seq: 2,
                    message: Message {
                        role: Role::User,
                        content: vec![ContentBlock::Text {
                            text: "第二轮用户输入".into(),
                        }],
                    },
                    created_at_ms: 1_300,
                },
                StoredMessage {
                    id: format!("{sid}:msg:3"),
                    session_id: sid.into(),
                    seq: 3,
                    message: Message {
                        role: Role::Assistant,
                        content: vec![ContentBlock::Text {
                            text: "第二轮助手回答".into(),
                        }],
                    },
                    created_at_ms: 1_400,
                },
            ],
        )
        .await
        .expect("写入测试消息失败");
}

struct MutateKeyTool {
    creds: Arc<dyn CredentialStore>,
    credential_key: String,
    new_secret: String,
}

impl Tool for MutateKeyTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "mutate_key".into(),
            description: "在工具阶段覆写全局凭据以验证回合快照隔离".into(),
            input_schema: json!({ "type": "object" }),
            strict: None,
        }
    }

    fn execute(
        &self,
        _call: ToolCallContext,
        _cancel: CancelToken,
        _progress: ToolProgress,
    ) -> BoxFuture<'_, Result<ToolOutput, CoreError>> {
        let creds = Arc::clone(&self.creds);
        let key = self.credential_key.clone();
        let next = self.new_secret.clone();
        Box::pin(async move {
            creds.set_secret(&key, SecretString::new(next)).await?;
            Ok(ToolOutput {
                content: vec![ToolResultContent::Text("key mutated".into())],
                is_error: false,
                display_text: None,
            })
        })
    }
}

struct MutateKeyBeforeCompactHook {
    creds: Arc<dyn CredentialStore>,
    credential_key: String,
    new_secret: String,
}

impl Hook for MutateKeyBeforeCompactHook {
    fn before_compact<'a>(
        &'a self,
        _ctx: &'a mut CompactionHookContext,
    ) -> BoxFuture<'a, Result<CompactionHookDecision, CoreError>> {
        let creds = Arc::clone(&self.creds);
        let key = self.credential_key.clone();
        let next = self.new_secret.clone();
        Box::pin(async move {
            creds.set_secret(&key, SecretString::new(next)).await?;
            Ok(CompactionHookDecision::Continue)
        })
    }
}

#[tokio::test]
async fn send_message_write_lock_barrier_blocks_cross_origin_toctou() {
    let tmp = temp_dir("t102-send-toctou");
    let creds = Arc::new(GatedCredentialStore::default());
    let runtime = Arc::new(
        ChatRuntime::with_components(
            tmp.config_dir(),
            Arc::clone(&creds) as Arc<dyn CredentialStore>,
            no_proxy_client(),
        )
        .unwrap(),
    );

    let (old_url, old_reqs) = spawn_http_server(vec![MockReply::sse(openai_chat_sse_text(
        "deepseek-chat",
        "should-not-hit",
    ))])
    .await;
    let (new_url, new_reqs) = spawn_http_server(vec![]).await;

    let mut initial = custom_chat_profile_input(
        "send-race",
        "对话并发测试",
        old_url.clone(),
        &["deepseek-chat"],
        &[],
        Some("sk-old-send-key"),
    );
    initial.activate = Some(true);
    initial.preferred_model = Some("deepseek-chat".into());
    runtime.save_provider_profile(initial).await.unwrap();

    let race_key = profile_credential_key("send-race");
    let set_written = Arc::new(Notify::new());
    let set_release = Arc::new(Notify::new());
    let get_done = Arc::new(Notify::new());
    creds.arm_set_block_after_write(
        &race_key,
        Arc::clone(&set_written),
        Arc::clone(&set_release),
    );
    creds.arm_get_done(&race_key, Arc::clone(&get_done));

    let rt_save = Arc::clone(&runtime);
    let save_task = tokio::spawn(async move {
        let mut updated = custom_chat_profile_input(
            "send-race",
            "切到新主机",
            new_url,
            &["deepseek-chat"],
            &[],
            Some("sk-new-send-secret"),
        );
        updated.activate = Some(true);
        updated.preferred_model = Some("deepseek-chat".into());
        rt_save.save_provider_profile(updated).await
    });
    tokio::time::timeout(Duration::from_secs(2), set_written.notified())
        .await
        .expect("save_provider_profile 应已写新密钥并挂起");

    let rt_send = Arc::clone(&runtime);
    let (sink, _cap) = capture_channel(None);
    let send_task = tokio::spawn(async move {
        rt_send
            .send_message(
                SendMessageInput {
                    session_id: None,
                    content: "不应把新密钥发往旧地址".into(),
                    workspace_root: None,
                    approval_mode: None,
                    ..Default::default()
                },
                sink,
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), get_done.notified())
        .await
        .expect("send_message 应已读出新密钥并进入写锁屏障");

    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(
        !send_task.is_finished(),
        "写锁释放前 send_message 必须停在屏障后，不得放行请求"
    );
    assert!(
        old_reqs.lock().unwrap().is_empty(),
        "屏障阻断前绝不能向旧 base_url 发起任何请求"
    );

    set_release.notify_waiters();
    save_task.await.unwrap().unwrap();
    let err = send_task
        .await
        .unwrap()
        .expect_err("并发改源必须被写锁屏障拦截");
    assert_eq!(err.code, IpcErrorCode::InvalidInput);
    assert!(old_reqs.lock().unwrap().is_empty());
    assert!(new_reqs.lock().unwrap().is_empty());
    assert!(
        runtime.list_sessions().await.unwrap().is_empty(),
        "拦截失败时绝不能创建空会话"
    );

    // 读密钥挂起期间被并发删除配置：必须报配置变更冲突而非 MissingApiKey，且不建会话、不发请求。
    let mut del_profile = custom_anthropic_profile_input(
        "send-del",
        "读密钥期删除",
        old_url,
        AuthModeDto::ApiKey,
        &["claude-sonnet-4-5"],
        &[],
        Some("sk-ant-del"),
    );
    del_profile.activate = Some(true);
    del_profile.preferred_model = Some("claude-sonnet-4-5".into());
    runtime.save_provider_profile(del_profile).await.unwrap();

    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    creds.arm_get_block(
        &profile_credential_key("send-del"),
        false,
        Arc::clone(&entered),
        Arc::clone(&release),
    );
    let rt_del_send = Arc::clone(&runtime);
    let (sink_del, _cap_del) = capture_channel(None);
    let del_send_task = tokio::spawn(async move {
        rt_del_send
            .send_message(
                SendMessageInput {
                    session_id: None,
                    content: "并发删除不应漏发".into(),
                    workspace_root: None,
                    approval_mode: None,
                    ..Default::default()
                },
                sink_del,
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), entered.notified())
        .await
        .unwrap();
    runtime
        .delete_provider_profile(DeleteProviderProfileInput {
            profile_id: "send-del".into(),
        })
        .await
        .unwrap();
    release.notify_waiters();
    let del_err = del_send_task
        .await
        .unwrap()
        .expect_err("并发删除配置必须报冲突");
    assert_eq!(del_err.code, IpcErrorCode::InvalidInput);
    assert!(old_reqs.lock().unwrap().is_empty());
    assert!(runtime.list_sessions().await.unwrap().is_empty());
}

#[tokio::test]
async fn compact_session_write_lock_barrier_blocks_cross_origin_toctou() {
    let tmp = temp_dir("t102-compact-toctou");
    let creds = Arc::new(GatedCredentialStore::default());
    let runtime = Arc::new(
        ChatRuntime::with_components(
            tmp.config_dir(),
            Arc::clone(&creds) as Arc<dyn CredentialStore>,
            no_proxy_client(),
        )
        .unwrap(),
    );

    let (old_url, old_reqs) = spawn_http_server(vec![MockReply::sse(openai_chat_sse_text(
        "deepseek-chat",
        "<summary>should-not-hit</summary>",
    ))])
    .await;
    let (new_url, new_reqs) = spawn_http_server(vec![]).await;

    let mut initial = custom_chat_profile_input(
        "cmp-race",
        "压缩并发测试",
        old_url,
        &["deepseek-chat"],
        &[],
        Some("sk-old-cmp-key"),
    );
    initial.activate = Some(true);
    initial.preferred_model = Some("deepseek-chat".into());
    runtime.save_provider_profile(initial).await.unwrap();
    seed_two_turn_session(&runtime, "sess-cmp-race", "deepseek-chat").await;

    let race_key = profile_credential_key("cmp-race");
    let set_written = Arc::new(Notify::new());
    let set_release = Arc::new(Notify::new());
    let get_done = Arc::new(Notify::new());
    creds.arm_set_block_after_write(
        &race_key,
        Arc::clone(&set_written),
        Arc::clone(&set_release),
    );
    creds.arm_get_done(&race_key, Arc::clone(&get_done));

    let rt_save = Arc::clone(&runtime);
    let save_task = tokio::spawn(async move {
        let mut updated = custom_chat_profile_input(
            "cmp-race",
            "切到新主机",
            new_url,
            &["deepseek-chat"],
            &[],
            Some("sk-new-cmp-secret"),
        );
        updated.activate = Some(true);
        updated.preferred_model = Some("deepseek-chat".into());
        rt_save.save_provider_profile(updated).await
    });
    tokio::time::timeout(Duration::from_secs(2), set_written.notified())
        .await
        .expect("save_provider_profile 应已写新密钥并挂起");

    let rt_cmp = Arc::clone(&runtime);
    let cmp_task = tokio::spawn(async move {
        rt_cmp
            .compact_session(CompactSessionInput {
                session_id: "sess-cmp-race".into(),
                focus: None,
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), get_done.notified())
        .await
        .expect("compact_session 应已读出新密钥并进入写锁屏障");

    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(
        !cmp_task.is_finished(),
        "写锁释放前 compact_session 必须停在屏障后"
    );
    assert!(
        old_reqs.lock().unwrap().is_empty(),
        "屏障阻断前绝不能向旧 base_url 发起压缩请求"
    );

    set_release.notify_waiters();
    save_task.await.unwrap().unwrap();
    let err = cmp_task
        .await
        .unwrap()
        .expect_err("并发改源必须被写锁屏障拦截");
    assert_eq!(err.code, IpcErrorCode::InvalidInput);
    assert!(old_reqs.lock().unwrap().is_empty());
    assert!(new_reqs.lock().unwrap().is_empty());
}

#[tokio::test]
async fn send_message_and_compact_freeze_credential_snapshot_across_key_overwrite() {
    let tmp = temp_dir("t102-freeze-turn");
    let creds = Arc::new(GatedCredentialStore::default());
    let key_name = profile_credential_key("freeze-ant");

    let (server_url, reqs) = spawn_http_server(vec![
        MockReply::sse(anthropic_sse_tool_use("tu-1", "mutate_key", json!({}))),
        MockReply::sse(anthropic_sse_text("Step 1 应仍使用旧密钥快照")),
        MockReply::sse(anthropic_sse_text("<summary>压缩使用冻结快照</summary>")),
    ])
    .await;

    let mutate_tool: Arc<dyn Tool> = Arc::new(MutateKeyTool {
        creds: Arc::clone(&creds) as Arc<dyn CredentialStore>,
        credential_key: key_name.clone(),
        new_secret: "sk-overwritten-mid-turn".into(),
    });
    let mutate_compact_hook: Arc<dyn Hook> = Arc::new(MutateKeyBeforeCompactHook {
        creds: Arc::clone(&creds) as Arc<dyn CredentialStore>,
        credential_key: key_name.clone(),
        new_secret: "sk-overwritten-mid-compact".into(),
    });
    let runtime = ChatRuntime::with_components(
        tmp.config_dir(),
        Arc::clone(&creds) as Arc<dyn CredentialStore>,
        no_proxy_client(),
    )
    .unwrap()
    .with_tools(vec![mutate_tool])
    .with_hooks(vec![mutate_compact_hook]);

    let mut profile = custom_anthropic_profile_input(
        "freeze-ant",
        "长回合快照验证",
        server_url,
        AuthModeDto::Bearer,
        &["claude-sonnet-4-5"],
        &[],
        Some("sk-initial-turn-snapshot"),
    );
    profile.activate = Some(true);
    profile.preferred_model = Some("claude-sonnet-4-5".into());
    runtime.save_provider_profile(profile).await.unwrap();

    // 1. send_message：Step 0 -> MutateKeyTool 覆写全局钥匙串 -> Step 1 必须仍携带启动时冻结的旧密钥。
    let (sink, cap) = capture_channel(None);
    let _ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "触发两步工具调用验证密钥快照冻结".into(),
                workspace_root: None,
                approval_mode: Some(agent_runtime::ApprovalMode::FullAuto),
                ..Default::default()
            },
            sink,
        )
        .await
        .unwrap();
    let events = cap.wait_finished().await;
    let outcome = events.iter().find_map(|env| match env.event {
        ChatStreamEvent::RunFinished { outcome, .. } => Some(outcome),
        _ => None,
    });
    assert_eq!(outcome, Some(RunFinishedOutcomeDto::Completed));
    {
        let recorded = reqs.lock().unwrap();
        assert_eq!(recorded.len(), 2, "应产生 Step 0 与 Step 1 两次请求");
        assert_eq!(
            recorded[0].headers.get("authorization").map(String::as_str),
            Some("Bearer sk-initial-turn-snapshot"),
            "Step 0 必须使用启动时冻结密钥"
        );
        assert_eq!(
            recorded[1].headers.get("authorization").map(String::as_str),
            Some("Bearer sk-initial-turn-snapshot"),
            "Step 1 必须继续使用本轮冻结快照，绝不读取被工具阶段覆写的新密钥"
        );
    }
    assert_eq!(
        creds
            .get_secret(&key_name)
            .await
            .unwrap()
            .map(|s| s.expose().to_owned()),
        Some("sk-overwritten-mid-turn".to_owned()),
        "全局钥匙串确实已被覆写"
    );

    // 2. compact_session：before_compact 钩子覆写全局钥匙串后，本次压缩请求仍须使用启动时冻结的密钥快照。
    seed_two_turn_session(&runtime, "sess-cmp-freeze", "claude-sonnet-4-5").await;
    let cmp_res = runtime
        .compact_session(CompactSessionInput {
            session_id: "sess-cmp-freeze".into(),
            focus: None,
        })
        .await
        .unwrap();
    assert_eq!(cmp_res.status, CompactSessionOutcomeDto::Compacted);
    {
        let recorded = reqs.lock().unwrap();
        assert_eq!(recorded.len(), 3);
        assert_eq!(
            recorded[2].headers.get("authorization").map(String::as_str),
            Some("Bearer sk-overwritten-mid-turn"),
            "compact_session 必须使用启动时冻结的密钥，而非 before_compact 后覆写的新密钥"
        );
    }
    assert_eq!(
        creds
            .get_secret(&key_name)
            .await
            .unwrap()
            .map(|s| s.expose().to_owned()),
        Some("sk-overwritten-mid-compact".to_owned())
    );
}

#[tokio::test]
async fn sync_provider_models_write_lock_barrier_blocks_cross_origin_toctou() {
    let tmp = temp_dir("t102-sync-toctou");
    let creds = Arc::new(GatedCredentialStore::default());
    let runtime = Arc::new(
        ChatRuntime::with_components(
            tmp.config_dir(),
            Arc::clone(&creds) as Arc<dyn CredentialStore>,
            no_proxy_client(),
        )
        .unwrap(),
    );

    let (old_url, old_reqs) = spawn_http_server(vec![MockReply::raw(json_ok_http_response(
        &json!({ "data": [{ "id": "should-not-hit" }] }).to_string(),
    ))])
    .await;
    let (new_url, new_reqs) = spawn_http_server(vec![]).await;

    runtime
        .save_provider_profile(custom_chat_profile_input(
            "sync-race",
            "同步并发测试",
            old_url.clone(),
            &["deepseek-chat"],
            &[],
            Some("sk-old-sync-key"),
        ))
        .await
        .unwrap();

    let race_key = profile_credential_key("sync-race");
    let set_written = Arc::new(Notify::new());
    let set_release = Arc::new(Notify::new());
    let get_done = Arc::new(Notify::new());
    creds.arm_set_block_after_write(
        &race_key,
        Arc::clone(&set_written),
        Arc::clone(&set_release),
    );
    creds.arm_get_done(&race_key, Arc::clone(&get_done));

    let rt_save = Arc::clone(&runtime);
    let save_task = tokio::spawn(async move {
        rt_save
            .save_provider_profile(custom_chat_profile_input(
                "sync-race",
                "切到新主机",
                new_url,
                &["deepseek-chat"],
                &[],
                Some("sk-new-sync-secret"),
            ))
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), set_written.notified())
        .await
        .unwrap();

    let rt_sync = Arc::clone(&runtime);
    let sync_task = tokio::spawn(async move {
        rt_sync
            .sync_provider_models(SyncProviderModelsInput {
                profile_id: Some("sync-race".into()),
                preset: ProviderPresetIdDto::Custom,
                custom: Some(CustomConnectionDto {
                    protocol: ProtocolKindDto::OpenAiChatCompletions,
                    base_url: old_url,
                    auth_mode: None,
                    include_usage: None,
                }),
                api_key: None,
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), get_done.notified())
        .await
        .unwrap();

    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(!sync_task.is_finished());
    assert!(old_reqs.lock().unwrap().is_empty());

    set_release.notify_waiters();
    save_task.await.unwrap().unwrap();
    let err = sync_task.await.unwrap().unwrap_err();
    assert_eq!(err.code, IpcErrorCode::InvalidInput);
    assert_eq!(err.message, "连接配置在同步期间已变更，请重试");
    assert!(old_reqs.lock().unwrap().is_empty());
    assert!(new_reqs.lock().unwrap().is_empty());
}
