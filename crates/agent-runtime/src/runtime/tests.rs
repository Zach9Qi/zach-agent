#![cfg(test)]
//! `crates/agent-runtime/src/runtime` 审批串行锁生命周期、持锁二次复查竞态、`SlotAcquireGuard` 回收与配置写盘回归测试。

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

use super::registry::{RunApprovalContext, RunTerminalGuard, StreamEmitter};
use super::{ChatRuntime, StreamSink};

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

struct VecStreamSink(Arc<Mutex<Vec<ChatStreamEnvelope>>>);

impl StreamSink for VecStreamSink {
    fn send(&self, envelope: ChatStreamEnvelope) -> Result<(), String> {
        self.0.lock().expect("锁中毒").push(envelope);
        Ok(())
    }
}

fn collect_channel() -> (Arc<dyn StreamSink>, Arc<Mutex<Vec<ChatStreamEnvelope>>>) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink: Arc<dyn StreamSink> = Arc::new(VecStreamSink(Arc::clone(&events)));
    (sink, events)
}

fn make_workspace_approval_context(dir: &TempTestDir) -> (String, RunApprovalContext) {
    let ws_dir = dir.path().join("ws");
    std::fs::create_dir_all(&ws_dir).expect("创建测试工作区失败");
    let canonical = validate_and_canonicalize_workspace_root(&ws_dir.to_string_lossy())
        .expect("规范化测试工作区失败");
    let ask_write_policy = PersistentPolicyConfig {
        builtin_defaults: BuiltinToolDefaultsDto {
            write: BuiltinToolPolicyActionDto::Ask,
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
        tool_name: "write".to_owned(),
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
    assert_eq!(runtime.sessions.runs().active_slot_count(), 0);

    // 活跃运行期间，使用过期 run_id 或其它未知 session_id 仍零分配、零干扰。
    let (_cancel, _broker) = runtime
        .sessions
        .runs()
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
    assert_eq!(runtime.sessions.runs().active_slot_count(), 1);
    assert!(runtime.is_session_active("s-live"));

    runtime.sessions.runs().release("s-live", "run-live");
    assert_eq!(runtime.sessions.runs().active_slot_count(), 0);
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
        let (_cancel, _broker) = runtime
            .sessions
            .runs()
            .try_acquire(&sid, &rid)
            .expect("抢占槽位失败");
        let weak = runtime
            .sessions
            .runs()
            .running_resolve_lock_weak(&sid, &rid)
            .expect("活跃槽位应包含 resolve_lock");
        assert_eq!(weak.strong_count(), 1);

        let (ch, _events) = collect_channel();
        let emitter = Arc::new(StreamEmitter::new(sid.clone(), rid.clone(), ch));
        let guard = RunTerminalGuard::new(
            Arc::clone(runtime.sessions.runs()),
            sid.clone(),
            rid,
            emitter,
        );
        guard.finish(outcome, TokenUsageDto::default(), 1_733_100_000_000, None);

        assert!(!runtime.is_session_active(&sid));
        assert_eq!(runtime.sessions.runs().active_slot_count(), 0);
        assert_eq!(
            weak.strong_count(),
            0,
            "终态 {outcome:?} 释放后 resolve_lock 必须立即回收"
        );
    }

    // 2) 后台任务被 abort() 时，RunTerminalGuard::drop 必须释放槽位并回收 resolve_lock。
    {
        let (_cancel, _broker) = runtime
            .sessions
            .runs()
            .try_acquire("s-abort", "run-abort")
            .expect("抢占槽位失败");
        let weak = runtime
            .sessions
            .runs()
            .running_resolve_lock_weak("s-abort", "run-abort")
            .expect("活跃槽位应包含 resolve_lock");
        let (ch, events) = collect_channel();
        let emitter = Arc::new(StreamEmitter::new("s-abort".into(), "run-abort".into(), ch));
        let guard = RunTerminalGuard::new(
            Arc::clone(runtime.sessions.runs()),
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
        assert_eq!(runtime.sessions.runs().active_slot_count(), 0);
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
            .sessions
            .runs()
            .try_acquire("s-panic", "run-panic-1")
            .expect("抢占槽位失败");
        let old_weak = runtime
            .sessions
            .runs()
            .running_resolve_lock_weak("s-panic", "run-panic-1")
            .expect("活跃槽位应包含 resolve_lock");
        let (ch, events) = collect_channel();
        let emitter = Arc::new(StreamEmitter::new(
            "s-panic".into(),
            "run-panic-1".into(),
            ch,
        ));
        let guard = RunTerminalGuard::new(
            Arc::clone(runtime.sessions.runs()),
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
        assert_eq!(runtime.sessions.runs().active_slot_count(), 0);
        assert_eq!(
            old_weak.strong_count(),
            0,
            "panic 后 resolve_lock 必须立即回收"
        );
        assert_eq!(events.lock().expect("锁中毒").len(), 1);

        // 同一 session_id 发起新运行：旧 run_id 审批必须返回 false，且新槽位使用全新 resolve_lock。
        let (_cancel2, _broker2) = runtime
            .sessions
            .runs()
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
        runtime.sessions.runs().release("s-panic", "run-panic-2");
        assert_eq!(runtime.sessions.runs().active_slot_count(), 0);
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

    fn record_turn_outcome<'a>(
        &'a self,
        _record: &'a agent_core::TurnOutcomeRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async { Ok(()) })
    }

    fn load_turn_outcomes<'a>(
        &'a self,
        _session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<agent_core::TurnOutcomeRecord>, CoreError>> {
        Box::pin(async { Ok(Vec::new()) })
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

    fn append_compaction<'a>(
        &'a self,
        _record: &'a agent_core::CompactionRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async { Ok(()) })
    }

    fn load_compactions<'a>(
        &'a self,
        _session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<agent_core::CompactionRecord>, CoreError>> {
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
            model_overrides: Default::default(),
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
            runs: Arc::clone(runtime.sessions.runs()),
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
        assert_eq!(runtime.sessions.runs().active_slot_count(), 0);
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
            runs: Arc::clone(runtime.sessions.runs()),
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
            assert_eq!(runtime.sessions.runs().active_slot_count(), 1);
        }

        assert_eq!(runtime.sessions.runs().active_slot_count(), 0);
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
            .sessions
            .runs()
            .try_acquire("s-recheck-rel", "run-1")
            .expect("抢占槽位失败");
        runtime
            .sessions
            .runs()
            .set_running_approval_context("s-recheck-rel", "run-1", ctx);
        let _pending_wait = broker.request_approval(
            make_file_write_approval_request("s-recheck-rel", "call-1"),
            cancel.token(),
        );

        let slot = runtime
            .sessions
            .runs()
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
        runtime.sessions.runs().release("s-recheck-rel", "run-1");
        assert_eq!(runtime.sessions.runs().active_slot_count(), 0);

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
            .sessions
            .runs()
            .try_acquire("s-recheck-ctx", "run-1")
            .expect("抢占槽位失败");
        let wait_fut = broker.request_approval(
            make_file_write_approval_request("s-recheck-ctx", "call-ctx"),
            cancel.token(),
        );

        let slot = runtime
            .sessions
            .runs()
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
            .sessions
            .runs()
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
            tool_name: "write".into(),
            arguments: json!({ "path": "notes.txt", "content": "next" }),
        };
        assert_eq!(hook.evaluate_decision(&probe_call), ToolHookDecision::Allow);
        runtime.sessions.runs().release("s-recheck-ctx", "run-1");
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
        .sessions
        .runs()
        .try_acquire("s-race", "run-race")
        .expect("抢占槽位失败");
    runtime
        .sessions
        .runs()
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

    runtime.sessions.runs().release("s-race", "run-race");
    assert_eq!(runtime.sessions.runs().active_slot_count(), 0);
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
            model_overrides: Default::default(),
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

struct ToggleFailStorage {
    inner: super::InMemoryStorage,
    fail_snapshots: std::sync::atomic::AtomicBool,
}

impl ToggleFailStorage {
    fn new() -> Self {
        Self {
            inner: super::InMemoryStorage::new(),
            fail_snapshots: std::sync::atomic::AtomicBool::new(false),
        }
    }
}

impl Storage for ToggleFailStorage {
    fn create_session<'a>(
        &'a self,
        session: SessionRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.inner.create_session(session)
    }
    fn get_session<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        self.inner.get_session(session_id)
    }
    fn list_sessions<'a>(&'a self) -> BoxFuture<'a, Result<Vec<SessionRecord>, CoreError>> {
        self.inner.list_sessions()
    }
    fn rename_session<'a>(
        &'a self,
        session_id: &'a str,
        title: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        self.inner.rename_session(session_id, title)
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
    fn update_session_workspace<'a>(
        &'a self,
        session_id: &'a str,
        workspace_root: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        self.inner
            .update_session_workspace(session_id, workspace_root)
    }
    fn load_messages<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<StoredMessage>, CoreError>> {
        self.inner.load_messages(session_id)
    }
    fn append_messages<'a>(
        &'a self,
        session_id: &'a str,
        messages: &'a [StoredMessage],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.inner.append_messages(session_id, messages)
    }
    fn append_traces<'a>(
        &'a self,
        session_id: &'a str,
        traces: &'a [TraceEntry],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.inner.append_traces(session_id, traces)
    }
    fn load_traces<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TraceEntry>, CoreError>> {
        self.inner.load_traces(session_id)
    }
    fn append_file_snapshots<'a>(
        &'a self,
        session_id: &'a str,
        snapshots: &'a [agent_core::FileSnapshotRecord],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        if self.fail_snapshots.load(Ordering::SeqCst) {
            return Box::pin(async {
                Err(CoreError::Storage {
                    message: "模拟快照表写入失败".into(),
                })
            });
        }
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
async fn snapshot_hook_rejects_unanchored_record_skips_on_event_db_writes_and_retains_on_flush_error()
 {
    use agent_core::{
        AgentEvent, CapturedFileChange, FileSnapshotPreState, FileSnapshotRecorder, Hook,
        RunOutcome, TokenUsage, ToolCallContext, ToolOutput, ToolResultContent,
    };

    let storage = Arc::new(ToggleFailStorage::new());
    storage
        .create_session(SessionRecord {
            id: "s-snap".into(),
            title: "快照测试".into(),
            model: None,
            workspace_root: Some("/ws".into()),
            created_at_ms: 1000,
            updated_at_ms: 1000,
        })
        .await
        .expect("创建测试会话失败");

    let hook = super::TurnFileSnapshotHook::new(
        "s-snap".into(),
        "run-snap".into(),
        Arc::clone(&storage) as Arc<dyn Storage>,
    );

    let sample_change = |bytes: &[u8]| CapturedFileChange {
        workspace_root: "/ws".into(),
        canonical_path: "/ws/a.txt".into(),
        relative_path: Some("a.txt".into()),
        inside_workspace: true,
        path_key: "/ws/a.txt".into(),
        pre_state: FileSnapshotPreState::Bytes(bytes.to_vec()),
        created_parents: Vec::new(),
    };

    // 1. 未锚定 turn_seq 前调用 record_file_change 必须显式报错且绝不落入 turn_seq = 0。
    let err = hook
        .record_file_change(sample_change(b"before-anchor"))
        .expect_err("未收到 UserMessagePersisted 锚点前必须拒绝记录快照");
    assert!(err.to_string().contains("turn_seq"));
    assert_eq!(hook.pending_count(), 0);

    // 2. 其他会话的 UserMessagePersisted 不得误锚定当前会话。
    hook.on_event(&AgentEvent::UserMessagePersisted {
        session_id: "other-session".into(),
        message_id: "other-session:msg:1".into(),
        turn_seq: 1,
        created_at_ms: 1100,
    })
    .await;
    assert!(
        hook.record_file_change(sample_change(b"still-unanchored"))
            .is_err()
    );

    // 3. 收到本会话 UserMessagePersisted 后锚定 turn_seq = 4，同路径多次写入只留首次原状。
    hook.on_event(&AgentEvent::UserMessagePersisted {
        session_id: "s-snap".into(),
        message_id: "s-snap:msg:4".into(),
        turn_seq: 4,
        created_at_ms: 1200,
    })
    .await;
    hook.record_file_change(sample_change(b"first-bytes"))
        .expect("首次记录应成功");
    hook.record_file_change(sample_change(b"second-bytes"))
        .expect("同路径二次记录应幂等去重");
    assert_eq!(hook.pending_count(), 1);

    // 4. on_event(RunFinished) 绝不执行写库。
    hook.on_event(&AgentEvent::RunFinished {
        session_id: "s-snap".into(),
        outcome: RunOutcome::Completed,
        usage: TokenUsage::default(),
        finished_at_ms: 1300,
    })
    .await;
    assert_eq!(hook.pending_count(), 1);
    assert!(
        storage
            .load_file_snapshots_from("s-snap", 0)
            .await
            .unwrap()
            .is_empty(),
        "on_event(RunFinished) 绝不能偷偷写库"
    );

    // 5. after_tool 刷盘失败时向上透出错误并完整保留缓冲。
    storage.fail_snapshots.store(true, Ordering::SeqCst);
    let call = ToolCallContext {
        session_id: "s-snap".into(),
        step_index: 0,
        tool_use_id: "tu-1".into(),
        tool_name: "write".into(),
        arguments: serde_json::json!({}),
    };
    let mut output = ToolOutput {
        content: vec![ToolResultContent::Text("ok".into())],
        is_error: false,
        display_text: None,
    };
    let flush_err = hook
        .after_tool(&call, &mut output)
        .await
        .expect_err("写库失败必须向上透出");
    assert!(flush_err.to_string().contains("模拟快照表写入失败"));
    assert_eq!(hook.pending_count(), 1, "刷盘失败后不得丢弃未落盘缓冲");

    // 6. 存储恢复后显式 flush().await 成功落盘并清空缓冲，且内容保持首次原状与正确 turn_seq。
    storage.fail_snapshots.store(false, Ordering::SeqCst);
    hook.flush().await.expect("重试刷盘应成功");
    assert_eq!(hook.pending_count(), 0);
    let persisted = storage
        .load_file_snapshots_from("s-snap", 4)
        .await
        .expect("查询快照失败");
    assert_eq!(persisted.len(), 1);
    assert_eq!(persisted[0].turn_seq, 4);
    assert_eq!(
        persisted[0].pre_state,
        FileSnapshotPreState::Bytes(b"first-bytes".to_vec())
    );
}

#[test]
fn rewind_slot_guard_enforces_mutual_exclusion_and_reclaims_on_drop() {
    let registry = super::RunRegistry::new();
    let sid = "s-rewind-lock";

    registry
        .ensure_idle(sid)
        .expect("空闲会话应通过 ensure_idle");

    // 持有 Rewinding 槽位时阻断运行、删除、切换工作区、重入回退与预览，cancel 返回 false。
    {
        let _rewind_guard = registry
            .try_acquire_rewind(sid)
            .expect("空闲会话应允许抢占 Rewinding 槽位");
        assert!(registry.is_rewinding(sid));
        assert!(!registry.is_active(sid));
        assert_eq!(
            registry.ensure_idle(sid).expect_err("应拒绝预览").code,
            IpcErrorCode::RunAlreadyActive
        );
        assert_eq!(
            registry
                .try_acquire(sid, "run-1")
                .expect_err("应拒绝并发运行")
                .code,
            IpcErrorCode::RunAlreadyActive
        );
        assert_eq!(
            registry
                .try_acquire_delete(sid)
                .expect_err("应拒绝并发删除")
                .code,
            IpcErrorCode::RunAlreadyActive
        );
        assert_eq!(
            registry
                .try_acquire_workspace_update(sid)
                .expect_err("应拒绝并发切工作区")
                .code,
            IpcErrorCode::RunAlreadyActive
        );
        assert_eq!(
            registry
                .try_acquire_rewind(sid)
                .expect_err("应拒绝重入回退")
                .code,
            IpcErrorCode::RunAlreadyActive
        );
        assert!(!registry.cancel(sid, None));
    }

    assert!(!registry.is_rewinding(sid));
    assert_eq!(registry.active_slot_count(), 0);
    registry.ensure_idle(sid).expect("释放后应恢复空闲");

    // 其他活跃槽位（Deleting / UpdatingWorkspace / Running）也必须阻断 ensure_idle 与 try_acquire_rewind。
    {
        let _del = registry.try_acquire_delete(sid).unwrap();
        assert_eq!(
            registry.ensure_idle(sid).unwrap_err().code,
            IpcErrorCode::RunAlreadyActive
        );
        assert_eq!(
            registry.try_acquire_rewind(sid).unwrap_err().code,
            IpcErrorCode::RunAlreadyActive
        );
    }
    {
        let _ws = registry.try_acquire_workspace_update(sid).unwrap();
        assert_eq!(
            registry.ensure_idle(sid).unwrap_err().code,
            IpcErrorCode::RunAlreadyActive
        );
        assert_eq!(
            registry.try_acquire_rewind(sid).unwrap_err().code,
            IpcErrorCode::RunAlreadyActive
        );
    }
}

#[test]
fn compact_slot_guard_enforces_pairwise_mutual_exclusion_and_cancel() {
    let registry = super::RunRegistry::new();
    let sid = "s-compact-lock";

    // 1. 持有 Compacting 槽位时阻断 Running / Deleting / UpdatingWorkspace / Rewinding / 重入 Compacting 与 ensure_idle。
    {
        let guard: crate::CompactSlotGuard<'_> = registry
            .acquire_compacting(sid, "cmp-1")
            .expect("空闲会话应允许抢占 Compacting 槽位");
        assert!(registry.is_compacting(sid));
        assert!(!registry.is_active(sid));
        assert_eq!(guard.compaction_id(), "cmp-1");
        let cancel_token = guard.cancel_token();
        assert!(!cancel_token.is_cancelled());

        assert_eq!(
            registry.ensure_idle(sid).unwrap_err().code,
            IpcErrorCode::RunAlreadyActive
        );
        assert_eq!(
            registry.try_acquire(sid, "run-1").unwrap_err().code,
            IpcErrorCode::RunAlreadyActive
        );
        assert_eq!(
            registry.try_acquire_delete(sid).unwrap_err().code,
            IpcErrorCode::RunAlreadyActive
        );
        assert_eq!(
            registry.try_acquire_workspace_update(sid).unwrap_err().code,
            IpcErrorCode::RunAlreadyActive
        );
        assert_eq!(
            registry.try_acquire_rewind(sid).unwrap_err().code,
            IpcErrorCode::RunAlreadyActive
        );
        assert_eq!(
            registry.acquire_compacting(sid, "cmp-2").unwrap_err().code,
            IpcErrorCode::RunAlreadyActive
        );

        // cancel 与 Running 同语义：不匹配 ID 返回 false 且不触发取消，None 或匹配 ID 触发取消并返回 true。
        assert!(!registry.cancel(sid, Some("wrong-cmp-id")));
        assert!(!cancel_token.is_cancelled());
        assert!(registry.cancel(sid, None));
        assert!(cancel_token.is_cancelled());
    }
    assert!(!registry.is_compacting(sid));
    assert_eq!(registry.active_slot_count(), 0);
    assert!(!registry.cancel(sid, None));

    // 显式传匹配 compaction_id 同样触发取消。
    {
        let guard = registry.acquire_compacting(sid, "cmp-match").unwrap();
        let token = guard.cancel_token();
        assert!(registry.cancel(sid, Some("cmp-match")));
        assert!(token.is_cancelled());
    }

    // 2. 反向互斥：Running / Deleting / UpdatingWorkspace / Rewinding 均阻断 acquire_compacting。
    {
        let (_cancel, _broker) = registry.try_acquire(sid, "run-hold").unwrap();
        assert_eq!(
            registry
                .acquire_compacting(sid, "cmp-vs-run")
                .unwrap_err()
                .code,
            IpcErrorCode::RunAlreadyActive
        );
        registry.release(sid, "run-hold");
    }
    {
        let _del = registry.try_acquire_delete(sid).unwrap();
        assert_eq!(
            registry
                .acquire_compacting(sid, "cmp-vs-del")
                .unwrap_err()
                .code,
            IpcErrorCode::RunAlreadyActive
        );
    }
    {
        let _ws = registry.try_acquire_workspace_update(sid).unwrap();
        assert_eq!(
            registry
                .acquire_compacting(sid, "cmp-vs-ws")
                .unwrap_err()
                .code,
            IpcErrorCode::RunAlreadyActive
        );
    }
    {
        let _rew = registry.try_acquire_rewind(sid).unwrap();
        assert_eq!(
            registry
                .acquire_compacting(sid, "cmp-vs-rew")
                .unwrap_err()
                .code,
            IpcErrorCode::RunAlreadyActive
        );
    }
    assert_eq!(registry.active_slot_count(), 0);
}

#[tokio::test]
async fn compact_slot_guard_reclaims_on_error_panic_future_drop_and_prevents_aba() {
    let registry = Arc::new(super::RunRegistry::new());
    let sid = "s-compact-raii";

    // 1. 异步任务错误返回时自动释放槽位。
    async fn fail_while_compacting(
        reg: &super::RunRegistry,
        sid: &str,
    ) -> Result<(), IpcErrorCode> {
        let _guard = reg.acquire_compacting(sid, "cmp-err").map_err(|e| e.code)?;
        assert!(reg.is_compacting(sid));
        Err(IpcErrorCode::InternalError)
    }
    assert_eq!(
        fail_while_compacting(&registry, sid).await.unwrap_err(),
        IpcErrorCode::InternalError
    );
    assert!(!registry.is_compacting(sid));
    assert_eq!(registry.active_slot_count(), 0);

    // 2. 后台任务 panic 时自动释放槽位。
    let reg_panic = Arc::clone(&registry);
    let panic_handle = tokio::spawn(async move {
        let _guard = reg_panic
            .acquire_compacting("s-compact-raii", "cmp-panic")
            .unwrap();
        panic!("模拟压缩任务 panic");
    });
    assert!(panic_handle.await.unwrap_err().is_panic());
    assert!(!registry.is_compacting(sid));
    assert_eq!(registry.active_slot_count(), 0);

    // 3. Future 在挂起期间被取消 drop（tokio::select! / abort）时自动释放槽位。
    let entered = Arc::new(tokio::sync::Notify::new());
    let entered_c = Arc::clone(&entered);
    {
        let reg_drop = Arc::clone(&registry);
        let fut = async move {
            let _guard = reg_drop.acquire_compacting(sid, "cmp-drop").unwrap();
            entered_c.notify_one();
            std::future::pending::<()>().await;
        };
        tokio::pin!(fut);
        tokio::select! {
            () = &mut fut => panic!("预期在挂起处被取消"),
            () = entered.notified() => {}
        }
        assert!(registry.is_compacting(sid));
    }
    assert!(!registry.is_compacting(sid));
    assert_eq!(registry.active_slot_count(), 0);

    // 4. ABA 防护：mismatch compaction_id 的 release_compacting 及旧守卫 drop 绝不误释放新槽位。
    let guard_old = registry.acquire_compacting(sid, "cmp-old").unwrap();
    registry.release_compacting(sid, "cmp-wrong");
    assert!(registry.is_compacting(sid));

    registry.release_compacting(sid, "cmp-old");
    assert!(!registry.is_compacting(sid));

    let _guard_new = registry.acquire_compacting(sid, "cmp-new").unwrap();
    drop(guard_old);
    assert!(
        registry.is_compacting(sid),
        "旧 CompactSlotGuard drop 不得误释放新抢占的 Compacting 槽位"
    );
    assert_eq!(registry.active_slot_count(), 1);
    drop(_guard_new);
    assert_eq!(registry.active_slot_count(), 0);

    // release_compacting 不得释放 Running 等其余类型槽位。
    let (_cancel, _broker) = registry.try_acquire(sid, "run-keep").unwrap();
    registry.release_compacting(sid, "run-keep");
    assert!(registry.is_active(sid));
    registry.release(sid, "run-keep");
    assert_eq!(registry.active_slot_count(), 0);
}

fn build_openai_override_save_input(
    id: &str,
    name: &str,
    api_key: Option<&str>,
    preferred: Option<&str>,
    model_overrides: std::collections::BTreeMap<String, crate::dto::ModelOverrideDto>,
) -> SaveProviderProfileInput {
    SaveProviderProfileInput {
        id: id.into(),
        name: name.into(),
        preset: ProviderPresetIdDto::Openai,
        custom: None,
        max_output_tokens: None,
        synced_models: vec!["custom-llm".into(), "gpt-5".into()],
        custom_models: vec![],
        api_key: api_key.map(SecretString::new),
        clear_api_key: false,
        activate: Some(true),
        preferred_model: preferred.map(str::to_owned),
        model_overrides,
    }
}

#[tokio::test]
async fn save_provider_profile_round_trips_and_validates_model_overrides() {
    use std::collections::BTreeMap;

    use crate::dto::{FlatModelPricingDto, MetadataSourceDto, ModelOverrideDto};
    use crate::model_overrides::ModelOverrideConfig;

    let dir = TempTestDir::new("roundtrip-model-overrides");
    let providers_path = dir.path().join(crate::PROVIDERS_CONFIG_FILENAME);
    let runtime = build_test_runtime(&dir, Arc::new(MapCredentials::default()));

    let expected_override = ModelOverrideDto {
        display_name: Some("自建大模型".into()),
        context_window: Some(160_000),
        max_output_tokens: Some(8_192),
        pricing: Some(FlatModelPricingDto {
            input_per_million: 1.5,
            output_per_million: 6.0,
            cache_read_per_million: Some(0.15),
            cache_write_per_million: None,
        }),
    };
    let mut raw_override = expected_override.clone();
    raw_override.display_name = Some(" 自建大模型 ".into());

    // 1. 新建 Profile 时校验归一化 modelOverrides 并返回 resolvedModels。
    let status = runtime
        .save_provider_profile(build_openai_override_save_input(
            "prof-existing",
            "初始配置",
            Some("sk-initial-key"),
            Some("custom-llm"),
            BTreeMap::from([(" custom-llm ".to_owned(), raw_override)]),
        ))
        .await
        .expect("带 modelOverrides 保存配置应成功");

    let expected_dto = BTreeMap::from([("custom-llm".to_owned(), expected_override.clone())]);
    let expected_cfg = BTreeMap::from([(
        "custom-llm".to_owned(),
        ModelOverrideConfig::from(&expected_override),
    )]);
    let profile_dto = status
        .profiles
        .iter()
        .find(|p| p.id == "prof-existing")
        .expect("应返回新建配置");
    assert_eq!(profile_dto.model_overrides, expected_dto);
    assert_eq!(
        profile_dto.resolved_models["custom-llm"].context_window,
        160_000
    );
    assert_eq!(
        profile_dto.resolved_models["custom-llm"].context_window_source,
        MetadataSourceDto::Override
    );
    assert_eq!(
        profile_dto.resolved_models["gpt-5"].context_window_source,
        MetadataSourceDto::Catalog
    );
    assert_eq!(
        crate::load_provider_store_or_default(&providers_path)
            .find_profile("prof-existing")
            .unwrap()
            .model_overrides,
        expected_cfg
    );

    // 2. 非法窗口值必须被拒绝且不改写磁盘。
    for bad_window in [1_023u64, 10_000_001u64] {
        let bad = BTreeMap::from([(
            "custom-llm".to_owned(),
            ModelOverrideDto {
                context_window: Some(bad_window),
                ..ModelOverrideDto::default()
            },
        )]);
        let err = runtime
            .save_provider_profile(build_openai_override_save_input(
                "prof-existing",
                "新名称",
                None,
                Some("custom-llm"),
                bad,
            ))
            .await
            .expect_err("越界窗口覆写应被拒绝");
        assert_eq!(err.code, IpcErrorCode::InvalidInput);
    }
    assert_eq!(
        crate::load_provider_store_or_default(&providers_path)
            .find_profile("prof-existing")
            .unwrap()
            .model_overrides,
        expected_cfg
    );

    // 3. 更新为仅改窗口覆写时仍继承目录定价，新建另一 Profile 不影响既有覆写。
    let updated_entry = ModelOverrideDto {
        context_window: Some(256_000),
        ..ModelOverrideDto::default()
    };
    let updated_dto = BTreeMap::from([("gpt-5".to_owned(), updated_entry.clone())]);
    let updated_cfg = BTreeMap::from([(
        "gpt-5".to_owned(),
        ModelOverrideConfig::from(&updated_entry),
    )]);
    let updated_status = runtime
        .save_provider_profile(build_openai_override_save_input(
            "prof-existing",
            "新名称",
            Some("sk-updated-key"),
            Some("gpt-5"),
            updated_dto.clone(),
        ))
        .await
        .expect("更新 modelOverrides 应成功");
    let updated_profile = updated_status
        .profiles
        .iter()
        .find(|p| p.id == "prof-existing")
        .unwrap();
    assert_eq!(updated_profile.model_overrides, updated_dto);
    assert_eq!(
        updated_profile.resolved_models["gpt-5"].context_window,
        256_000
    );
    assert_eq!(
        updated_profile.resolved_models["gpt-5"].pricing_source,
        Some(MetadataSourceDto::Catalog)
    );

    runtime
        .save_provider_profile(build_openai_override_save_input(
            "prof-new",
            "新建配置",
            Some("sk-new-key"),
            None,
            BTreeMap::new(),
        ))
        .await
        .expect("新建 Profile 应成功");
    let reloaded = crate::load_provider_store_or_default(&providers_path);
    assert_eq!(
        reloaded
            .find_profile("prof-existing")
            .unwrap()
            .model_overrides,
        updated_cfg
    );
    assert!(
        reloaded
            .find_profile("prof-new")
            .unwrap()
            .model_overrides
            .is_empty()
    );
}

async fn seed_unbound_rewind_edge_session(
    runtime: &ChatRuntime,
    sid: &str,
    missing_ws: &std::path::Path,
) {
    use agent_core::{ContentBlock, FileSnapshotPreState, FileSnapshotRecord, Message, Role};

    runtime
        .storage()
        .create_session(SessionRecord {
            id: sid.into(),
            title: "边界测试".into(),
            model: None,
            workspace_root: None,
            created_at_ms: 1000,
            updated_at_ms: 3000,
        })
        .await
        .expect("创建边界测试会话失败");
    runtime
        .storage()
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
                            text: "第一轮".into(),
                        }],
                    },
                    created_at_ms: 1100,
                },
                StoredMessage {
                    id: format!("{sid}:msg:1"),
                    session_id: sid.into(),
                    seq: 1,
                    message: Message {
                        role: Role::Assistant,
                        content: vec![ContentBlock::ToolUse {
                            id: "tu-term-old".into(),
                            name: "exec".into(),
                            input: serde_json::json!({ "command": "echo old" }),
                        }],
                    },
                    created_at_ms: 1200,
                },
                StoredMessage {
                    id: format!("{sid}:msg:2"),
                    session_id: sid.into(),
                    seq: 2,
                    message: Message {
                        role: Role::User,
                        content: vec![ContentBlock::Text {
                            text: "第二轮".into(),
                        }],
                    },
                    created_at_ms: 2100,
                },
                StoredMessage {
                    id: format!("{sid}:msg:3"),
                    session_id: sid.into(),
                    seq: 3,
                    message: Message {
                        role: Role::Assistant,
                        content: vec![ContentBlock::Text {
                            text: "第二轮回复".into(),
                        }],
                    },
                    created_at_ms: 2200,
                },
            ],
        )
        .await
        .expect("写入边界测试消息失败");

    let missing_file = missing_ws.join("lost.txt");
    runtime
        .storage()
        .append_file_snapshots(
            sid,
            &[FileSnapshotRecord {
                id: "run-2:snap:0".into(),
                session_id: sid.into(),
                turn_seq: 2,
                run_id: "run-2".into(),
                workspace_root: missing_ws.to_string_lossy().into_owned(),
                canonical_path: missing_file.to_string_lossy().into_owned(),
                relative_path: Some("lost.txt".into()),
                inside_workspace: true,
                path_key: workspace_sandbox::snapshot_path_key(&missing_file),
                pre_state: FileSnapshotPreState::Bytes(b"old".to_vec()),
                created_parents: Vec::new(),
                created_at_ms: 2150,
            }],
        )
        .await
        .expect("写入边界测试快照失败");
}

#[tokio::test]
async fn rewind_ops_handle_missing_workspace_dir_unbound_session_running_slot_and_message_terminal_fallback()
 {
    use crate::dto::RewindSessionInput;
    use agent_core::{ContentBlock, FileSnapshotPreState, FileSnapshotRecord, Message, Role};

    let dir = TempTestDir::new("rewind-edge");
    let runtime = build_test_runtime(&dir, Arc::new(MapCredentials::default()));
    let sid = "s-rewind-edge";
    let missing_ws = dir.path().join("deleted-ws");

    // 创建未绑定工作区（workspace_root = None）的会话，含两轮消息且无 Trace：
    // 第 1 轮消息里含 terminal_exec ToolUse；第 2 轮不含 terminal_exec；第 2 轮含一条指向已删目录的快照。
    seed_unbound_rewind_edge_session(&runtime, sid, &missing_ws).await;

    // 1. 活跃 Running 槽位存在时 preview_rewind 与 rewind_session 均返回 RUN_ALREADY_ACTIVE。
    {
        let (_cancel, _broker) = runtime
            .sessions
            .runs()
            .try_acquire(sid, "run-busy")
            .unwrap();
        let req = RewindSessionInput {
            session_id: sid.into(),
            message_id: format!("{sid}:msg:2"),
        };
        assert_eq!(
            runtime.preview_rewind(req.clone()).await.unwrap_err().code,
            IpcErrorCode::RunAlreadyActive
        );
        assert_eq!(
            runtime.rewind_session(req).await.unwrap_err().code,
            IpcErrorCode::RunAlreadyActive
        );
        runtime.sessions.runs().release(sid, "run-busy");
    }

    // 2. 回退第 2 轮（无 Trace，但第 1 轮 messages 含 terminal_exec）：hasTerminalExec 必须为 false，
    //    且因快照指向的 deleted-ws 不存在，preview_rewind 返回 blockedReason，rewind_session 报 INVALID_WORKSPACE 且零删库。
    let p2 = runtime
        .preview_rewind(RewindSessionInput {
            session_id: sid.into(),
            message_id: format!("{sid}:msg:2"),
        })
        .await
        .expect("失效目录应经 preview_rewind 的 blockedReason 返回");
    assert!(
        !p2.has_terminal_exec,
        "seq >= target_seq 过滤不得误报第 1 轮消息中的 terminal_exec"
    );
    assert!(p2.blocked_reason.is_some());
    assert_eq!(p2.affected_files.len(), 1);

    let err = runtime
        .rewind_session(RewindSessionInput {
            session_id: sid.into(),
            message_id: format!("{sid}:msg:2"),
        })
        .await
        .expect_err("历史工作区目录不存在时 rewind_session 必须拒绝");
    assert_eq!(err.code, IpcErrorCode::InvalidWorkspace);
    assert_eq!(
        runtime.storage().load_messages(sid).await.unwrap().len(),
        4,
        "拒绝执行时不得截断消息表"
    );

    // 3. 回退第 1 轮：即使无 Trace，兜底扫描 messages(seq >= 0) 必须检测到 terminal_exec。
    let p1 = runtime
        .preview_rewind(RewindSessionInput {
            session_id: sid.into(),
            message_id: format!("{sid}:msg:0"),
        })
        .await
        .unwrap();
    assert!(
        p1.has_terminal_exec,
        "无 Trace 时应从 messages(seq >= target_seq) 检出 terminal_exec"
    );
    assert_eq!(p1.removed_user_turns, 2);
    assert_eq!(p1.subsequent_user_turns, 1);

    // 4. 即使当前会话已解绑工作区（workspace_root = None），只要历史快照目录恢复存在即可通过预检无死锁。
    std::fs::create_dir_all(&missing_ws).unwrap();
    let canon_ws = std::fs::canonicalize(&missing_ws).unwrap();
    let canon_file = workspace_sandbox::strip_display_path(&canon_ws).join("lost.txt");
    // 写入与规范目录匹配的新快照并验证解绑会话仍可直接回退第 2 轮。
    runtime
        .storage()
        .rewind_session_to(sid, 2, 2)
        .await
        .unwrap();
    runtime
        .storage()
        .append_messages(
            sid,
            &[StoredMessage {
                id: format!("{sid}:msg:2"),
                session_id: sid.into(),
                seq: 2,
                message: Message {
                    role: Role::User,
                    content: vec![ContentBlock::Text {
                        text: "第二轮重写".into(),
                    }],
                },
                created_at_ms: 2500,
            }],
        )
        .await
        .unwrap();
    runtime
        .storage()
        .append_file_snapshots(
            sid,
            &[FileSnapshotRecord {
                id: "run-3:snap:0".into(),
                session_id: sid.into(),
                turn_seq: 2,
                run_id: "run-3".into(),
                workspace_root: workspace_sandbox::strip_display_path(&canon_ws)
                    .to_string_lossy()
                    .into_owned(),
                canonical_path: canon_file.to_string_lossy().into_owned(),
                relative_path: Some("lost.txt".into()),
                inside_workspace: true,
                path_key: workspace_sandbox::snapshot_path_key(&canon_file),
                pre_state: FileSnapshotPreState::Bytes(b"restored-while-unbound".to_vec()),
                created_parents: Vec::new(),
                created_at_ms: 2550,
            }],
        )
        .await
        .unwrap();
    let p2_unbound = runtime
        .preview_rewind(RewindSessionInput {
            session_id: sid.into(),
            message_id: format!("{sid}:msg:2"),
        })
        .await
        .unwrap();
    assert_eq!(p2_unbound.blocked_reason, None);
    let rewound = runtime
        .rewind_session(RewindSessionInput {
            session_id: sid.into(),
            message_id: format!("{sid}:msg:2"),
        })
        .await
        .expect("解绑工作区会话按快照自身工作区目录应成功回退");
    assert_eq!(rewound.restored_file_count, 1);
    assert_eq!(
        std::fs::read_to_string(&canon_file).unwrap(),
        "restored-while-unbound"
    );
}

async fn spawn_static_complete_anthropic_provider() -> Arc<dyn agent_core::ModelProvider> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("绑定本地 mock TcpListener 失败");
    let base_url = format!(
        "http://{}",
        listener.local_addr().expect("读取本地监听地址失败")
    );
    let sse = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_flush\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":10,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"完成正文\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    );
    tokio::spawn(async move {
        if let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let _ = socket.read(&mut buf).await;
            let raw = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sse}",
                sse.len(),
            );
            let _ = socket.write_all(raw.as_bytes()).await;
        }
    });

    let creds = MapCredentials::with_key("anthropic", "sk-test-flush");
    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("构造测试 reqwest Client 失败");
    let config = provider_anthropic::AnthropicConfig {
        base_url,
        ..provider_anthropic::AnthropicConfig::default()
    };
    Arc::new(provider_anthropic::AnthropicProvider::with_client(
        config, creds, client,
    ))
}

#[tokio::test]
async fn spawn_background_turn_surfaces_end_of_turn_flush_failure_when_core_returns_ok() {
    use agent_core::{
        AgentEvent, AgentRuntime, CapturedFileChange, ContentBlock, FileSnapshotPreState,
        FileSnapshotRecorder, Hook, Message, Role, TurnRequest,
    };

    let storage = Arc::new(ToggleFailStorage::new());
    storage
        .create_session(SessionRecord {
            id: "s-ok-flush-fail".into(),
            title: "轮末刷盘失败测试".into(),
            model: Some("claude-sonnet-4-5".into()),
            workspace_root: Some("/ws".into()),
            created_at_ms: 1000,
            updated_at_ms: 1000,
        })
        .await
        .expect("创建测试会话失败");
    storage.fail_snapshots.store(true, Ordering::SeqCst);

    let snapshot_hook = Arc::new(super::TurnFileSnapshotHook::new(
        "s-ok-flush-fail".into(),
        "run-ok-flush".into(),
        Arc::clone(&storage) as Arc<dyn Storage>,
    ));
    // 模拟已有未刷盘缓冲（例如工具落盘后、after_tool 执行前遇取消导致轮内未刷盘），
    // 而本次 agent_runtime 返回 Ok(RunResult { outcome: Completed })。
    snapshot_hook
        .on_event(&AgentEvent::UserMessagePersisted {
            session_id: "s-ok-flush-fail".into(),
            message_id: "s-ok-flush-fail:msg:0".into(),
            turn_seq: 0,
            created_at_ms: 1100,
        })
        .await;
    snapshot_hook
        .record_file_change(CapturedFileChange {
            workspace_root: "/ws".into(),
            canonical_path: "/ws/pending.txt".into(),
            relative_path: Some("pending.txt".into()),
            inside_workspace: true,
            path_key: "/ws/pending.txt".into(),
            pre_state: FileSnapshotPreState::Bytes(b"orig".to_vec()),
            created_parents: Vec::new(),
        })
        .expect("缓冲快照应成功");
    assert_eq!(snapshot_hook.pending_count(), 1);

    let runs = Arc::new(super::RunRegistry::new());
    let (cancel_source, _broker) = runs
        .try_acquire("s-ok-flush-fail", "run-ok-flush")
        .expect("抢占运行槽位失败");
    let (ch, events) = collect_channel();
    let emitter = Arc::new(StreamEmitter::new(
        "s-ok-flush-fail".into(),
        "run-ok-flush".into(),
        ch,
    ));
    let guard = RunTerminalGuard::new(
        Arc::clone(&runs),
        "s-ok-flush-fail".into(),
        "run-ok-flush".into(),
        Arc::clone(&emitter),
    );
    let provider = spawn_static_complete_anthropic_provider().await;
    let agent_runtime =
        AgentRuntime::new(provider).with_storage(Arc::clone(&storage) as Arc<dyn Storage>);
    let mut req = TurnRequest::new(
        "s-ok-flush-fail",
        "claude-sonnet-4-5",
        vec![Message {
            role: Role::User,
            content: vec![ContentBlock::Text {
                text: "仅纯文本回复".into(),
            }],
        }],
    );
    req.run_id = Some("run-ok-flush".into());

    let handle = super::turn_runner::spawn_background_turn(
        agent_runtime,
        req,
        cancel_source,
        super::LiveModelProgressTracker::new(),
        Some(Arc::clone(&snapshot_hook)),
        emitter,
        guard,
    );
    handle.await.expect("后台任务不应 panic");

    assert_eq!(runs.active_slot_count(), 0, "结束时必须释放 Running 槽位");
    assert_eq!(
        snapshot_hook.pending_count(),
        1,
        "轮末刷盘失败时必须保留未落盘快照缓冲"
    );
    let finished = events
        .lock()
        .expect("锁中毒")
        .iter()
        .find_map(|env| match &env.event {
            ChatStreamEvent::RunFinished {
                outcome,
                usage,
                error,
                ..
            } => Some((*outcome, *usage, error.clone())),
            _ => None,
        })
        .expect("应发出 RunFinished");
    assert_eq!(
        finished.0,
        RunFinishedOutcomeDto::Failed,
        "内核返回 Ok 但轮末快照强刷失败必须转为 Failed 而非吞错返回 Completed"
    );
    assert_eq!(finished.1.input_tokens, 10);
    assert_eq!(finished.1.output_tokens, 5);
    let err = finished.2.expect("应携带结构化存储错误");
    assert_eq!(err.code, IpcErrorCode::StorageError);
    assert!(err.message.contains("模拟快照表写入失败"));
}

async fn seed_turn_outcomes_parity_session(storage: &dyn Storage, sid: &str) {
    use agent_core::{
        ContentBlock, Message, Role, StopReason, TokenUsage, TraceStepStatus, TraceToolRecord,
        TraceToolStatus,
    };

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
                            text: "第一轮".into(),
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
                        content: vec![
                            ContentBlock::Text {
                                text: "先查文件".into(),
                            },
                            ContentBlock::ToolUse {
                                id: "tu-0".into(),
                                name: "read".into(),
                                input: json!({ "path": "a.txt" }),
                            },
                        ],
                    },
                    created_at_ms: 1_200,
                },
                StoredMessage {
                    id: format!("{sid}:msg:2"),
                    session_id: sid.into(),
                    seq: 2,
                    message: Message {
                        role: Role::Tool,
                        content: vec![ContentBlock::ToolResult {
                            tool_use_id: "tu-0".into(),
                            content: vec![agent_core::ToolResultContent::Text("ok".into())],
                            is_error: false,
                        }],
                    },
                    created_at_ms: 1_200,
                },
                StoredMessage {
                    id: format!("{sid}:msg:3"),
                    session_id: sid.into(),
                    seq: 3,
                    message: Message {
                        role: Role::User,
                        content: vec![ContentBlock::Text {
                            text: "第二轮".into(),
                        }],
                    },
                    created_at_ms: 3_000,
                },
                StoredMessage {
                    id: format!("{sid}:msg:4"),
                    session_id: sid.into(),
                    seq: 4,
                    message: Message {
                        role: Role::Assistant,
                        content: vec![ContentBlock::Text {
                            text: "第二轮回答".into(),
                        }],
                    },
                    created_at_ms: 3_100,
                },
            ],
        )
        .await
        .expect("写消息失败");

    storage
        .append_traces(
            sid,
            &[
                TraceEntry {
                    id: "run-0:step:0".into(),
                    session_id: sid.into(),
                    run_id: "run-0".into(),
                    turn_seq: 0,
                    step_index: 0,
                    status: TraceStepStatus::Completed,
                    error: None,
                    model: Some("claude-sonnet-4-5".into()),
                    duration_ms: 100,
                    first_token_ms: Some(20),
                    model_duration_ms: Some(80),
                    stop_reason: Some(StopReason::ToolUse),
                    usage: TokenUsage::default(),
                    tool_calls: vec![TraceToolRecord {
                        tool_use_id: "tu-0".into(),
                        tool_name: "read".into(),
                        arguments: json!({ "path": "a.txt" }),
                        output: agent_core::ToolOutput {
                            content: vec![agent_core::ToolResultContent::Text("ok".into())],
                            is_error: false,
                            display_text: None,
                        },
                        duration_ms: 10,
                        status: TraceToolStatus::Completed,
                    }],
                    context_through_seq: None,
                    context_hard_truncated: false,
                    context_compaction_id: None,
                    cost_micro_usd: None,
                    created_at_ms: 1_300,
                },
                TraceEntry {
                    id: "run-3:step:0".into(),
                    session_id: sid.into(),
                    run_id: "run-3".into(),
                    turn_seq: 3,
                    step_index: 0,
                    status: TraceStepStatus::Completed,
                    error: None,
                    model: Some("claude-sonnet-4-5".into()),
                    duration_ms: 50,
                    first_token_ms: Some(10),
                    model_duration_ms: Some(40),
                    stop_reason: Some(StopReason::EndTurn),
                    usage: TokenUsage::default(),
                    tool_calls: Vec::new(),
                    context_through_seq: None,
                    context_hard_truncated: false,
                    context_compaction_id: None,
                    cost_micro_usd: None,
                    created_at_ms: 3_200,
                },
            ],
        )
        .await
        .expect("写 Trace 失败");
}

#[tokio::test]
async fn in_memory_storage_and_rewind_session_preserve_turn_outcomes_parity() {
    use agent_core::{RunOutcome, TurnOutcomeRecord};

    use crate::dto::{RewindSessionInput, SessionIdInput};

    let dir = TempTestDir::new("mem-turn-outcomes");
    let runtime = build_test_runtime(&dir, Arc::new(MapCredentials::default()));
    let storage = runtime.sessions.storage();

    // 1. InMemoryStorage 校验、脱敏、覆写与 updated_at_ms 推进
    assert!(matches!(
        storage
            .record_turn_outcome(&TurnOutcomeRecord {
                session_id: "  ".into(),
                turn_seq: 0,
                run_id: "r0".into(),
                outcome: RunOutcome::Completed,
                finished_at_ms: 100,
            })
            .await,
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(matches!(
        storage
            .record_turn_outcome(&TurnOutcomeRecord {
                session_id: "missing".into(),
                turn_seq: 0,
                run_id: "r0".into(),
                outcome: RunOutcome::Completed,
                finished_at_ms: 100,
            })
            .await,
        Err(CoreError::Storage { .. })
    ));

    storage
        .create_session(SessionRecord {
            id: "s-mem".into(),
            title: "内存终态测试".into(),
            model: Some("claude-sonnet-4-5".into()),
            workspace_root: None,
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        })
        .await
        .expect("创建会话失败");

    storage
        .record_turn_outcome(&TurnOutcomeRecord {
            session_id: "s-mem".into(),
            turn_seq: 0,
            run_id: "run-0-fail".into(),
            outcome: RunOutcome::Failed {
                error: "Bearer sk-ant-api03-MEMSECRET1234567890abcdef".into(),
            },
            finished_at_ms: 2_000,
        })
        .await
        .expect("写 Failed 终态失败");
    let loaded_fail = storage.load_turn_outcomes("s-mem").await.unwrap();
    assert!(matches!(
        &loaded_fail[0].outcome,
        RunOutcome::Failed { error } if !error.contains("sk-ant-api03-MEMSECRET1234567890abcdef")
    ));

    seed_turn_outcomes_parity_session(storage.as_ref(), "s-mem").await;

    // 覆盖第 0 轮终态为 Cancelled（时间戳 2500 高于消息与 Trace），写入第 1 轮 Completed（时间戳 3600）
    storage
        .record_turn_outcome(&TurnOutcomeRecord {
            session_id: "s-mem".into(),
            turn_seq: 0,
            run_id: "run-0".into(),
            outcome: RunOutcome::Cancelled,
            finished_at_ms: 2_500,
        })
        .await
        .expect("覆盖第 0 轮终态失败");
    storage
        .record_turn_outcome(&TurnOutcomeRecord {
            session_id: "s-mem".into(),
            turn_seq: 3,
            run_id: "run-3".into(),
            outcome: RunOutcome::Completed,
            finished_at_ms: 3_600,
        })
        .await
        .expect("写入第 1 轮终态失败");

    let session_before = storage.get_session("s-mem").await.unwrap().unwrap();
    assert_eq!(session_before.updated_at_ms, 3_600);

    // 2. get_session_detail 必须加载 turn_outcomes：第 0 轮投影为 Cancelled 且时间为 2500
    let detail_before = runtime
        .get_session_detail(SessionIdInput {
            session_id: "s-mem".into(),
        })
        .await
        .expect("get_session_detail 失败");
    assert_eq!(detail_before.messages.len(), 4);
    assert_eq!(
        detail_before.messages[1].status,
        Some(RunFinishedOutcomeDto::Cancelled)
    );
    assert_eq!(detail_before.messages[1].created_at_ms, 2_500);
    assert_eq!(detail_before.messages[1].steps.len(), 1);

    // 3. rewind_session 回退第 2 轮：截断 turn_seq >= 3 的 turn_outcomes、updated_at_ms 纳入剩余 2500
    let rewound = runtime
        .rewind_session(RewindSessionInput {
            session_id: "s-mem".into(),
            message_id: "s-mem:msg:3".into(),
        })
        .await
        .expect("rewind_session 失败");
    assert_eq!(rewound.detail.session.updated_at_ms, 2_500);
    assert_eq!(rewound.detail.messages.len(), 2);
    assert_eq!(
        rewound.detail.messages[1].status,
        Some(RunFinishedOutcomeDto::Cancelled),
        "rewind_session 返回的 SessionDetailDto 必须加载剩余 turn_outcomes"
    );
    assert_eq!(rewound.detail.messages[1].created_at_ms, 2_500);
    let remaining_outcomes = storage.load_turn_outcomes("s-mem").await.unwrap();
    assert_eq!(remaining_outcomes.len(), 1);
    assert_eq!(remaining_outcomes[0].turn_seq, 0);

    // 4. 回退首轮：四表全清，updated_at_ms 回落 created_at_ms (1000)
    let rewound_all = runtime
        .rewind_session(RewindSessionInput {
            session_id: "s-mem".into(),
            message_id: "s-mem:msg:0".into(),
        })
        .await
        .expect("首轮 rewind_session 失败");
    assert_eq!(rewound_all.detail.session.updated_at_ms, 1_000);
    assert!(rewound_all.detail.messages.is_empty());
    assert!(
        storage
            .load_turn_outcomes("s-mem")
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn in_memory_storage_compactions_validation_redaction_and_rewind_parity() {
    use agent_core::{CompactionDetails, CompactionRecord, CompactionTriggerKind};

    use crate::InMemoryStorage;

    let storage = InMemoryStorage::new();
    storage
        .create_session(SessionRecord {
            id: "s-cmp".into(),
            title: "内存压缩".into(),
            model: None,
            workspace_root: None,
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        })
        .await
        .unwrap();

    let make = |id: &str, anchor: u64, src_max: u64, first_kept: u64, summary: &str, ts: i64| {
        CompactionRecord {
            id: id.into(),
            session_id: "s-cmp".into(),
            anchor_turn_seq: anchor,
            source_max_seq: src_max,
            first_kept_seq: first_kept,
            summary_text: summary.into(),
            details: CompactionDetails {
                trigger_kind: CompactionTriggerKind::Manual,
                model: Some("claude-sonnet-4-5".into()),
                tokens_before: 50_000,
                tokens_after: 8_000,
                usage: None,
                read_files: Vec::new(),
                modified_files: Vec::new(),
                focus_prompt: Some("保留 sk-ant-api03-MEMLEAK01".into()),
                cost_micro_usd: None,
            },
            created_at_ms: ts,
        }
    };

    // 非法不变量直接拒绝
    assert!(matches!(
        storage
            .append_compaction(&make("bad", 0, 2, 2, "ok", 2_000))
            .await,
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(matches!(
        storage
            .append_compaction(&make("bad2", 0, 1, 2, "   ", 2_000))
            .await,
        Err(CoreError::InvalidInput { .. })
    ));

    storage
        .append_compaction(&make("c2", 2, 5, 6, "摘要2", 9_000))
        .await
        .unwrap();
    storage
        .append_compaction(&make("c1", 0, 1, 2, "含 Bearer mem_secret_123", 5_000))
        .await
        .unwrap();

    let loaded = storage.load_compactions("s-cmp").await.unwrap();
    assert_eq!(loaded.len(), 2);
    assert_eq!(loaded[0].id, "c1");
    assert_eq!(loaded[1].id, "c2");
    assert!(!loaded[0].summary_text.contains("mem_secret_123"));
    assert!(loaded[0].summary_text.contains("[REDACTED]"));
    assert!(
        !loaded[0]
            .details
            .focus_prompt
            .as_deref()
            .unwrap()
            .contains("MEMLEAK01")
    );

    // 回退 Turn 3 (6, 6)：保留 c1 + c2，updated_at_ms = 9_000
    let s1 = storage.rewind_session_to("s-cmp", 6, 6).await.unwrap();
    assert_eq!(s1.updated_at_ms, 9_000);
    assert_eq!(storage.load_compactions("s-cmp").await.unwrap().len(), 2);

    // 回退 Turn 2 (2, 2)：保留 c1，删除 c2，updated_at_ms = 5_000
    let s2 = storage.rewind_session_to("s-cmp", 2, 2).await.unwrap();
    assert_eq!(s2.updated_at_ms, 5_000);
    let rem = storage.load_compactions("s-cmp").await.unwrap();
    assert_eq!(rem.len(), 1);
    assert_eq!(rem[0].id, "c1");

    // 回退 Turn 1 (0, 0)：全清，updated_at_ms = 1_000
    let s3 = storage.rewind_session_to("s-cmp", 0, 0).await.unwrap();
    assert_eq!(s3.updated_at_ms, 1_000);
    assert!(storage.load_compactions("s-cmp").await.unwrap().is_empty());

    // 重复主键拒绝与删会话级联清理
    let rec = make("c-del", 0, 1, 2, "待删除", 2_000);
    storage.append_compaction(&rec).await.unwrap();
    assert!(matches!(
        storage.append_compaction(&rec).await,
        Err(CoreError::Storage { .. })
    ));
    assert!(storage.delete_session("s-cmp").await.unwrap());
    assert!(storage.load_compactions("s-cmp").await.unwrap().is_empty());
}

#[test]
fn runtime_cost_calculator_precedence_free_cache_tiers_and_unpriced() {
    use std::collections::BTreeMap;

    use agent_core::{CostCalculator, ProtocolKind, TokenUsage};

    use super::cost_support::RuntimeCostCalculator;
    use crate::model_catalog::{calculate_step_cost_micro_usd, embedded_catalog};
    use crate::model_overrides::{FlatModelPricingConfig, ModelOverrideConfig};

    let (catalog_model, catalog_spec) = embedded_catalog()
        .catalog()
        .presets
        .get("anthropic")
        .expect("anthropic 目录存在")
        .iter()
        .find(|(_, spec)| spec.pricing.is_some())
        .expect("anthropic 目录至少含 1 个带定价模型");
    let catalog_pricing = catalog_spec.pricing.as_ref().unwrap();

    let mut overrides = BTreeMap::new();
    overrides.insert(
        "custom-alias".to_owned(),
        ModelOverrideConfig {
            display_name: None,
            context_window: None,
            max_output_tokens: None,
            pricing: Some(FlatModelPricingConfig {
                input_per_million: 10.0,
                output_per_million: 20.0,
                cache_read_per_million: Some(1.0),
                cache_write_per_million: Some(5.0),
            }),
        },
    );
    overrides.insert(
        "eff-only".to_owned(),
        ModelOverrideConfig {
            display_name: None,
            context_window: None,
            max_output_tokens: None,
            pricing: Some(FlatModelPricingConfig {
                input_per_million: 2.0,
                output_per_million: 4.0,
                cache_read_per_million: None,
                cache_write_per_million: None,
            }),
        },
    );
    overrides.insert(
        "free-tier-model".to_owned(),
        ModelOverrideConfig {
            display_name: None,
            context_window: None,
            max_output_tokens: None,
            pricing: Some(FlatModelPricingConfig {
                input_per_million: 0.0,
                output_per_million: 0.0,
                cache_read_per_million: None,
                cache_write_per_million: None,
            }),
        },
    );
    overrides.insert(
        catalog_model.clone(),
        ModelOverrideConfig {
            display_name: Some("只覆写窗口".into()),
            context_window: Some(128_000),
            max_output_tokens: None,
            pricing: None,
        },
    );

    let calc = RuntimeCostCalculator::new(
        ProviderPresetIdDto::Anthropic,
        ProtocolKind::AnthropicMessages,
        overrides,
    );

    // 1. L1 request_model 覆写（custom-alias）即使上游返回目录中存在的真实模型，仍优先取 L1 定价；
    //    且 input_tokens 已含 cache_read + cache_creation：
    //    uncached = 1000 - 400 - 100 = 500; cost = 500*10 + 400*1 + 100*5 + 50*20 = 6900
    let usage_with_cache = TokenUsage {
        input_tokens: 1_000,
        output_tokens: 50,
        cache_read_tokens: Some(400),
        cache_creation_tokens: Some(100),
        reasoning_tokens: Some(10),
        total_tokens: Some(1_050),
    };
    assert_eq!(
        calc.calculate_cost_micro_usd("custom-alias", Some(catalog_model), &usage_with_cache),
        Some(6_900)
    );

    // 2. effective_model 自身有 L1 定价时优先于 request_model L1/目录（如 before_model/上游路由到 eff-only）
    assert_eq!(
        calc.calculate_cost_micro_usd(
            "custom-alias",
            Some("eff-only"),
            &TokenUsage {
                input_tokens: 100,
                output_tokens: 50,
                ..TokenUsage::default()
            }
        ),
        Some(400)
    );

    // 3. 免费 $0 模型返回 Some(0)，严格区分于未知模型的 None
    assert_eq!(
        calc.calculate_cost_micro_usd("free-tier-model", None, &usage_with_cache),
        Some(0)
    );
    assert_eq!(
        calc.calculate_cost_micro_usd("unknown-no-catalog-model", Some("  "), &usage_with_cache),
        None
    );

    // 4. 仅覆写 context_window 的 L1（pricing=None）继续沿用目录 L2/L3 单价，并与 calculate_step_cost_micro_usd 精确一致
    let expected_catalog = calculate_step_cost_micro_usd(catalog_pricing, &usage_with_cache);
    assert!(expected_catalog.is_some());
    assert_eq!(
        calc.calculate_cost_micro_usd(catalog_model, Some(catalog_model), &usage_with_cache),
        expected_catalog
    );

    // 5. 纯目录回退（无 L1 定价覆写）：
    // (a) request_model 命中目录且 effective_model 为未入目录内部部署名时，回退 request_model 目录单价
    // (b) request_model 为未配置覆写的新别名且 effective_model 命中目录时，命中 effective_model 目录单价
    let calc_no_override = RuntimeCostCalculator::new(
        ProviderPresetIdDto::Anthropic,
        ProtocolKind::AnthropicMessages,
        BTreeMap::new(),
    );
    assert_eq!(
        calc_no_override.calculate_cost_micro_usd(
            catalog_model,
            Some("internal-deploy-unknown"),
            &usage_with_cache,
        ),
        expected_catalog
    );
    assert_eq!(
        calc_no_override.calculate_cost_micro_usd(
            "unconfigured-alias",
            Some(catalog_model),
            &usage_with_cache,
        ),
        expected_catalog
    );
}

#[test]
fn session_projection_compaction_only_cost_summary_and_unpriced_compactions() {
    use agent_core::{CompactionDetails, CompactionRecord, CompactionTriggerKind, TokenUsage};

    use crate::dto::SessionCostSummaryDto;
    use crate::session_projection::project_session_detail_with_context;

    let session = SessionRecord {
        id: "s-cmp-proj".into(),
        title: "仅压缩计费投影".into(),
        model: Some("claude-sonnet-4-5".into()),
        workspace_root: None,
        created_at_ms: 1_000,
        updated_at_ms: 2_000,
    };
    let mk_cmp = |id: &str, cost: Option<u64>, with_usage: bool| CompactionRecord {
        id: id.into(),
        session_id: "s-cmp-proj".into(),
        anchor_turn_seq: 0,
        source_max_seq: 1,
        first_kept_seq: 2,
        summary_text: "摘要".into(),
        details: CompactionDetails {
            trigger_kind: CompactionTriggerKind::Manual,
            model: Some("claude-sonnet-4-5".into()),
            tokens_before: 10_000,
            tokens_after: 2_000,
            usage: with_usage.then_some(TokenUsage {
                input_tokens: 100,
                output_tokens: 20,
                ..TokenUsage::default()
            }),
            cost_micro_usd: cost,
            read_files: Vec::new(),
            modified_files: Vec::new(),
            focus_prompt: None,
        },
        created_at_ms: 1_500,
    };

    // 1. 无步骤，仅 1 条压缩带收费（550）：必须输出 costSummary（pricedSteps=0, pricedCompactions=1）与 session.costMicroUsd
    let detail_paid = project_session_detail_with_context(
        session.clone(),
        &[],
        &[],
        &[],
        std::slice::from_ref(&mk_cmp("c-paid", Some(550), true)),
        None,
        false,
    );
    assert_eq!(detail_paid.session.cost_micro_usd, Some(550));
    assert_eq!(
        detail_paid.cost_summary,
        Some(SessionCostSummaryDto {
            total_micro_usd: 550,
            priced_steps: 0,
            unpriced_steps: 0,
            priced_compactions: 1,
            unpriced_compactions: 0,
        })
    );

    // 2. 仅 1 条 $0 免费压缩：保留 Some(0)，不退化为 None
    let detail_free = project_session_detail_with_context(
        session.clone(),
        &[],
        &[],
        &[],
        std::slice::from_ref(&mk_cmp("c-free", Some(0), true)),
        None,
        false,
    );
    assert_eq!(detail_free.session.cost_micro_usd, Some(0));
    assert_eq!(
        detail_free.cost_summary,
        Some(SessionCostSummaryDto {
            total_micro_usd: 0,
            priced_steps: 0,
            unpriced_steps: 0,
            priced_compactions: 1,
            unpriced_compactions: 0,
        })
    );

    // 3. 混合已定价压缩 + usage=Some 无费用压缩（计入 unpriced_compactions） + usage=None 非模型压缩（不计入）
    let detail_mixed = project_session_detail_with_context(
        session.clone(),
        &[],
        &[],
        &[],
        &[
            mk_cmp("c-paid", Some(550), true),
            mk_cmp("c-unpriced-model", None, true),
            mk_cmp("c-non-model", None, false),
        ],
        None,
        false,
    );
    assert_eq!(detail_mixed.session.cost_micro_usd, Some(550));
    assert_eq!(
        detail_mixed.cost_summary,
        Some(SessionCostSummaryDto {
            total_micro_usd: 550,
            priced_steps: 0,
            unpriced_steps: 0,
            priced_compactions: 1,
            unpriced_compactions: 1,
        })
    );

    // 4. 全未定价压缩（即使含 usage=Some）无任何已定价记录时，仍返回 None
    let detail_unpriced_only = project_session_detail_with_context(
        session,
        &[],
        &[],
        &[],
        std::slice::from_ref(&mk_cmp("c-only-unpriced", None, true)),
        None,
        false,
    );
    assert_eq!(detail_unpriced_only.session.cost_micro_usd, None);
    assert_eq!(detail_unpriced_only.cost_summary, None);
}

#[tokio::test]
async fn in_memory_storage_cost_queries_distinguish_none_zero_and_rewind_parity() {
    use agent_core::{
        CompactionDetails, CompactionRecord, CompactionTriggerKind, StopReason, TokenUsage,
        TraceStepStatus,
    };

    use crate::InMemoryStorage;

    let storage = InMemoryStorage::new();
    let create = |id: &str| SessionRecord {
        id: id.into(),
        title: id.into(),
        model: None,
        workspace_root: None,
        created_at_ms: 100,
        updated_at_ms: 100,
    };
    storage.create_session(create("s-none")).await.unwrap();
    storage.create_session(create("s-zero")).await.unwrap();
    storage.create_session(create("s-sum")).await.unwrap();

    let mk_trace = |sid: &str, id: &str, turn_seq: u64, cost: Option<u64>, ts: i64| TraceEntry {
        id: id.into(),
        session_id: sid.into(),
        run_id: format!("run-{turn_seq}"),
        turn_seq,
        step_index: 0,
        status: TraceStepStatus::Completed,
        error: None,
        model: Some("m".into()),
        duration_ms: 10,
        first_token_ms: None,
        model_duration_ms: None,
        stop_reason: Some(StopReason::EndTurn),
        usage: TokenUsage::default(),
        tool_calls: Vec::new(),
        context_through_seq: None,
        context_hard_truncated: false,
        context_compaction_id: None,
        cost_micro_usd: cost,
        created_at_ms: ts,
    };
    storage
        .append_traces("s-none", &[mk_trace("s-none", "t-none", 0, None, 200)])
        .await
        .unwrap();
    storage
        .append_traces("s-zero", &[mk_trace("s-zero", "t-zero", 0, Some(0), 200)])
        .await
        .unwrap();
    storage
        .append_traces(
            "s-sum",
            &[
                mk_trace("s-sum", "t-1", 0, Some(1_200), 200),
                mk_trace("s-sum", "t-2", 2, Some(800), 300),
            ],
        )
        .await
        .unwrap();
    storage
        .append_compaction(&CompactionRecord {
            id: "c-sum".into(),
            session_id: "s-sum".into(),
            anchor_turn_seq: 1,
            source_max_seq: 1,
            first_kept_seq: 2,
            summary_text: "ok".into(),
            details: CompactionDetails {
                trigger_kind: CompactionTriggerKind::Auto,
                model: Some("m".into()),
                tokens_before: 1000,
                tokens_after: 100,
                usage: None,
                cost_micro_usd: Some(500),
                read_files: Vec::new(),
                modified_files: Vec::new(),
                focus_prompt: None,
            },
            created_at_ms: 250,
        })
        .await
        .unwrap();

    assert_eq!(
        storage.load_session_cost_micro_usd("s-none").await.unwrap(),
        None
    );
    assert_eq!(
        storage.load_session_cost_micro_usd("s-zero").await.unwrap(),
        Some(0)
    );
    assert_eq!(
        storage.load_session_cost_micro_usd("s-sum").await.unwrap(),
        Some(2_500)
    );

    let all = storage.load_all_session_costs_micro_usd().await.unwrap();
    assert!(!all.contains_key("s-none"));
    assert_eq!(all.get("s-zero"), Some(&0));
    assert_eq!(all.get("s-sum"), Some(&2_500));

    // rewind 截断 turn_seq >= 1 后仅保留 t-1 (1200)
    storage.rewind_session_to("s-sum", 2, 1).await.unwrap();
    assert_eq!(
        storage.load_session_cost_micro_usd("s-sum").await.unwrap(),
        Some(1_200)
    );
    // rewind 截断 turn_seq >= 0 后无任何计费记录，退回 None
    storage.rewind_session_to("s-sum", 0, 0).await.unwrap();
    assert_eq!(
        storage.load_session_cost_micro_usd("s-sum").await.unwrap(),
        None
    );
}
