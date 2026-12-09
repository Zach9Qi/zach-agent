//! `src-tauri/src/runtime` 审批串行锁生命周期、持锁二次复查竞态、`SlotAcquireGuard` 回收与配置写盘回归测试。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Barrier, Mutex, Weak};
use std::time::{Duration, Instant};

use agent_core::{
    ApprovalDecision, ApprovalHandler, ApprovalRequest, BoxFuture, CoreError, CredentialStore,
    RiskLevel, SecretString, SessionRecord, Storage, StoredMessage, ToolCallContext,
    ToolHookDecision, TraceEntry,
};
use serde_json::json;
use tauri::ipc::{Channel, InvokeResponseBody};

use crate::approval::{SessionApprovalHook, build_workspace_tools_and_engine_with_policy};
use crate::dto::{
    ApprovalDecisionDto, BuiltinToolDefaultsDto, BuiltinToolPolicyActionDto, ChatStreamEnvelope,
    ChatStreamEvent, CustomConnectionDto, DeleteProviderProfileInput, IpcErrorCode,
    ProtocolKindDto, ProviderPresetIdDto, ReasoningEffortDto, ResolveApprovalInput,
    RunFinishedOutcomeDto, SaveProviderProfileInput, SendMessageInput, SetActiveModelInput,
    SetMaxStepsInput, SetReasoningEffortInput, TokenUsageDto,
};
use crate::policy_config::PersistentPolicyConfig;
use crate::workspace::validate_and_canonicalize_workspace_root;

use super::ChatRuntime;
use super::registry::{RunApprovalContext, RunTerminalGuard, StreamEmitter};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempTestDir {
    path: PathBuf,
}

impl TempTestDir {
    fn new(tag: &str) -> Self {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "zach-agent-t048-{tag}-{}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("创建临时测试目录失败");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempTestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[derive(Default)]
struct MapCredentials {
    entries: Mutex<HashMap<String, SecretString>>,
    fail_delete: Mutex<bool>,
}

impl MapCredentials {
    fn with_key(key: &str, value: &str) -> Arc<Self> {
        let store = Self::default();
        store
            .entries
            .lock()
            .expect("锁中毒")
            .insert(key.to_owned(), SecretString::new(value));
        Arc::new(store)
    }

    fn set_fail_delete(&self, fail: bool) {
        *self.fail_delete.lock().expect("锁中毒") = fail;
    }
}

impl CredentialStore for MapCredentials {
    fn get_secret<'a>(
        &'a self,
        key: &'a str,
    ) -> BoxFuture<'a, Result<Option<SecretString>, CoreError>> {
        let val = self.entries.lock().expect("锁中毒").get(key).cloned();
        Box::pin(async move { Ok(val) })
    }

    fn set_secret<'a>(
        &'a self,
        key: &'a str,
        secret: SecretString,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.entries
            .lock()
            .expect("锁中毒")
            .insert(key.to_owned(), secret);
        Box::pin(async { Ok(()) })
    }

    fn delete_secret<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<(), CoreError>> {
        if *self.fail_delete.lock().expect("锁中毒") {
            return Box::pin(async {
                Err(CoreError::Credential {
                    message: "模拟钥匙串删除失败".into(),
                })
            });
        }
        self.entries.lock().expect("锁中毒").remove(key);
        Box::pin(async { Ok(()) })
    }
}

fn build_test_runtime(dir: &TempTestDir, creds: Arc<dyn CredentialStore>) -> ChatRuntime {
    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("构造测试 HTTP 客户端失败");
    ChatRuntime::with_components(dir.path().to_path_buf(), creds, client)
        .expect("构造测试 ChatRuntime 失败")
}

fn collect_channel() -> (
    Channel<ChatStreamEnvelope>,
    Arc<Mutex<Vec<ChatStreamEnvelope>>>,
) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let channel = Channel::new(move |body| {
        if let InvokeResponseBody::Json(raw) = body {
            let env: ChatStreamEnvelope = serde_json::from_str(&raw).expect("反序列化流事件失败");
            sink.lock().expect("锁中毒").push(env);
        }
        Ok(())
    });
    (channel, events)
}

fn make_workspace_approval_context(dir: &TempTestDir) -> (String, RunApprovalContext) {
    let ws_dir = dir.path().join("ws");
    std::fs::create_dir_all(&ws_dir).expect("创建测试工作区失败");
    let canonical = validate_and_canonicalize_workspace_root(&ws_dir.to_string_lossy())
        .expect("规范化测试工作区失败");
    let ask_write_policy = PersistentPolicyConfig {
        builtin_defaults: BuiltinToolDefaultsDto {
            file_write: BuiltinToolPolicyActionDto::Ask,
            ..BuiltinToolDefaultsDto::default()
        },
        ..PersistentPolicyConfig::default()
    };
    let (_tools, engine) = build_workspace_tools_and_engine_with_policy(
        &canonical,
        &ask_write_policy,
        &[],
        Some(&crate::test_support::test_shell()),
    )
    .expect("构造工作区策略引擎失败");
    let ctx = RunApprovalContext {
        canonical_workspace_root: canonical.clone(),
        base_engine: engine,
        shell_kind: Some(crate::test_support::test_shell().kind),
    };
    (canonical, ctx)
}

fn make_file_write_approval_request(session_id: &str, tool_use_id: &str) -> ApprovalRequest {
    ApprovalRequest {
        session_id: session_id.to_owned(),
        step_index: 0,
        tool_use_id: tool_use_id.to_owned(),
        tool_name: "file_write".to_owned(),
        arguments: json!({ "path": "notes.txt", "content": "hello" }),
        reason: "写入文件需要确认".to_owned(),
        risk_level: RiskLevel::Medium,
    }
}

fn wait_until_strong_count_at_least<T>(arc: &Arc<T>, min_count: usize) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Arc::strong_count(arc) < min_count {
        assert!(
            Instant::now() < deadline,
            "等待目标线程进入 resolve_lock 阻塞超时，当前 strong_count={}",
            Arc::strong_count(arc)
        );
        std::thread::yield_now();
    }
}

#[test]
fn resolve_approval_unknown_session_and_stale_run_never_allocate_slots() {
    let dir = TempTestDir::new("unknown-stale");
    let runtime = build_test_runtime(&dir, Arc::new(MapCredentials::default()));

    for idx in 0..200 {
        let ack = runtime
            .resolve_approval(ResolveApprovalInput {
                session_id: format!("ghost-session-{idx}"),
                run_id: format!("stale-run-{idx}"),
                tool_use_id: "call-1".into(),
                decision: ApprovalDecisionDto::Always,
                reason: None,
            })
            .expect("未知会话应幂等返回 resolved=false");
        assert!(!ack.resolved);
    }
    assert_eq!(runtime.runs.active_slot_count(), 0);

    // 活跃运行期间，使用过期 run_id 或其它未知 session_id 仍零分配、零干扰。
    let (_cancel, _broker) = runtime
        .runs
        .try_acquire("s-live", "run-live")
        .expect("抢占活跃槽位失败");
    let stale_ack = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: "s-live".into(),
            run_id: "run-old".into(),
            tool_use_id: "call-1".into(),
            decision: ApprovalDecisionDto::Once,
            reason: None,
        })
        .expect("过期 run_id 应幂等返回 resolved=false");
    assert!(!stale_ack.resolved);
    assert_eq!(runtime.runs.active_slot_count(), 1);
    assert!(runtime.is_session_active("s-live"));

    runtime.runs.release("s-live", "run-live");
    assert_eq!(runtime.runs.active_slot_count(), 0);
}

#[tokio::test]
async fn resolve_lock_is_reclaimed_on_normal_cancel_failure_abort_and_panic_exits() {
    let dir = TempTestDir::new("lock-reclaim");
    let runtime = build_test_runtime(&dir, Arc::new(MapCredentials::default()));

    // 1) 正常完成 / 取消 / 受控失败三种 RunTerminalGuard::finish 终态均立即释放槽位与 resolve_lock。
    for (idx, outcome) in [
        RunFinishedOutcomeDto::Completed,
        RunFinishedOutcomeDto::Cancelled,
        RunFinishedOutcomeDto::Failed,
    ]
    .into_iter()
    .enumerate()
    {
        let sid = format!("s-finish-{idx}");
        let rid = format!("run-finish-{idx}");
        let (_cancel, _broker) = runtime.runs.try_acquire(&sid, &rid).expect("抢占槽位失败");
        let weak = runtime
            .runs
            .running_resolve_lock_weak(&sid, &rid)
            .expect("活跃槽位应包含 resolve_lock");
        assert_eq!(weak.strong_count(), 1);

        let (ch, _events) = collect_channel();
        let emitter = Arc::new(StreamEmitter::new(sid.clone(), rid.clone(), ch));
        let guard = RunTerminalGuard::new(Arc::clone(&runtime.runs), sid.clone(), rid, emitter);
        guard.finish(outcome, TokenUsageDto::default(), None);

        assert!(!runtime.is_session_active(&sid));
        assert_eq!(runtime.runs.active_slot_count(), 0);
        assert_eq!(
            weak.strong_count(),
            0,
            "终态 {outcome:?} 释放后 resolve_lock 必须立即回收"
        );
    }

    // 2) 后台任务被 abort() 时，RunTerminalGuard::drop 必须释放槽位并回收 resolve_lock。
    {
        let (_cancel, _broker) = runtime
            .runs
            .try_acquire("s-abort", "run-abort")
            .expect("抢占槽位失败");
        let weak = runtime
            .runs
            .running_resolve_lock_weak("s-abort", "run-abort")
            .expect("活跃槽位应包含 resolve_lock");
        let (ch, events) = collect_channel();
        let emitter = Arc::new(StreamEmitter::new("s-abort".into(), "run-abort".into(), ch));
        let guard = RunTerminalGuard::new(
            Arc::clone(&runtime.runs),
            "s-abort".into(),
            "run-abort".into(),
            emitter,
        );
        let started = Arc::new(tokio::sync::Notify::new());
        let started_c = Arc::clone(&started);
        let handle = tokio::spawn(async move {
            let _hold_guard = guard;
            started_c.notify_one();
            std::future::pending::<()>().await;
        });
        started.notified().await;
        handle.abort();
        let join_err = handle.await.expect_err("abort 任务应返回 JoinError");
        assert!(join_err.is_cancelled());

        assert!(!runtime.is_session_active("s-abort"));
        assert_eq!(runtime.runs.active_slot_count(), 0);
        assert_eq!(weak.strong_count(), 0, "abort 后 resolve_lock 必须立即回收");
        let finished = events.lock().expect("锁中毒");
        assert_eq!(finished.len(), 1);
        assert!(matches!(
            finished[0].event,
            ChatStreamEvent::RunFinished {
                outcome: RunFinishedOutcomeDto::Failed,
                ..
            }
        ));
    }

    // 3) 后台任务 panic 时，RunTerminalGuard::drop 必须释放槽位并回收 resolve_lock，且同会话新运行拿到新锁。
    {
        let (_cancel, _broker) = runtime
            .runs
            .try_acquire("s-panic", "run-panic-1")
            .expect("抢占槽位失败");
        let old_weak = runtime
            .runs
            .running_resolve_lock_weak("s-panic", "run-panic-1")
            .expect("活跃槽位应包含 resolve_lock");
        let (ch, events) = collect_channel();
        let emitter = Arc::new(StreamEmitter::new(
            "s-panic".into(),
            "run-panic-1".into(),
            ch,
        ));
        let guard = RunTerminalGuard::new(
            Arc::clone(&runtime.runs),
            "s-panic".into(),
            "run-panic-1".into(),
            emitter,
        );
        let handle = tokio::spawn(async move {
            let _hold_guard = guard;
            panic!("模拟后台任务 panic");
        });
        let join_err = handle.await.expect_err("panic 任务应返回 JoinError");
        assert!(join_err.is_panic());

        assert!(!runtime.is_session_active("s-panic"));
        assert_eq!(runtime.runs.active_slot_count(), 0);
        assert_eq!(
            old_weak.strong_count(),
            0,
            "panic 后 resolve_lock 必须立即回收"
        );
        assert_eq!(events.lock().expect("锁中毒").len(), 1);

        // 同一 session_id 发起新运行：旧 run_id 审批必须返回 false，且新槽位使用全新 resolve_lock。
        let (_cancel2, _broker2) = runtime
            .runs
            .try_acquire("s-panic", "run-panic-2")
            .expect("同会话新运行应可重新抢占槽位");
        assert!(old_weak.upgrade().is_none());
        let stale_ack = runtime
            .resolve_approval(ResolveApprovalInput {
                session_id: "s-panic".into(),
                run_id: "run-panic-1".into(),
                tool_use_id: "call-1".into(),
                decision: ApprovalDecisionDto::Once,
                reason: None,
            })
            .expect("旧 run_id 应返回 resolved=false");
        assert!(!stale_ack.resolved);
        runtime.runs.release("s-panic", "run-panic-2");
        assert_eq!(runtime.runs.active_slot_count(), 0);
    }
}

enum CreateSessionHook {
    FailStorage,
    BlockUntilDropped(Arc<tokio::sync::Notify>),
}

struct InterceptCreateStorage {
    runs: Arc<super::RunRegistry>,
    observed_lock: Arc<Mutex<Option<Weak<Mutex<()>>>>>,
    mode: CreateSessionHook,
}

impl Storage for InterceptCreateStorage {
    fn create_session(&self, session: SessionRecord) -> BoxFuture<'_, Result<(), CoreError>> {
        // 在 create_session 被调用时，spawn_message_run 已抢占槽位且尚未 disarm SlotAcquireGuard。
        let weak = {
            let active = self.runs.active_slot_count();
            assert_eq!(active, 1, "create_session 期间必须已持有 Running 槽位");
            self.runs.running_approval_slot_any(&session.id)
        };
        *self.observed_lock.lock().expect("锁中毒") = weak;

        match &self.mode {
            CreateSessionHook::FailStorage => Box::pin(async {
                Err(CoreError::Storage {
                    message: "模拟建会话落库失败".into(),
                })
            }),
            CreateSessionHook::BlockUntilDropped(entered) => {
                let entered = Arc::clone(entered);
                Box::pin(async move {
                    entered.notify_one();
                    std::future::pending::<Result<(), CoreError>>().await
                })
            }
        }
    }

    fn get_session<'a>(
        &'a self,
        _session_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(async { Ok(None) })
    }

    fn list_sessions(&self) -> BoxFuture<'_, Result<Vec<SessionRecord>, CoreError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn append_messages<'a>(
        &'a self,
        _session_id: &'a str,
        _messages: &'a [StoredMessage],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async { Ok(()) })
    }

    fn load_messages<'a>(
        &'a self,
        _session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<StoredMessage>, CoreError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn append_traces<'a>(
        &'a self,
        _session_id: &'a str,
        _entries: &'a [TraceEntry],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async { Ok(()) })
    }

    fn load_traces<'a>(
        &'a self,
        _session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TraceEntry>, CoreError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn rename_session<'a>(
        &'a self,
        _session_id: &'a str,
        _title: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(async { Ok(None) })
    }

    fn update_session_workspace<'a>(
        &'a self,
        _session_id: &'a str,
        _workspace_root: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(async { Ok(None) })
    }

    fn delete_session<'a>(
        &'a self,
        _session_id: &'a str,
    ) -> BoxFuture<'a, Result<bool, CoreError>> {
        Box::pin(async { Ok(false) })
    }

    fn append_file_snapshots<'a>(
        &'a self,
        _session_id: &'a str,
        _snapshots: &'a [agent_core::FileSnapshotRecord],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async { Ok(()) })
    }

    fn load_file_snapshots_from<'a>(
        &'a self,
        _session_id: &'a str,
        _from_turn_seq: u64,
    ) -> BoxFuture<'a, Result<Vec<agent_core::FileSnapshotRecord>, CoreError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn rewind_session_to<'a>(
        &'a self,
        session_id: &'a str,
        _from_seq: u64,
        _from_turn_seq: u64,
    ) -> BoxFuture<'a, Result<SessionRecord, CoreError>> {
        let msg = format!("会话 `{session_id}` 不存在");
        Box::pin(async move { Err(CoreError::InvalidInput { message: msg }) })
    }
}

impl super::RunRegistry {
    fn running_approval_slot_any(&self, session_id: &str) -> Option<Weak<Mutex<()>>> {
        // 仅本测试模块用于验证未暴露 run_id 前的 SlotAcquireGuard 锁回收。
        let runs_id = self.active_run_id_for_test(session_id)?;
        self.running_resolve_lock_weak(session_id, &runs_id)
    }
}

async fn configure_active_profile(runtime: &ChatRuntime) {
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "test-prof".into(),
            name: "测试配置".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: "https://api.example.invalid".into(),
                auth_mode: None,
                include_usage: None,
            }),
            max_output_tokens: None,
            synced_models: vec!["claude-sonnet-4-5".into()],
            custom_models: vec![],
            api_key: Some(SecretString::new("sk-ant-test-secret")),
            clear_api_key: false,
            activate: Some(true),
            preferred_model: Some("claude-sonnet-4-5".into()),
        })
        .await
        .expect("配置测试 Profile 失败");
}

#[tokio::test]
async fn slot_acquire_guard_reclaims_slot_and_resolve_lock_on_error_and_future_cancel() {
    // 1) try_acquire 后、disarm 前 create_session 返回错误：SlotAcquireGuard 回收槽位与 resolve_lock。
    {
        let dir = TempTestDir::new("acquire-err");
        let observed = Arc::new(Mutex::new(None));
        let mut runtime = build_test_runtime(&dir, Arc::new(MapCredentials::default()));
        configure_active_profile(&runtime).await;
        let storage = Arc::new(InterceptCreateStorage {
            runs: Arc::clone(&runtime.runs),
            observed_lock: Arc::clone(&observed),
            mode: CreateSessionHook::FailStorage,
        });
        runtime = runtime.with_storage(storage);

        let (ch, _events) = collect_channel();
        let err = runtime
            .spawn_message_run(
                SendMessageInput {
                    session_id: None,
                    content: "触发落库失败".into(),
                    workspace_root: None,
                },
                ch,
            )
            .await
            .expect_err("create_session 失败应向上返回 STORAGE_ERROR");
        assert_eq!(err.code, IpcErrorCode::StorageError);
        assert_eq!(runtime.runs.active_slot_count(), 0);
        let weak = observed
            .lock()
            .expect("锁中毒")
            .clone()
            .expect("应在 create_session 期间观测到已抢占的 resolve_lock");
        assert_eq!(
            weak.strong_count(),
            0,
            "SlotAcquireGuard 失败退出后 resolve_lock 必须立即回收"
        );
    }

    // 2) try_acquire 后、disarm 前 spawn_message_run Future 被取消 drop：SlotAcquireGuard 回收槽位与 resolve_lock。
    {
        let dir = TempTestDir::new("acquire-cancel");
        let observed = Arc::new(Mutex::new(None));
        let entered = Arc::new(tokio::sync::Notify::new());
        let mut runtime = build_test_runtime(&dir, Arc::new(MapCredentials::default()));
        configure_active_profile(&runtime).await;
        let storage = Arc::new(InterceptCreateStorage {
            runs: Arc::clone(&runtime.runs),
            observed_lock: Arc::clone(&observed),
            mode: CreateSessionHook::BlockUntilDropped(Arc::clone(&entered)),
        });
        runtime = runtime.with_storage(storage);

        let (ch, _events) = collect_channel();
        {
            let run_fut = runtime.spawn_message_run(
                SendMessageInput {
                    session_id: None,
                    content: "触发中途取消".into(),
                    workspace_root: None,
                },
                ch,
            );
            tokio::pin!(run_fut);
            tokio::select! {
                _ = &mut run_fut => panic!("预期在 create_session 处挂起"),
                () = entered.notified() => {}
            }
            // 此刻仍持有 SlotAcquireGuard，离开块即 drop(run_fut) 模拟 Future 取消。
            assert_eq!(runtime.runs.active_slot_count(), 1);
        }

        assert_eq!(runtime.runs.active_slot_count(), 0);
        let weak = observed
            .lock()
            .expect("锁中毒")
            .clone()
            .expect("应在 create_session 挂起前观测到已抢占的 resolve_lock");
        assert_eq!(
            weak.strong_count(),
            0,
            "SlotAcquireGuard 在 Future 取消 drop 后必须立即回收 resolve_lock"
        );
    }
}

#[tokio::test]
async fn resolve_approval_rechecks_slot_after_locking_on_release_and_context_attachment() {
    // 场景 A：线程 A 持 resolve_lock 期间运行释放槽位（broker 仍残留 pending slot），
    // 等待同一锁的线程 B 获锁后经二次复查必须返回 resolved=false 且绝不污染 SessionApprovalStore。
    {
        let dir = TempTestDir::new("recheck-release");
        let (_canonical, ctx) = make_workspace_approval_context(&dir);
        let runtime = Arc::new(build_test_runtime(
            &dir,
            Arc::new(MapCredentials::default()),
        ));
        let (cancel, broker) = runtime
            .runs
            .try_acquire("s-recheck-rel", "run-1")
            .expect("抢占槽位失败");
        runtime
            .runs
            .set_running_approval_context("s-recheck-rel", "run-1", ctx);
        let _pending_wait = broker.request_approval(
            make_file_write_approval_request("s-recheck-rel", "call-1"),
            cancel.token(),
        );

        let slot = runtime
            .runs
            .running_approval_slot("s-recheck-rel", "run-1")
            .expect("活跃槽位应存在");
        let lock_arc = Arc::clone(&slot.resolve_lock);
        drop(slot);
        let hold_guard = lock_arc.lock().expect("锁中毒");

        let runtime_b = Arc::clone(&runtime);
        let thread_b = std::thread::spawn(move || {
            runtime_b.resolve_approval(ResolveApprovalInput {
                session_id: "s-recheck-rel".into(),
                run_id: "run-1".into(),
                tool_use_id: "call-1".into(),
                decision: ApprovalDecisionDto::Always,
                reason: None,
            })
        });

        // strong_count 达到 3（lock_arc + SessionSlot + 线程 B initial_slot）即表明线程 B 已越过首查并阻塞在 lock()。
        wait_until_strong_count_at_least(&lock_arc, 3);
        // 模拟 RunTerminalGuard::drop 先于 ApprovalWaitFuture::drop 释放槽位。
        runtime.runs.release("s-recheck-rel", "run-1");
        assert_eq!(runtime.runs.active_slot_count(), 0);

        drop(hold_guard);
        let ack = thread_b
            .join()
            .expect("线程 B 不应 panic")
            .expect("二次复查未命中应返回 Ok(resolved=false)");
        assert!(!ack.resolved, "槽位已释放时二次复查必须返回 resolved=false");
        assert!(
            !runtime
                .session_approvals()
                .has_any_for_session("s-recheck-rel"),
            "越期审批绝不可污染 SessionApprovalStore"
        );
        assert!(
            broker.is_pending_for("s-recheck-rel", "call-1"),
            "越期审批绝不可解锁已释放槽位的 broker"
        );
        drop(lock_arc);
    }

    // 场景 B：线程 A 持 resolve_lock 时 approval_context 尚未挂载（None）；
    // 线程 B 越过首查并阻塞等锁期间挂载 approval_context，获锁后经二次复查必须读到新上下文并成功升级 Always。
    {
        let dir = TempTestDir::new("recheck-ctx");
        let (canonical, ctx) = make_workspace_approval_context(&dir);
        let base_engine_for_probe = Arc::clone(&ctx.base_engine);
        let runtime = Arc::new(build_test_runtime(
            &dir,
            Arc::new(MapCredentials::default()),
        ));
        let (cancel, broker) = runtime
            .runs
            .try_acquire("s-recheck-ctx", "run-1")
            .expect("抢占槽位失败");
        let wait_fut = broker.request_approval(
            make_file_write_approval_request("s-recheck-ctx", "call-ctx"),
            cancel.token(),
        );

        let slot = runtime
            .runs
            .running_approval_slot("s-recheck-ctx", "run-1")
            .expect("活跃槽位应存在");
        assert!(slot.approval_context.is_none());
        let lock_arc = Arc::clone(&slot.resolve_lock);
        drop(slot);
        let hold_guard = lock_arc.lock().expect("锁中毒");

        let runtime_b = Arc::clone(&runtime);
        let thread_b = std::thread::spawn(move || {
            runtime_b.resolve_approval(ResolveApprovalInput {
                session_id: "s-recheck-ctx".into(),
                run_id: "run-1".into(),
                tool_use_id: "call-ctx".into(),
                decision: ApprovalDecisionDto::Always,
                reason: None,
            })
        });

        wait_until_strong_count_at_least(&lock_arc, 3);
        runtime
            .runs
            .set_running_approval_context("s-recheck-ctx", "run-1", ctx);

        drop(hold_guard);
        let ack = thread_b
            .join()
            .expect("线程 B 不应 panic")
            .expect("二次复查应读取刚写入的 approval_context 并允许升级 Always");
        assert!(ack.resolved);
        assert!(
            runtime
                .session_approvals()
                .has_any_for_session("s-recheck-ctx")
        );
        let decision = wait_fut.await.expect("审批 Future 应被 Approve 唤醒");
        assert_eq!(decision, ApprovalDecision::Approve);

        // 校验新写入的会话规则在后续同目录写入时通过 SessionApprovalHook 免审放行。
        let hook = SessionApprovalHook::new(
            "s-recheck-ctx".into(),
            canonical,
            Arc::clone(&base_engine_for_probe),
            Arc::clone(runtime.session_approvals()),
            Some(crate::test_support::test_shell().kind),
        );
        let probe_call = ToolCallContext {
            session_id: "s-recheck-ctx".into(),
            step_index: 1,
            tool_use_id: "call-next".into(),
            tool_name: "file_write".into(),
            arguments: json!({ "path": "notes.txt", "content": "next" }),
        };
        assert_eq!(hook.evaluate_decision(&probe_call), ToolHookDecision::Allow);
        runtime.runs.release("s-recheck-ctx", "run-1");
    }
}

#[tokio::test]
async fn concurrent_resolve_approval_serializes_same_run_and_rolls_back_on_wakeup_failure() {
    let dir = TempTestDir::new("concurrent-serial");
    let (_canonical, ctx) = make_workspace_approval_context(&dir);
    let runtime = Arc::new(build_test_runtime(
        &dir,
        Arc::new(MapCredentials::default()),
    ));
    let (cancel, broker) = runtime
        .runs
        .try_acquire("s-race", "run-race")
        .expect("抢占槽位失败");
    runtime
        .runs
        .set_running_approval_context("s-race", "run-race", ctx);
    let wait_fut = broker.request_approval(
        make_file_write_approval_request("s-race", "call-race"),
        cancel.token(),
    );

    const WORKERS: usize = 8;
    let barrier = Arc::new(Barrier::new(WORKERS));
    let mut handles = Vec::with_capacity(WORKERS);
    for idx in 0..WORKERS {
        let rt = Arc::clone(&runtime);
        let bar = Arc::clone(&barrier);
        let decision = if idx % 2 == 0 {
            ApprovalDecisionDto::Always
        } else {
            ApprovalDecisionDto::Deny
        };
        handles.push(std::thread::spawn(move || {
            bar.wait();
            let res = rt.resolve_approval(ResolveApprovalInput {
                session_id: "s-race".into(),
                run_id: "run-race".into(),
                tool_use_id: "call-race".into(),
                decision,
                reason: Some("并发拒绝".into()),
            });
            (decision, res)
        }));
    }

    let mut winners = Vec::new();
    for handle in handles {
        let (decision, res) = handle.join().expect("并发审批线程不应 panic");
        let ack = res.expect("合法审批不应报错");
        if ack.resolved {
            winners.push(decision);
        }
    }

    assert_eq!(winners.len(), 1, "并发 resolve_approval 必须且仅有一条胜出");
    let final_decision = wait_fut.await.expect("审批 Future 必须收到唯一裁决");
    match winners[0] {
        ApprovalDecisionDto::Always => {
            assert_eq!(final_decision, ApprovalDecision::Approve);
            assert!(runtime.session_approvals().has_any_for_session("s-race"));
        }
        ApprovalDecisionDto::Deny => {
            assert!(matches!(final_decision, ApprovalDecision::Deny { .. }));
            assert!(
                !runtime.session_approvals().has_any_for_session("s-race"),
                "Deny 胜出时败北的 Always 绝不可残留任何会话规则"
            );
        }
        ApprovalDecisionDto::Once => unreachable!(),
    }

    // 唤醒目标已消耗后再提交 Always，必须返回 resolved=false 且不追加规则。
    runtime.session_approvals().clear_session("s-race");
    let after_ack = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: "s-race".into(),
            run_id: "run-race".into(),
            tool_use_id: "call-race".into(),
            decision: ApprovalDecisionDto::Always,
            reason: None,
        })
        .expect("重复 Always 应幂等返回 resolved=false");
    assert!(!after_ack.resolved);
    assert!(!runtime.session_approvals().has_any_for_session("s-race"));

    runtime.runs.release("s-race", "run-race");
    assert_eq!(runtime.runs.active_slot_count(), 0);
}

#[tokio::test]
async fn persist_connection_store_keeps_five_config_ops_and_keychain_atomicity_consistent() {
    let dir = TempTestDir::new("persist-store");
    let creds = MapCredentials::with_key("profile:p1", "sk-initial");
    let runtime = build_test_runtime(&dir, Arc::clone(&creds) as Arc<dyn CredentialStore>);

    // 1) save_provider_profile
    let st = runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "p1".into(),
            name: "主力".into(),
            preset: ProviderPresetIdDto::Openai,
            custom: None,
            max_output_tokens: None,
            synced_models: vec!["gpt-5".into(), "gpt-5-mini".into()],
            custom_models: vec![],
            api_key: Some(SecretString::new("sk-saved-1")),
            clear_api_key: false,
            activate: Some(true),
            preferred_model: Some("gpt-5".into()),
        })
        .await
        .expect("保存配置失败");
    assert_eq!(st.active_profile_id.as_deref(), Some("p1"));
    assert_eq!(st.active_model.as_deref(), Some("gpt-5"));

    // 2) set_active_model
    let st = runtime
        .set_active_model(SetActiveModelInput {
            profile_id: "p1".into(),
            model: "gpt-5-mini".into(),
        })
        .await
        .expect("切换模型失败");
    assert_eq!(st.active_model.as_deref(), Some("gpt-5-mini"));

    // 3) set_reasoning_effort（全局通用思考档位，只写 settings.json）
    let st = runtime
        .set_reasoning_effort(SetReasoningEffortInput {
            effort: Some(ReasoningEffortDto::High),
        })
        .await
        .expect("设置推理强度失败");
    assert_eq!(st.reasoning_effort, Some(ReasoningEffortDto::High));

    // 4) set_max_steps
    let st = runtime
        .set_max_steps(SetMaxStepsInput {
            max_steps: Some(24),
        })
        .await
        .expect("设置最大步数失败");
    assert_eq!(st.max_steps, Some(24));

    // 5) delete_provider_profile：钥匙串删除失败时绝不修改磁盘与内存状态；恢复后正常删除。
    creds.set_fail_delete(true);
    let err = runtime
        .delete_provider_profile(DeleteProviderProfileInput {
            profile_id: "p1".into(),
        })
        .await
        .expect_err("钥匙串失败应返回 CREDENTIAL_ERROR");
    assert_eq!(err.code, IpcErrorCode::CredentialError);
    assert!(
        runtime
            .get_runtime_status()
            .await
            .profiles
            .iter()
            .any(|p| p.id == "p1"),
        "钥匙串删除失败时不得移除磁盘/内存中的 p1"
    );

    creds.set_fail_delete(false);
    let st = runtime
        .delete_provider_profile(DeleteProviderProfileInput {
            profile_id: "p1".into(),
        })
        .await
        .expect("删除配置失败");
    assert!(!st.profiles.iter().any(|p| p.id == "p1"));
    assert_eq!(st.max_steps, Some(24));

    // 重载磁盘确认持久化一致。
    let reloaded = build_test_runtime(&dir, creds);
    let reloaded_status = reloaded.get_runtime_status().await;
    assert!(!reloaded_status.profiles.iter().any(|p| p.id == "p1"));
    assert_eq!(reloaded_status.max_steps, Some(24));
}
