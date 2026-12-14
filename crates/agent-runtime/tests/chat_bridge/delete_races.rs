use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use agent_core::{
    ApprovalMode, BoxFuture, CoreError, CredentialStore, SecretString, SessionRecord, Storage,
    StoredMessage, TraceEntry,
};
use agent_runtime::{
    AuthModeDto, CancelRunInput, ChatRuntime, InMemoryStorage, IpcErrorCode, SendMessageInput,
    SessionIdInput,
};
use serde_json::json;
use tokio::sync::Notify;

use crate::common::http_mock::{capture_channel, spawn_http_server};
use crate::common::{MemoryDriver, TestCredentialStore, no_proxy_client};

use super::support::{
    TEST_CUSTOM_PROFILE_ID, TEST_MODEL, TEST_PROFILE_NAME, anthropic_profile_input, gated_text_sse,
    make_runtime, temp_dir,
};

struct GatedDeleteStorage {
    inner: InMemoryStorage,
    entered: Arc<Notify>,
    release: Arc<Notify>,
}

impl Storage for GatedDeleteStorage {
    fn create_session(&self, session: SessionRecord) -> BoxFuture<'_, Result<(), CoreError>> {
        self.inner.create_session(session)
    }
    fn get_session<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        self.inner.get_session(session_id)
    }
    fn list_sessions(&self) -> BoxFuture<'_, Result<Vec<SessionRecord>, CoreError>> {
        self.inner.list_sessions()
    }
    fn append_messages<'a>(
        &'a self,
        session_id: &'a str,
        messages: &'a [StoredMessage],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.inner.append_messages(session_id, messages)
    }
    fn load_messages<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<StoredMessage>, CoreError>> {
        self.inner.load_messages(session_id)
    }
    fn append_traces<'a>(
        &'a self,
        session_id: &'a str,
        entries: &'a [TraceEntry],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.inner.append_traces(session_id, entries)
    }
    fn load_traces<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TraceEntry>, CoreError>> {
        self.inner.load_traces(session_id)
    }
    fn rename_session<'a>(
        &'a self,
        session_id: &'a str,
        title: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        self.inner.rename_session(session_id, title)
    }
    fn update_session_workspace<'a>(
        &'a self,
        session_id: &'a str,
        workspace_root: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        self.inner
            .update_session_workspace(session_id, workspace_root)
    }
    fn update_session_approval_mode<'a>(
        &'a self,
        session_id: &'a str,
        mode: ApprovalMode,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        self.inner.update_session_approval_mode(session_id, mode)
    }
    fn update_session_preset<'a>(
        &'a self,
        session_id: &'a str,
        preset_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        self.inner.update_session_preset(session_id, preset_id)
    }
    fn delete_session<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Result<bool, CoreError>> {
        let entered = Arc::clone(&self.entered);
        let release = Arc::clone(&self.release);
        let inner = self.inner.clone();
        let sid = session_id.to_owned();
        Box::pin(async move {
            entered.notify_one();
            release.notified().await;
            inner.delete_session(&sid).await
        })
    }
    fn record_turn_outcome<'a>(
        &'a self,
        record: &'a agent_core::TurnOutcomeRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.inner.record_turn_outcome(record)
    }
    fn load_turn_outcomes<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<agent_core::TurnOutcomeRecord>, CoreError>> {
        self.inner.load_turn_outcomes(session_id)
    }
    fn append_file_snapshots<'a>(
        &'a self,
        session_id: &'a str,
        snapshots: &'a [agent_core::FileSnapshotRecord],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.inner.append_file_snapshots(session_id, snapshots)
    }
    fn load_file_snapshots_from<'a>(
        &'a self,
        session_id: &'a str,
        from_turn_seq: u64,
    ) -> BoxFuture<'a, Result<Vec<agent_core::FileSnapshotRecord>, CoreError>> {
        self.inner
            .load_file_snapshots_from(session_id, from_turn_seq)
    }
    fn append_compaction<'a>(
        &'a self,
        record: &'a agent_core::CompactionRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.inner.append_compaction(record)
    }
    fn load_compactions<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<agent_core::CompactionRecord>, CoreError>> {
        self.inner.load_compactions(session_id)
    }
    fn rewind_session_to<'a>(
        &'a self,
        session_id: &'a str,
        from_seq: u64,
        from_turn_seq: u64,
    ) -> BoxFuture<'a, Result<SessionRecord, CoreError>> {
        self.inner
            .rewind_session_to(session_id, from_seq, from_turn_seq)
    }
}

struct GatedCredentialStore {
    secret: String,
    entered: Arc<Notify>,
    release: Arc<Notify>,
    should_gate: AtomicBool,
}

impl CredentialStore for GatedCredentialStore {
    fn get_secret<'a>(
        &'a self,
        _key: &'a str,
    ) -> BoxFuture<'a, Result<Option<SecretString>, CoreError>> {
        let gate = self.should_gate.swap(false, Ordering::SeqCst);
        let secret = self.secret.clone();
        let entered = Arc::clone(&self.entered);
        let release = Arc::clone(&self.release);
        Box::pin(async move {
            if gate {
                entered.notify_one();
                release.notified().await;
            }
            Ok(Some(SecretString::new(secret)))
        })
    }
    fn set_secret<'a>(
        &'a self,
        _key: &'a str,
        _secret: SecretString,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn delete_secret<'a>(&'a self, _key: &'a str) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(std::future::ready(Ok(())))
    }
}

#[tokio::test]
async fn delete_session_rejected_while_running_and_allowed_after_finish() {
    let tmp = temp_dir("toctou-running");
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (base_url, _) = spawn_http_server(vec![gated_text_sse(
        "m_a",
        "hi",
        Arc::clone(&entered),
        Arc::clone(&release),
    )])
    .await;
    let (runtime, _) = make_runtime(&tmp);
    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-toctou-a")),
            false,
        ))
        .await
        .unwrap();

    let (ch, _) = capture_channel(Some(Arc::clone(&runtime)));
    let (ack, handle) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "运行中禁止删除".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch,
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), entered.notified())
        .await
        .expect("流应已开始");

    let del_err = runtime
        .delete_session(SessionIdInput {
            session_id: ack.session_id.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(del_err.code, IpcErrorCode::RunAlreadyActive);

    release.notify_one();
    handle.await.unwrap();

    assert!(
        runtime
            .delete_session(SessionIdInput {
                session_id: ack.session_id,
            })
            .await
            .unwrap()
            .deleted
    );
}

#[tokio::test]
async fn deleting_slot_blocks_concurrent_send_duplicate_delete_and_ignores_cancel() {
    let tmp = temp_dir("toctou-deleting");
    let del_entered = Arc::new(Notify::new());
    let del_release = Arc::new(Notify::new());
    let gated_storage = Arc::new(GatedDeleteStorage {
        inner: InMemoryStorage::new(),
        entered: Arc::clone(&del_entered),
        release: Arc::clone(&del_release),
    });
    gated_storage
        .create_session(SessionRecord {
            id: "sess-del-gate".into(),
            title: "删除互斥测试".into(),
            model: Some(TEST_MODEL.into()),
            workspace_root: None,
            approval_mode: ApprovalMode::default(),
            preset_id: None,
            created_at_ms: 100,
            updated_at_ms: 100,
        })
        .await
        .unwrap();

    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-toctou-b",
        driver,
    ));
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .unwrap()
            .with_storage(gated_storage as Arc<dyn Storage>),
    );
    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            "http://127.0.0.1:9",
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-toctou-b")),
            false,
        ))
        .await
        .unwrap();

    let rt_del = Arc::clone(&runtime);
    let del_task = tokio::spawn(async move {
        rt_del
            .delete_session(SessionIdInput {
                session_id: "sess-del-gate".into(),
            })
            .await
    });
    del_entered.notified().await;

    let (ch, _) = capture_channel(Some(Arc::clone(&runtime)));
    assert_eq!(
        runtime
            .send_message(
                SendMessageInput {
                    session_id: Some("sess-del-gate".into()),
                    content: "并发发消息".into(),
                    workspace_root: None,
                    approval_mode: None,
                    ..Default::default()
                },
                ch,
            )
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::RunAlreadyActive
    );
    assert_eq!(
        runtime
            .delete_session(SessionIdInput {
                session_id: "sess-del-gate".into(),
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::RunAlreadyActive
    );
    assert!(
        !runtime
            .cancel_run(CancelRunInput {
                session_id: "sess-del-gate".into(),
                run_id: None,
            })
            .unwrap()
            .accepted,
        "Deleting 槽位不应响应 cancel_run"
    );

    del_release.notify_one();
    assert!(del_task.await.unwrap().unwrap().deleted);
    assert!(!runtime.is_session_active("sess-del-gate"));
}

#[tokio::test]
async fn toctou_delete_during_precheck_window_releases_running_slot_without_leak() {
    let tmp = temp_dir("toctou-window");
    let cred_entered = Arc::new(Notify::new());
    let cred_release = Arc::new(Notify::new());
    let gated_creds = Arc::new(GatedCredentialStore {
        secret: "sk-ant-toctou-c".into(),
        entered: Arc::clone(&cred_entered),
        release: Arc::clone(&cred_release),
        should_gate: AtomicBool::new(true),
    });
    let storage = Arc::new(InMemoryStorage::new());
    storage
        .create_session(SessionRecord {
            id: "sess-race-window".into(),
            title: "窗口期被删会话".into(),
            model: Some(TEST_MODEL.into()),
            workspace_root: None,
            approval_mode: ApprovalMode::default(),
            preset_id: None,
            created_at_ms: 100,
            updated_at_ms: 100,
        })
        .await
        .unwrap();
    std::fs::create_dir_all(tmp.config_dir()).unwrap();
    std::fs::write(
        tmp.providers_path(),
        json!({
            "activeProfileId": TEST_CUSTOM_PROFILE_ID,
            "activeModel": TEST_MODEL,
            "profiles": [{
                "id": TEST_CUSTOM_PROFILE_ID,
                "name": TEST_PROFILE_NAME,
                "preset": "anthropic",
                "syncedModels": [],
                "customModels": [TEST_MODEL]
            }]
        })
        .to_string(),
    )
    .unwrap();
    let runtime = Arc::new(
        ChatRuntime::with_components(
            tmp.config_dir(),
            gated_creds as Arc<dyn CredentialStore>,
            no_proxy_client(),
        )
        .unwrap()
        .with_storage(storage as Arc<dyn Storage>),
    );

    let rt_send = Arc::clone(&runtime);
    let send_task = tokio::spawn(async move {
        let (ch, _) = capture_channel(Some(Arc::clone(&rt_send)));
        rt_send
            .send_message(
                SendMessageInput {
                    session_id: Some("sess-race-window".into()),
                    content: "窗口期并发消息".into(),
                    workspace_root: None,
                    approval_mode: None,
                    ..Default::default()
                },
                ch,
            )
            .await
    });

    cred_entered.notified().await;
    assert!(
        runtime
            .delete_session(SessionIdInput {
                session_id: "sess-race-window".into(),
            })
            .await
            .unwrap()
            .deleted
    );
    cred_release.notify_one();

    let race_err = send_task.await.unwrap().unwrap_err();
    assert_eq!(
        race_err.code,
        IpcErrorCode::InvalidInput,
        "拿锁后二次查库发现会话已被删除必须报 INVALID_INPUT"
    );
    assert!(
        !runtime.is_session_active("sess-race-window"),
        "二次查库失败必须立即释放 Running 槽位，不得遗留僵尸锁"
    );
    assert!(
        !runtime
            .delete_session(SessionIdInput {
                session_id: "sess-race-window".into(),
            })
            .await
            .unwrap()
            .deleted
    );
}
