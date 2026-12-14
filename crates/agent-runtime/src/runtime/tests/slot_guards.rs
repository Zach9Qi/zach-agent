#![cfg(test)]
//! `SlotAcquireGuard`、`RewindSlotGuard` 与 `CompactSlotGuard` 槽位互斥、RAII 回收与 ABA 防护测试。

use std::sync::{Arc, Mutex, Weak};

use agent_core::{
    BoxFuture, CoreError, SecretString, SessionRecord, Storage, StoredMessage, TraceEntry,
};

use crate::dto::{
    CustomConnectionDto, IpcErrorCode, ProtocolKindDto, ProviderPresetIdDto,
    SaveProviderProfileInput, SendMessageInput,
};

use super::super::ChatRuntime;
use super::{MapCredentials, TempTestDir, build_test_runtime, collect_channel};

enum CreateSessionHook {
    FailStorage,
    BlockUntilDropped(Arc<tokio::sync::Notify>),
}

struct InterceptCreateStorage {
    runs: Arc<super::super::RunRegistry>,
    observed_lock: Arc<Mutex<Option<Weak<tokio::sync::Mutex<()>>>>>,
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

    fn update_session_approval_mode<'a>(
        &'a self,
        _session_id: &'a str,
        _mode: agent_core::ApprovalMode,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(async { Ok(None) })
    }

    fn update_session_preset<'a>(
        &'a self,
        _session_id: &'a str,
        _preset_id: Option<&'a str>,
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

impl super::super::RunRegistry {
    fn running_approval_slot_any(&self, session_id: &str) -> Option<Weak<tokio::sync::Mutex<()>>> {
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
                    approval_mode: None,
                    ..Default::default()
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
                    approval_mode: None,
                    ..Default::default()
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

#[test]
fn rewind_slot_guard_enforces_mutual_exclusion_and_reclaims_on_drop() {
    let registry = super::super::RunRegistry::new();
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
    let registry = super::super::RunRegistry::new();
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
    let registry = Arc::new(super::super::RunRegistry::new());
    let sid = "s-compact-raii";

    // 1. 异步任务错误返回时自动释放槽位。
    async fn fail_while_compacting(
        reg: &super::super::RunRegistry,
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
