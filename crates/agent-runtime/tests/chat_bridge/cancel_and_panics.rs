use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use agent_core::{
    BoxFuture, CoreError, SecretString, SessionRecord, Storage, StoredMessage, TraceEntry,
};
use agent_runtime::{
    AuthModeDto, CancelRunInput, ChatRuntime, ChatStreamEvent, InMemoryStorage, IpcErrorCode,
    RunFinishedOutcomeDto, SendMessageInput,
};
use tokio::sync::Notify;

use crate::common::http_mock::{MockReply, anthropic_sse_text, capture_channel, spawn_http_server};
use crate::common::{MemoryDriver, TestCredentialStore, no_proxy_client};

use super::support::{TEST_MODEL, anthropic_profile_input, gated_text_sse, make_runtime, temp_dir};

#[tokio::test]
async fn cancel_run_validates_inputs_and_cancels_matching_run_id_idempotently() {
    let tmp = temp_dir("cancel-run-matching");
    let (runtime, _) = make_runtime(&tmp);

    let blank_sid_err = runtime
        .cancel_run(CancelRunInput {
            session_id: "   ".into(),
            run_id: None,
        })
        .expect_err("空白 sessionId 应报 INVALID_INPUT");
    assert_eq!(blank_sid_err.code, IpcErrorCode::InvalidInput);
    let blank_rid_err = runtime
        .cancel_run(CancelRunInput {
            session_id: "sess-1".into(),
            run_id: Some("  \t ".into()),
        })
        .expect_err("空白 runId 应报 INVALID_INPUT");
    assert_eq!(blank_rid_err.code, IpcErrorCode::InvalidInput);

    let miss = runtime
        .cancel_run(CancelRunInput {
            session_id: "unknown-session".into(),
            run_id: None,
        })
        .unwrap();
    assert!(!miss.accepted);

    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (base_url, _) = spawn_http_server(vec![gated_text_sse(
        "m_cancel",
        "生成中",
        Arc::clone(&entered),
        Arc::clone(&release),
    )])
    .await;

    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-cancel-test")),
            false,
        ))
        .await
        .unwrap();

    let (ch, cap) = capture_channel(Some(Arc::clone(&runtime)));
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "写一篇长文".into(),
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

    // 不匹配的 runId 不应误取消当前运行
    assert!(
        !runtime
            .cancel_run(CancelRunInput {
                session_id: ack.session_id.clone(),
                run_id: Some("run-other".into()),
            })
            .unwrap()
            .accepted
    );

    assert!(
        runtime
            .cancel_run(CancelRunInput {
                session_id: ack.session_id.clone(),
                run_id: Some(ack.run_id.clone()),
            })
            .unwrap()
            .accepted
    );

    let envs = cap.wait_finished().await;
    assert!(!cap.lock_active_at_finish.load(Ordering::SeqCst));
    assert_eq!(
        envs.iter()
            .filter(|e| matches!(e.event, ChatStreamEvent::RunFinished { .. }))
            .count(),
        1
    );
    assert!(matches!(
        envs.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Cancelled,
            error: None,
            ..
        }
    ));

    // 已结束运行再次取消幂等返回 accepted: false
    assert!(
        !runtime
            .cancel_run(CancelRunInput {
                session_id: ack.session_id,
                run_id: Some(ack.run_id),
            })
            .unwrap()
            .accepted
    );
    release.notify_one();
}

#[tokio::test]
async fn cancel_run_with_omitted_run_id_cancels_active_run() {
    let tmp = temp_dir("cancel-run-omitted");
    let (runtime, _) = make_runtime(&tmp);

    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (base_url, _) = spawn_http_server(vec![gated_text_sse(
        "m_cancel_2",
        "省略 runId 取消",
        Arc::clone(&entered),
        Arc::clone(&release),
    )])
    .await;

    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-cancel-test-2")),
            false,
        ))
        .await
        .unwrap();

    let (ch, cap) = capture_channel(Some(Arc::clone(&runtime)));
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "省略 runId 取消测试".into(),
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
        .expect("挂起流应已开始");

    assert!(
        runtime
            .cancel_run(CancelRunInput {
                session_id: ack.session_id,
                run_id: None,
            })
            .unwrap()
            .accepted,
        "活跃运行期间省略 runId 必须取消成功"
    );
    let envs = cap.wait_finished().await;
    assert!(!cap.lock_active_at_finish.load(Ordering::SeqCst));
    assert_eq!(
        envs.iter()
            .filter(|e| matches!(e.event, ChatStreamEvent::RunFinished { .. }))
            .count(),
        1
    );
    assert!(matches!(
        envs.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Cancelled,
            error: None,
            ..
        }
    ));
    release.notify_one();
}

struct PanickingLoadStorage {
    inner: InMemoryStorage,
    should_panic: AtomicBool,
}

impl Storage for PanickingLoadStorage {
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
        if self.should_panic.load(Ordering::SeqCst) {
            Box::pin(async { panic!("模拟后台任务 panic") })
        } else {
            self.inner.load_messages(session_id)
        }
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
        mode: agent_core::ApprovalMode,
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
        self.inner.delete_session(session_id)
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

#[tokio::test]
async fn background_panic_unlocks_before_single_fallback_failed_terminal() {
    let tmp = temp_dir("panic-guard");
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver("zach-agent-panic", driver));
    let panic_storage = Arc::new(PanickingLoadStorage {
        inner: InMemoryStorage::new(),
        should_panic: AtomicBool::new(true),
    });
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .unwrap()
            .with_storage(Arc::clone(&panic_storage) as Arc<dyn Storage>),
    );
    let (base_url, _) =
        spawn_http_server(vec![MockReply::sse(anthropic_sse_text("恢复成功"))]).await;
    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-panic-test")),
            false,
        ))
        .await
        .unwrap();

    let (ch, cap) = capture_channel(Some(Arc::clone(&runtime)));
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "触发 panic".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch,
        )
        .await
        .unwrap();
    let envs = cap.wait_finished().await;

    assert!(
        !cap.lock_active_at_finish.load(Ordering::SeqCst),
        "panic 兜底发终态前必须已释放会话锁"
    );
    assert_eq!(
        envs.iter()
            .filter(|e| matches!(e.event, ChatStreamEvent::RunFinished { .. }))
            .count(),
        1
    );
    assert!(matches!(
        &envs.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Failed,
            error: Some(err),
            ..
        } if err.code == IpcErrorCode::InternalError && !err.retryable
    ));

    // 关闭 panic 开关后同一会话可立即续聊
    panic_storage.should_panic.store(false, Ordering::SeqCst);
    let (ch_recover, cap_recover) = capture_channel(Some(Arc::clone(&runtime)));
    runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack.session_id),
                content: "panic 后恢复".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch_recover,
        )
        .await
        .expect("panic 兜底释放锁后同会话应可立即续聊");
    cap_recover.wait_finished().await;
}

#[tokio::test]
async fn background_abort_unlocks_before_single_fallback_failed_terminal() {
    let tmp = temp_dir("abort-guard");
    let (runtime, _) = make_runtime(&tmp);
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (base_url, _) = spawn_http_server(vec![
        gated_text_sse(
            "m_abort",
            "将被中断",
            Arc::clone(&entered),
            Arc::clone(&release),
        ),
        MockReply::sse(anthropic_sse_text("abort 后恢复")),
    ])
    .await;
    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-abort-test")),
            false,
        ))
        .await
        .unwrap();

    let (ch, cap) = capture_channel(Some(Arc::clone(&runtime)));
    let (ack, handle) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "将被 abort".into(),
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
        .expect("应已进入阻塞流");

    handle.abort();
    let envs = cap.wait_finished().await;
    assert!(
        !cap.lock_active_at_finish.load(Ordering::SeqCst),
        "abort 兜底发终态前必须已释放会话锁"
    );
    assert_eq!(
        envs.iter()
            .filter(|e| matches!(e.event, ChatStreamEvent::RunFinished { .. }))
            .count(),
        1
    );
    assert!(matches!(
        &envs.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Failed,
            error: Some(err),
            ..
        } if err.code == IpcErrorCode::InternalError && !err.retryable
    ));

    let (ch_after, cap_after) = capture_channel(Some(Arc::clone(&runtime)));
    runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack.session_id),
                content: "abort 后续聊".into(),
                workspace_root: None,
                approval_mode: None,
                ..Default::default()
            },
            ch_after,
        )
        .await
        .expect("abort 兜底释放锁后同会话应可立即续聊");
    cap_after.wait_finished().await;
    release.notify_one();
}
