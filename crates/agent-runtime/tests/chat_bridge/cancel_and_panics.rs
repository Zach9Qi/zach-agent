use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use agent_core::{
    ApprovalMode, BoxFuture, ContentBlock, CoreError, FileSnapshotPreState, Message, RetrySleeper,
    Role, RunOutcome, SecretString, SessionRecord, StopReason, Storage, StoredMessage, TokenUsage,
    ToolOutput, ToolResultContent, TraceEntry, TraceStepStatus, TurnOutcomeRecord,
};
use agent_runtime::{
    AuthModeDto, CancelRunInput, ChatRuntime, ChatStreamEvent, InMemoryStorage, IpcErrorCode,
    ProviderRecoveryActionDto, RetryResolutionDto, RunFinishedOutcomeDto, SendMessageInput,
    SessionIdInput, SetActiveModelInput, TraceAttemptStatusDto, TraceStepStatusDto,
};
use serde_json::json;
use tokio::sync::Notify;

use crate::common::http_mock::{
    MockReply, anthropic_sse_text, anthropic_sse_tool_use, capture_channel, spawn_http_server,
    sse_event,
};
use crate::common::{MemoryDriver, TestCredentialStore, no_proxy_client};

use super::support::{
    ScriptedTool, TEST_CUSTOM_PROFILE_ID, TEST_MODEL, ToolScript, anthropic_profile_input,
    gated_text_sse, make_runtime, temp_dir,
};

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

struct GatedRetrySleeper {
    entered: Arc<Notify>,
    release: Arc<Notify>,
}

impl RetrySleeper for GatedRetrySleeper {
    fn sleep(&self, _delay: Duration) -> BoxFuture<'_, ()> {
        let entered = Arc::clone(&self.entered);
        let release = Arc::clone(&self.release);
        Box::pin(async move {
            entered.notify_waiters();
            release.notified().await;
        })
    }
}

fn partial_text_drop_sse(partial: &str) -> String {
    [
        sse_event(
            "message_start",
            &json!({"type":"message_start","message":{"id":"msg_drop","model":TEST_MODEL,"usage":{"input_tokens":12,"output_tokens":0}}}),
        ),
        sse_event(
            "content_block_start",
            &json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        ),
        sse_event(
            "content_block_delta",
            &json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":partial}}),
        ),
    ]
    .concat()
}

#[tokio::test]
async fn run_control_wakes_retry_wait_for_skip_and_cancel_and_resets_live_progress() {
    // 1. 断流残字后进入重试等待 -> skip_retry_wait 立即唤醒、重置 LiveModelProgressTracker 并落盘 attempts
    let tmp = temp_dir("run-control-skip");
    let sleep_entered = Arc::new(Notify::new());
    let sleep_release = Arc::new(Notify::new());
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(TestCredentialStore::with_driver("zach-agent-rc", driver));
    let runtime = Arc::new(
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
            .unwrap()
            .with_retry_sleeper(Arc::new(GatedRetrySleeper {
                entered: Arc::clone(&sleep_entered),
                release: Arc::clone(&sleep_release),
            })),
    );

    let (base_url, _) = spawn_http_server(vec![
        MockReply::MidStreamDrop(partial_text_drop_sse("半截输出")),
        MockReply::sse(anthropic_sse_text("重试成功答复")),
    ])
    .await;
    runtime
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-rc-skip")),
            false,
        ))
        .await
        .unwrap();

    // 空白入参校验
    assert_eq!(
        runtime.skip_retry_wait("  ", None).unwrap_err().code,
        IpcErrorCode::InvalidInput
    );
    assert_eq!(
        runtime
            .skip_retry_wait("sess-x", Some("  "))
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );
    assert!(!runtime.skip_retry_wait("unknown", None).unwrap());

    let (ch, cap) = capture_channel(Some(Arc::clone(&runtime)));
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "触发断流并跳过退避".into(),
                ..Default::default()
            },
            ch,
        )
        .await
        .unwrap();

    tokio::time::timeout(Duration::from_secs(3), sleep_entered.notified())
        .await
        .expect("应进入重试退避等待");
    // 故意等待 70ms 验证第 2 次尝试的 ModelProgress.first_token_ms 不会沿用第 1 次尝试陈旧起点
    tokio::time::sleep(Duration::from_millis(70)).await;

    assert!(
        !runtime
            .skip_retry_wait(&ack.session_id, Some("wrong-run"))
            .unwrap(),
        "不匹配 runId 不得跳过等待"
    );
    assert!(
        runtime
            .skip_retry_wait(&ack.session_id, Some(&ack.run_id))
            .unwrap(),
        "活跃退避期内匹配 runId 必须跳过成功"
    );
    assert!(
        !runtime
            .skip_retry_wait(&ack.session_id, Some(&ack.run_id))
            .unwrap(),
        "同代重复调用 skip_retry_wait 必须幂等返回 false"
    );

    let envs = cap.wait_finished().await;
    let failed_pos = envs
        .iter()
        .position(|e| {
            matches!(
                &e.event,
                ChatStreamEvent::StepAttemptFailed {
                    step_index: 0,
                    attempt_index: 0,
                    had_partial_output: true,
                    recovery: ProviderRecoveryActionDto::TransientTransport,
                    ..
                }
            )
        })
        .expect("应发射 StepAttemptFailed");
    let sched_pos = envs
        .iter()
        .position(|e| {
            matches!(
                &e.event,
                ChatStreamEvent::StepRetryScheduled {
                    step_index: 0,
                    attempt_index: 1,
                    reset_draft: true,
                    ..
                }
            )
        })
        .expect("应发射 StepRetryScheduled(reset_draft=true)");
    let resolved_pos = envs
        .iter()
        .position(|e| {
            matches!(
                &e.event,
                ChatStreamEvent::StepRetryResolved {
                    step_index: 0,
                    attempt_index: 1,
                    resolution: RetryResolutionDto::SkippedWait,
                }
            )
        })
        .expect("应发射 StepRetryResolved(skipped_wait)");
    assert!(failed_pos < sched_pos && sched_pos < resolved_pos);

    // 第 2 次尝试必须重新发射 ModelProgress.first_token_ms，且与 ModelFinished.first_token_ms 一致而非累加 70ms 退避时长
    let attempt1_progress_ft = envs[resolved_pos..]
        .iter()
        .find_map(|e| match &e.event {
            ChatStreamEvent::ModelProgress {
                step_index: 0,
                first_token_ms: Some(ms),
                ..
            } => Some(*ms),
            _ => None,
        })
        .expect("重试后的第 2 次尝试必须再次发出首字 ModelProgress");
    let finished_ft = envs
        .iter()
        .find_map(|e| match &e.event {
            ChatStreamEvent::ModelFinished {
                step_index: 0,
                first_token_ms: Some(ms),
                ..
            } => Some(*ms),
            _ => None,
        })
        .expect("应有 ModelFinished.first_token_ms");
    assert!(
        attempt1_progress_ft < 60 && attempt1_progress_ft.abs_diff(finished_ft) <= 30,
        "第 2 次尝试 first_token_ms 不得继承旧起点：progress={attempt1_progress_ft}ms finished={finished_ft}ms"
    );

    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack.session_id.clone(),
        })
        .await
        .unwrap();
    assert!(!detail.resumable);
    assert_eq!(detail.messages[1].steps[0].attempts.len(), 2);
    assert_eq!(
        detail.messages[1].steps[0].attempts[0].status,
        TraceAttemptStatusDto::Failed
    );
    assert_eq!(
        detail.messages[1].steps[0].attempts[1].status,
        TraceAttemptStatusDto::Completed
    );

    // 2. 重试退避期间 cancel_run 立即唤醒并以 Cancelled 结束，且会话可续跑
    let sleep_entered2 = Arc::new(Notify::new());
    let sleep_release2 = Arc::new(Notify::new());
    let tmp2 = temp_dir("run-control-cancel");
    let driver2 = Arc::new(MemoryDriver::default());
    let creds2 = Arc::new(TestCredentialStore::with_driver("zach-agent-rc2", driver2));
    let runtime2 = Arc::new(
        ChatRuntime::with_components(tmp2.config_dir(), creds2, no_proxy_client())
            .unwrap()
            .with_retry_sleeper(Arc::new(GatedRetrySleeper {
                entered: Arc::clone(&sleep_entered2),
                release: Arc::clone(&sleep_release2),
            })),
    );
    let (base_url2, _) = spawn_http_server(vec![MockReply::Error {
        status: 503,
        body: r#"{"error":{"type":"api_error","message":"overloaded"}}"#.into(),
    }])
    .await;
    runtime2
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url2,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-rc-cancel")),
            false,
        ))
        .await
        .unwrap();

    let (ch2, cap2) = capture_channel(Some(Arc::clone(&runtime2)));
    let ack2 = runtime2
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "退避中取消".into(),
                ..Default::default()
            },
            ch2,
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), sleep_entered2.notified())
        .await
        .expect("应进入重试退避等待");

    // 活跃槽位期间：get_session_detail.resumable 为 false，且并发 resume_session 被拒
    let active_detail = runtime2
        .get_session_detail(SessionIdInput {
            session_id: ack2.session_id.clone(),
        })
        .await
        .unwrap();
    assert!(active_detail.is_active && !active_detail.resumable);
    let (ch_busy, _) = capture_channel(None);
    assert_eq!(
        runtime2
            .resume_session(&ack2.session_id, ch_busy)
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::RunAlreadyActive
    );
    // 无头入口输入校验与未命中路径
    assert_eq!(
        runtime2.skip_retry_wait("  ", None).unwrap_err().code,
        IpcErrorCode::InvalidInput
    );
    assert_eq!(
        runtime2
            .skip_retry_wait(&ack2.session_id, Some(" "))
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );
    assert!(!runtime2.skip_retry_wait("ghost-session", None).unwrap());
    let (ch_blank, _) = capture_channel(None);
    assert_eq!(
        runtime2
            .resume_session("  ", ch_blank)
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );
    let (ch_ghost, _) = capture_channel(None);
    assert_eq!(
        runtime2
            .resume_session("ghost-session", ch_ghost)
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );

    assert!(
        runtime2
            .cancel_run(CancelRunInput {
                session_id: ack2.session_id.clone(),
                run_id: Some(ack2.run_id.clone()),
            })
            .unwrap()
            .accepted
    );
    let envs2 = cap2.wait_finished().await;
    assert!(envs2.iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::StepRetryResolved {
            resolution: RetryResolutionDto::Cancelled,
            ..
        }
    )));
    assert!(matches!(
        envs2.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Cancelled,
            ..
        }
    ));
    let detail2 = runtime2
        .get_session_detail(SessionIdInput {
            session_id: ack2.session_id,
        })
        .await
        .unwrap();
    assert!(detail2.resumable, "退避中取消后会话必须可续跑");
}

#[tokio::test]
async fn resume_session_covers_four_modes_model_switch_workspace_snapshots_and_guards() {
    // 场景 A：Failed 后切换模型 -> resume_session 用新模型接力、不写多余 User、不推 UserMessageCommitted、保留失败步与单调 step_index
    let tmp = temp_dir("resume-failed-switch");
    let (runtime, _) = make_runtime(&tmp);
    let (base_url, recorded) = spawn_http_server(vec![
        MockReply::Error {
            status: 400,
            body: r#"{"error":{"type":"invalid_request_error","message":"bad request"}}"#.into(),
        },
        MockReply::sse(anthropic_sse_text("新模型接力成功")),
    ])
    .await;
    let mut profile = anthropic_profile_input(
        TEST_MODEL,
        base_url,
        AuthModeDto::ApiKey,
        Some(SecretString::new("sk-ant-resume-1")),
        false,
    );
    profile.custom_models = vec![TEST_MODEL.into(), "claude-opus-4-1".into()];
    runtime.save_provider_profile(profile).await.unwrap();

    let (ch1, cap1) = capture_channel(Some(Arc::clone(&runtime)));
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "首轮失败待切模型续跑".into(),
                ..Default::default()
            },
            ch1,
        )
        .await
        .unwrap();
    let envs1 = cap1.wait_finished().await;
    assert!(matches!(
        envs1.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Failed,
            ..
        }
    ));

    let failed_detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack1.session_id.clone(),
        })
        .await
        .unwrap();
    assert!(failed_detail.resumable);

    // 切换活跃模型为 claude-opus-4-1 再调用 resume_session
    runtime
        .set_active_model(SetActiveModelInput {
            profile_id: TEST_CUSTOM_PROFILE_ID.into(),
            model: "claude-opus-4-1".into(),
        })
        .await
        .unwrap();

    let (ch2, cap2) = capture_channel(Some(Arc::clone(&runtime)));
    let _ack2 = runtime.resume_session(&ack1.session_id, ch2).await.unwrap();
    let envs2 = cap2.wait_finished().await;
    assert!(
        !envs2
            .iter()
            .any(|e| matches!(e.event, ChatStreamEvent::UserMessageCommitted { .. })),
        "resume_session 不得向前端推送重复的 user_message_committed"
    );
    assert!(matches!(
        envs2.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            ..
        }
    ));

    // 验证发往上游的第 2 次请求使用新模型
    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].body_json()["model"], TEST_MODEL);
    assert_eq!(reqs[1].body_json()["model"], "claude-opus-4-1");
    drop(reqs);

    // 验证存储层仅 1 条 User 消息，且投影保留失败步 + 单调 step_index [0, 1]
    let stored_msgs = runtime
        .storage()
        .load_messages(&ack1.session_id)
        .await
        .unwrap();
    assert_eq!(
        stored_msgs
            .iter()
            .filter(|m| m.message.role == Role::User)
            .count(),
        1
    );
    let resumed_detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack1.session_id.clone(),
        })
        .await
        .unwrap();
    assert!(!resumed_detail.resumable);
    assert_eq!(resumed_detail.messages.len(), 2);
    let steps = &resumed_detail.messages[1].steps;
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0].step_index, 0);
    assert_eq!(steps[0].status, TraceStepStatusDto::Failed);
    assert_eq!(steps[1].step_index, 1);
    assert_eq!(steps[1].status, TraceStepStatusDto::Completed);

    // 已完成会话再次调用 resume_session 必须返回 CONFLICT
    let (ch_dup, _) = capture_channel(None);
    let conflict_err = runtime
        .resume_session(&ack1.session_id, ch_dup)
        .await
        .expect_err("已完成会话不得再次续跑");
    assert_eq!(conflict_err.code, IpcErrorCode::Conflict);

    // 场景 B：MaxStepsExceeded 续跑获得新一轮 max_steps 预算且步号单调递增
    let tmp_ms = temp_dir("resume-max-steps");
    let driver_ms = Arc::new(MemoryDriver::default());
    let creds_ms = Arc::new(TestCredentialStore::with_driver("zach-agent-ms", driver_ms));
    let runtime_ms = Arc::new(
        ChatRuntime::with_components(tmp_ms.config_dir(), creds_ms, no_proxy_client())
            .unwrap()
            .with_max_steps(1)
            .with_tools(vec![Arc::new(ScriptedTool {
                name: "ping_tool",
                script: ToolScript::Output(ToolOutput {
                    content: vec![ToolResultContent::Text("pong".into())],
                    is_error: false,
                    display_text: None,
                }),
            })]),
    );
    let (base_url_ms, _) = spawn_http_server(vec![
        MockReply::sse(anthropic_sse_tool_use("tu_ms_0", "ping_tool", json!({}))),
        MockReply::sse(anthropic_sse_text("超步续跑完成")),
    ])
    .await;
    runtime_ms
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url_ms,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-ms-1")),
            false,
        ))
        .await
        .unwrap();

    let (ch_ms1, cap_ms1) = capture_channel(Some(Arc::clone(&runtime_ms)));
    let ack_ms = runtime_ms
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "触发步数上限".into(),
                approval_mode: Some(ApprovalMode::FullAuto),
                ..Default::default()
            },
            ch_ms1,
        )
        .await
        .unwrap();
    let envs_ms1 = cap_ms1.wait_finished().await;
    assert!(matches!(
        envs_ms1.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::MaxStepsExceeded,
            ..
        }
    ));
    let (ch_ms2, cap_ms2) = capture_channel(Some(Arc::clone(&runtime_ms)));
    runtime_ms
        .resume_session(&ack_ms.session_id, ch_ms2)
        .await
        .unwrap();
    let envs_ms2 = cap_ms2.wait_finished().await;
    assert!(matches!(
        envs_ms2.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            ..
        }
    ));
    let detail_ms = runtime_ms
        .get_session_detail(SessionIdInput {
            session_id: ack_ms.session_id,
        })
        .await
        .unwrap();
    assert!(!detail_ms.resumable);
    assert_eq!(
        detail_ms.messages[1]
            .steps
            .iter()
            .map(|s| s.step_index)
            .collect::<Vec<_>>(),
        vec![0, 1]
    );

    // 场景 C：Turn 0 Completed + Turn 1 落盘 User 即崩溃（无 trace/turn_outcomes）可续跑；MaxTokens Completed 不可续跑
    let tmp_crash = temp_dir("resume-crash-and-max-tokens");
    let (runtime_crash, _) = make_runtime(&tmp_crash);
    let (base_url_crash, _) =
        spawn_http_server(vec![MockReply::sse(anthropic_sse_text("崩溃恢复成功"))]).await;
    runtime_crash
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url_crash,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-crash-1")),
            false,
        ))
        .await
        .unwrap();

    runtime_crash
        .storage()
        .create_session(SessionRecord {
            id: "sess-crash".into(),
            title: "崩溃恢复".into(),
            model: Some(TEST_MODEL.into()),
            workspace_root: None,
            approval_mode: ApprovalMode::FullAuto,
            preset_id: None,
            created_at_ms: 100,
            updated_at_ms: 200,
        })
        .await
        .unwrap();
    runtime_crash
        .storage()
        .append_messages(
            "sess-crash",
            &[
                StoredMessage {
                    id: "sess-crash:msg:0".into(),
                    session_id: "sess-crash".into(),
                    seq: 0,
                    message: Message {
                        role: Role::User,
                        content: vec![ContentBlock::Text {
                            text: "第 0 轮".into(),
                        }],
                    },
                    created_at_ms: 100,
                },
                StoredMessage {
                    id: "sess-crash:msg:1".into(),
                    session_id: "sess-crash".into(),
                    seq: 1,
                    message: Message {
                        role: Role::Assistant,
                        content: vec![ContentBlock::Text {
                            text: "第 0 轮答复".into(),
                        }],
                    },
                    created_at_ms: 110,
                },
                StoredMessage {
                    id: "sess-crash:msg:2".into(),
                    session_id: "sess-crash".into(),
                    seq: 2,
                    message: Message {
                        role: Role::User,
                        content: vec![ContentBlock::Text {
                            text: "第 1 轮崩溃前消息".into(),
                        }],
                    },
                    created_at_ms: 200,
                },
            ],
        )
        .await
        .unwrap();
    runtime_crash
        .storage()
        .record_turn_outcome(&TurnOutcomeRecord {
            session_id: "sess-crash".into(),
            turn_seq: 0,
            run_id: "run-0".into(),
            outcome: RunOutcome::Completed,
            finished_at_ms: 115,
        })
        .await
        .unwrap();

    assert!(
        runtime_crash
            .get_session_detail(SessionIdInput {
                session_id: "sess-crash".into()
            })
            .await
            .unwrap()
            .resumable
    );
    let (ch_c, cap_c) = capture_channel(Some(Arc::clone(&runtime_crash)));
    runtime_crash
        .resume_session("sess-crash", ch_c)
        .await
        .unwrap();
    let envs_c = cap_c.wait_finished().await;
    assert!(matches!(
        envs_c.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            ..
        }
    ));
    let crash_msgs = runtime_crash
        .storage()
        .load_messages("sess-crash")
        .await
        .unwrap();
    assert_eq!(
        crash_msgs
            .iter()
            .filter(|m| m.message.role == Role::User)
            .count(),
        2,
        "崩溃续跑不得追加第 3 条 User 消息"
    );

    // MaxTokens 已 Completed 不可续跑反例
    runtime_crash
        .storage()
        .create_session(SessionRecord {
            id: "sess-mt".into(),
            title: "MaxTokens".into(),
            model: Some(TEST_MODEL.into()),
            workspace_root: None,
            approval_mode: ApprovalMode::FullAuto,
            preset_id: None,
            created_at_ms: 100,
            updated_at_ms: 200,
        })
        .await
        .unwrap();
    runtime_crash
        .storage()
        .append_messages(
            "sess-mt",
            &[
                StoredMessage {
                    id: "sess-mt:msg:0".into(),
                    session_id: "sess-mt".into(),
                    seq: 0,
                    message: Message {
                        role: Role::User,
                        content: vec![ContentBlock::Text {
                            text: "写代码".into(),
                        }],
                    },
                    created_at_ms: 100,
                },
                StoredMessage {
                    id: "sess-mt:msg:1".into(),
                    session_id: "sess-mt".into(),
                    seq: 1,
                    message: Message {
                        role: Role::Assistant,
                        content: vec![ContentBlock::ToolUse {
                            id: "tu-mt".into(),
                            name: "read".into(),
                            input: json!({}),
                        }],
                    },
                    created_at_ms: 110,
                },
                StoredMessage {
                    id: "sess-mt:msg:2".into(),
                    session_id: "sess-mt".into(),
                    seq: 2,
                    message: Message {
                        role: Role::Tool,
                        content: vec![ContentBlock::ToolResult {
                            tool_use_id: "tu-mt".into(),
                            content: vec![ToolResultContent::Text("MaxTokens".into())],
                            is_error: true,
                        }],
                    },
                    created_at_ms: 111,
                },
            ],
        )
        .await
        .unwrap();
    runtime_crash
        .storage()
        .append_traces(
            "sess-mt",
            &[TraceEntry {
                id: "run-mt:step:0".into(),
                session_id: "sess-mt".into(),
                run_id: "run-mt".into(),
                turn_seq: 0,
                step_index: 0,
                status: TraceStepStatus::Completed,
                error: None,
                request_model: Some(TEST_MODEL.into()),
                model: Some(TEST_MODEL.into()),
                duration_ms: 10,
                first_token_ms: Some(5),
                model_duration_ms: Some(10),
                stop_reason: Some(StopReason::MaxTokens),
                usage: TokenUsage::default(),
                tool_calls: Vec::new(),
                context_through_seq: Some(1),
                context_hard_truncated: false,
                context_compaction_id: None,
                context_fingerprint: None,
                cost_micro_usd: None,
                attempts: Vec::new(),
                created_at_ms: 112,
            }],
        )
        .await
        .unwrap();
    runtime_crash
        .storage()
        .record_turn_outcome(&TurnOutcomeRecord {
            session_id: "sess-mt".into(),
            turn_seq: 0,
            run_id: "run-mt".into(),
            outcome: RunOutcome::Completed,
            finished_at_ms: 115,
        })
        .await
        .unwrap();
    assert!(
        !runtime_crash
            .get_session_detail(SessionIdInput {
                session_id: "sess-mt".into()
            })
            .await
            .unwrap()
            .resumable
    );
    let (ch_mt, _) = capture_channel(None);
    assert_eq!(
        runtime_crash
            .resume_session("sess-mt", ch_mt)
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::Conflict
    );

    // 场景 D：绑定工作区会话续跑修改文件，TurnFileSnapshotHook 锁定 turn_seq 锚点并正常落盘 file_snapshots
    let tmp_ws = temp_dir("resume-workspace-snap");
    let ws_dir = tmp_ws.path.join("ws");
    std::fs::create_dir_all(&ws_dir).unwrap();
    let note_path = ws_dir.join("note.txt");
    std::fs::write(&note_path, b"before-resume").unwrap();
    let (runtime_ws, _) = make_runtime(&tmp_ws);
    let (base_url_ws, _) = spawn_http_server(vec![
        MockReply::sse(anthropic_sse_tool_use(
            "tu_write_1",
            "write",
            json!({ "path": "note.txt", "content": "after-resume" }),
        )),
        MockReply::sse(anthropic_sse_text("已更新工作区文件")),
    ])
    .await;
    runtime_ws
        .save_provider_profile(anthropic_profile_input(
            TEST_MODEL,
            base_url_ws,
            AuthModeDto::ApiKey,
            Some(SecretString::new("sk-ant-ws-1")),
            false,
        ))
        .await
        .unwrap();

    runtime_ws
        .storage()
        .create_session(SessionRecord {
            id: "sess-ws".into(),
            title: "工作区续跑".into(),
            model: Some(TEST_MODEL.into()),
            workspace_root: Some(ws_dir.to_string_lossy().into_owned()),
            approval_mode: ApprovalMode::FullAuto,
            preset_id: None,
            created_at_ms: 100,
            updated_at_ms: 100,
        })
        .await
        .unwrap();
    runtime_ws
        .storage()
        .append_messages(
            "sess-ws",
            &[StoredMessage {
                id: "sess-ws:msg:0".into(),
                session_id: "sess-ws".into(),
                seq: 0,
                message: Message {
                    role: Role::User,
                    content: vec![ContentBlock::Text {
                        text: "修改 note.txt".into(),
                    }],
                },
                created_at_ms: 100,
            }],
        )
        .await
        .unwrap();
    runtime_ws
        .storage()
        .record_turn_outcome(&TurnOutcomeRecord {
            session_id: "sess-ws".into(),
            turn_seq: 0,
            run_id: "run-prev".into(),
            outcome: RunOutcome::Cancelled,
            finished_at_ms: 120,
        })
        .await
        .unwrap();

    let (ch_ws, cap_ws) = capture_channel(Some(Arc::clone(&runtime_ws)));
    runtime_ws.resume_session("sess-ws", ch_ws).await.unwrap();
    let envs_ws = cap_ws.wait_finished().await;
    assert!(matches!(
        envs_ws.last().unwrap().event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            ..
        }
    ));
    assert_eq!(std::fs::read(&note_path).unwrap(), b"after-resume");
    let snaps = runtime_ws
        .storage()
        .load_file_snapshots_from("sess-ws", 0)
        .await
        .unwrap();
    assert_eq!(
        snaps.len(),
        1,
        "工作区续跑写文件必须正常落盘 file_snapshots"
    );
    assert_eq!(snaps[0].turn_seq, 0);
    assert_eq!(
        snaps[0].pre_state,
        FileSnapshotPreState::Bytes(b"before-resume".to_vec())
    );
}
