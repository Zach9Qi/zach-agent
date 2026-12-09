//! 会话独占槽位登记表 `RunRegistry`、RAII 守卫、事件流信封发送器与槽位托管审批锁。

use std::collections::HashMap;
#[cfg(test)]
use std::sync::Weak;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use agent_core::{ApprovalBroker, CancelSource};
use approval_policy::ApprovalPolicyEngine;
use tauri::ipc::Channel;
use tool_terminal::ShellKind;

use crate::dto::{
    ChatStreamEnvelope, ChatStreamEvent, IpcError, IpcErrorCode, RunFinishedOutcomeDto,
    TokenUsageDto,
};

#[derive(Debug, Clone)]
pub(super) struct RunApprovalContext {
    pub(super) canonical_workspace_root: String,
    pub(super) base_engine: Arc<ApprovalPolicyEngine>,
    /// 本轮 shell 快照的种类（ADR-0022 第 5 节），“始终允许”升级时写入命令规则键。
    pub(super) shell_kind: Option<ShellKind>,
}

/// 活跃 `Running` 槽位暴露给审批解析流的只读句柄快照。
pub(super) struct RunningApprovalSlot {
    pub(super) resolve_lock: Arc<Mutex<()>>,
    pub(super) broker: Arc<ApprovalBroker>,
    pub(super) approval_context: Option<RunApprovalContext>,
}

#[derive(Debug)]
enum SessionSlot {
    Running {
        run_id: String,
        cancel: CancelSource,
        approval_broker: Arc<ApprovalBroker>,
        approval_context: Option<RunApprovalContext>,
        /// 单次运行专属的审批裁决串行锁：随 `Running` 槽位创建与释放，杜绝全局锁表泄漏与 ABA 双锁竞态。
        /// 锁顺序严格单向：`resolve_lock -> RunRegistry::active`（持有 `active` 期间绝不锁 `resolve_lock`）。
        resolve_lock: Arc<Mutex<()>>,
    },
    Deleting,
    UpdatingWorkspace,
    Rewinding,
}

/// 删除会话独占槽位的 RAII 守卫：在 `storage.delete_session.await` 期间阻断并发运行与重复删除，
/// 无论正常返回、错误退出还是取消/panic 均自动释放槽位。
#[derive(Debug)]
pub struct DeleteSlotGuard<'a> {
    runs: &'a RunRegistry,
    session_id: String,
}

impl Drop for DeleteSlotGuard<'_> {
    fn drop(&mut self) {
        self.runs.release_delete(&self.session_id);
    }
}

/// 更新会话工作区独占槽位的 RAII 守卫：在校验与写库期间阻断并发运行、删除与重复切换，
/// 消除工作区绑定与 `send_message` 之间的 TOCTOU 竞态。
#[derive(Debug)]
pub struct WorkspaceSlotGuard<'a> {
    runs: &'a RunRegistry,
    session_id: String,
}

impl Drop for WorkspaceSlotGuard<'_> {
    fn drop(&mut self) {
        self.runs.release_workspace_update(&self.session_id);
    }
}

/// 会话回退独占槽位的 RAII 守卫：在预检、还原磁盘与截断存储期间阻断并发发消息、删除、切换工作区与重入回退，
/// 无论正常返回、错误退出还是取消/panic 均自动释放槽位。
#[derive(Debug)]
pub struct RewindSlotGuard<'a> {
    runs: &'a RunRegistry,
    session_id: String,
}

impl Drop for RewindSlotGuard<'_> {
    fn drop(&mut self) {
        self.runs.release_rewind(&self.session_id);
    }
}

/// `spawn_message_run` 在移交 `RunTerminalGuard` 前保护已抢占 `Running` 槽位的 RAII 守卫，
/// 避免 `get_session` 二次查库、`create_session` 失败或 Future 取消时遗留僵尸槽位与审批锁。
pub(super) struct SlotAcquireGuard<'a> {
    runs: &'a RunRegistry,
    session_id: String,
    run_id: String,
    armed: bool,
}

impl<'a> SlotAcquireGuard<'a> {
    pub(super) fn new(runs: &'a RunRegistry, session_id: &str, run_id: &str) -> Self {
        Self {
            runs,
            session_id: session_id.to_owned(),
            run_id: run_id.to_owned(),
            armed: true,
        }
    }

    pub(super) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for SlotAcquireGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.runs.release(&self.session_id, &self.run_id);
        }
    }
}

/// 按 `session_id` 互斥的会话槽位登记表（同步锁确保可在 `Drop` 中无阻塞释放）。
///
/// 同一会话同时只能处于 `Running`、`Deleting`、`UpdatingWorkspace` 或 `Rewinding` 之一，
/// 消除删除、切换工作区、回退与发消息之间的 TOCTOU 竞态，并为每次运行绑定独立 `Arc<ApprovalBroker>` 与审批串行锁。
#[derive(Debug, Default)]
pub struct RunRegistry {
    active: Mutex<HashMap<String, SessionSlot>>,
}

impl RunRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 抢占指定会话的运行槽位并绑定本次运行专属 `Arc<ApprovalBroker>` 与 `resolve_lock`；
    /// 若该会话正在运行、正在删除或正在更新工作区，立即返回 `RUN_ALREADY_ACTIVE`。
    pub fn try_acquire(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Result<(CancelSource, Arc<ApprovalBroker>), IpcError> {
        let mut guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(slot) = guard.get(session_id) {
            let reason = match slot {
                SessionSlot::Running { .. } => {
                    format!("会话 `{session_id}` 已有正在进行的运行")
                }
                SessionSlot::Deleting => format!("会话 `{session_id}` 正在删除中"),
                SessionSlot::UpdatingWorkspace => {
                    format!("会话 `{session_id}` 正在更新工作区中")
                }
                SessionSlot::Rewinding => format!("会话 `{session_id}` 正在执行回退中"),
            };
            return Err(IpcError::run_already_active(reason));
        }
        let cancel = CancelSource::new();
        let approval_broker = Arc::new(ApprovalBroker::new());
        guard.insert(
            session_id.to_owned(),
            SessionSlot::Running {
                run_id: run_id.to_owned(),
                cancel: cancel.clone(),
                approval_broker: Arc::clone(&approval_broker),
                approval_context: None,
                resolve_lock: Arc::new(Mutex::new(())),
            },
        );
        Ok((cancel, approval_broker))
    }

    /// 抢占指定会话的删除独占槽位；若该会话正在运行、正在删除或正在更新工作区，立即返回 `RUN_ALREADY_ACTIVE`。
    pub fn try_acquire_delete(&self, session_id: &str) -> Result<DeleteSlotGuard<'_>, IpcError> {
        let mut guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(slot) = guard.get(session_id) {
            let reason = match slot {
                SessionSlot::Running { .. } => {
                    format!("会话 `{session_id}` 正在生成中，无法删除")
                }
                SessionSlot::Deleting => format!("会话 `{session_id}` 正在删除中"),
                SessionSlot::UpdatingWorkspace => {
                    format!("会话 `{session_id}` 正在更新工作区中，无法删除")
                }
                SessionSlot::Rewinding => format!("会话 `{session_id}` 正在回退中，无法删除"),
            };
            return Err(IpcError::run_already_active(reason));
        }
        guard.insert(session_id.to_owned(), SessionSlot::Deleting);
        Ok(DeleteSlotGuard {
            runs: self,
            session_id: session_id.to_owned(),
        })
    }

    /// 抢占指定会话的工作区更新独占槽位；若该会话处于运行、删除或更新中，立即返回 `RUN_ALREADY_ACTIVE`。
    pub fn try_acquire_workspace_update(
        &self,
        session_id: &str,
    ) -> Result<WorkspaceSlotGuard<'_>, IpcError> {
        let mut guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(slot) = guard.get(session_id) {
            let reason = match slot {
                SessionSlot::Running { .. } => {
                    format!("会话 `{session_id}` 正在生成中，无法切换工作区")
                }
                SessionSlot::Deleting => format!("会话 `{session_id}` 正在删除中"),
                SessionSlot::UpdatingWorkspace => {
                    format!("会话 `{session_id}` 正在更新工作区中")
                }
                SessionSlot::Rewinding => format!("会话 `{session_id}` 正在回退中，无法切换工作区"),
            };
            return Err(IpcError::run_already_active(reason));
        }
        guard.insert(session_id.to_owned(), SessionSlot::UpdatingWorkspace);
        Ok(WorkspaceSlotGuard {
            runs: self,
            session_id: session_id.to_owned(),
        })
    }

    /// 校验指定会话当前未占用任何活跃槽位（`Running` / `Deleting` / `UpdatingWorkspace` / `Rewinding`）；
    /// 若存在活跃槽位，立即返回 `RUN_ALREADY_ACTIVE`（供 `preview_rewind` 只读前置检查使用）。
    pub fn ensure_idle(&self, session_id: &str) -> Result<(), IpcError> {
        let guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(slot) = guard.get(session_id) {
            let reason = match slot {
                SessionSlot::Running { .. } => {
                    format!("会话 `{session_id}` 正在生成中，无法预览回退")
                }
                SessionSlot::Deleting => format!("会话 `{session_id}` 正在删除中，无法预览回退"),
                SessionSlot::UpdatingWorkspace => {
                    format!("会话 `{session_id}` 正在更新工作区中，无法预览回退")
                }
                SessionSlot::Rewinding => format!("会话 `{session_id}` 正在执行回退中"),
            };
            return Err(IpcError::run_already_active(reason));
        }
        Ok(())
    }

    /// 抢占指定会话的回退独占槽位；若该会话处于任意活跃态，立即返回 `RUN_ALREADY_ACTIVE`。
    pub fn try_acquire_rewind(&self, session_id: &str) -> Result<RewindSlotGuard<'_>, IpcError> {
        let mut guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(slot) = guard.get(session_id) {
            let reason = match slot {
                SessionSlot::Running { .. } => {
                    format!("会话 `{session_id}` 正在生成中，无法执行回退")
                }
                SessionSlot::Deleting => format!("会话 `{session_id}` 正在删除中，无法执行回退"),
                SessionSlot::UpdatingWorkspace => {
                    format!("会话 `{session_id}` 正在更新工作区中，无法执行回退")
                }
                SessionSlot::Rewinding => format!("会话 `{session_id}` 正在执行回退中"),
            };
            return Err(IpcError::run_already_active(reason));
        }
        guard.insert(session_id.to_owned(), SessionSlot::Rewinding);
        Ok(RewindSlotGuard {
            runs: self,
            session_id: session_id.to_owned(),
        })
    }

    /// 为指定 `Running` 槽位挂载本次运行的工作区审批上下文（仅 `run_id` 匹配时写入）。
    pub(super) fn set_running_approval_context(
        &self,
        session_id: &str,
        run_id: &str,
        context: RunApprovalContext,
    ) {
        let mut guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(SessionSlot::Running {
            run_id: current,
            approval_context,
            ..
        }) = guard.get_mut(session_id)
            && current == run_id
        {
            *approval_context = Some(context);
        }
    }

    /// 仅当目标会话处于 `Running` 且 `run_id` 精确匹配时，返回本次运行专属审批串行锁、`ApprovalBroker` 与审批上下文。
    pub(super) fn running_approval_slot(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Option<RunningApprovalSlot> {
        let guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match guard.get(session_id) {
            Some(SessionSlot::Running {
                run_id: current,
                approval_broker,
                approval_context,
                resolve_lock,
                ..
            }) if current == run_id => Some(RunningApprovalSlot {
                resolve_lock: Arc::clone(resolve_lock),
                broker: Arc::clone(approval_broker),
                approval_context: approval_context.clone(),
            }),
            _ => None,
        }
    }

    /// 仅当登记的 `Running` 槽位 `run_id` 匹配时释放会话槽位（并随槽位回收审批串行锁）。
    pub fn release(&self, session_id: &str, run_id: &str) {
        let mut guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if matches!(
            guard.get(session_id),
            Some(SessionSlot::Running { run_id: current, .. }) if current == run_id
        ) {
            guard.remove(session_id);
        }
    }

    fn release_delete(&self, session_id: &str) {
        let mut guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if matches!(guard.get(session_id), Some(SessionSlot::Deleting)) {
            guard.remove(session_id);
        }
    }

    fn release_workspace_update(&self, session_id: &str) {
        let mut guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if matches!(guard.get(session_id), Some(SessionSlot::UpdatingWorkspace)) {
            guard.remove(session_id);
        }
    }

    fn release_rewind(&self, session_id: &str) {
        let mut guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if matches!(guard.get(session_id), Some(SessionSlot::Rewinding)) {
            guard.remove(session_id);
        }
    }

    /// 触发目标活跃运行的取消信号（幂等）；未找到、处于删除/更新态或 `run_id` 不匹配时返回 `false`。
    #[must_use]
    pub fn cancel(&self, session_id: &str, run_id: Option<&str>) -> bool {
        let target = {
            let guard = self
                .active
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.get(session_id).and_then(|slot| match slot {
                SessionSlot::Running {
                    run_id: current,
                    cancel,
                    ..
                } => {
                    let id_matches = run_id.is_none_or(|expected| current == expected);
                    id_matches.then(|| cancel.clone())
                }
                SessionSlot::Deleting | SessionSlot::UpdatingWorkspace | SessionSlot::Rewinding => {
                    None
                }
            })
        };
        if let Some(cancel) = target {
            cancel.cancel();
            true
        } else {
            false
        }
    }

    /// 查询指定会话当前是否被活跃运行（`Running`）占用。
    #[must_use]
    pub fn is_active(&self, session_id: &str) -> bool {
        let guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        matches!(guard.get(session_id), Some(SessionSlot::Running { .. }))
    }

    /// 查询指定会话当前是否被删除独占槽位（`Deleting`）占用。
    #[must_use]
    pub fn is_deleting(&self, session_id: &str) -> bool {
        let guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        matches!(guard.get(session_id), Some(SessionSlot::Deleting))
    }

    /// 查询指定会话当前是否被工作区更新独占槽位（`UpdatingWorkspace`）占用。
    #[must_use]
    pub fn is_updating_workspace(&self, session_id: &str) -> bool {
        let guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        matches!(guard.get(session_id), Some(SessionSlot::UpdatingWorkspace))
    }

    /// 查询指定会话当前是否被回退独占槽位（`Rewinding`）占用。
    #[must_use]
    pub fn is_rewinding(&self, session_id: &str) -> bool {
        let guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        matches!(guard.get(session_id), Some(SessionSlot::Rewinding))
    }

    #[cfg(test)]
    pub(super) fn active_slot_count(&self) -> usize {
        self.active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    #[cfg(test)]
    pub(super) fn running_resolve_lock_weak(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Option<Weak<Mutex<()>>> {
        let guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match guard.get(session_id) {
            Some(SessionSlot::Running {
                run_id: current,
                resolve_lock,
                ..
            }) if current == run_id => Some(Arc::downgrade(resolve_lock)),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(super) fn active_run_id_for_test(&self, session_id: &str) -> Option<String> {
        let guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match guard.get(session_id) {
            Some(SessionSlot::Running { run_id, .. }) => Some(run_id.clone()),
            _ => None,
        }
    }
}

pub(super) struct StreamEmitter {
    session_id: String,
    run_id: String,
    seq: AtomicU64,
    on_event: Channel<ChatStreamEnvelope>,
}

impl StreamEmitter {
    pub(super) fn new(
        session_id: String,
        run_id: String,
        on_event: Channel<ChatStreamEnvelope>,
    ) -> Self {
        Self {
            session_id,
            run_id,
            seq: AtomicU64::new(0),
            on_event,
        }
    }

    pub(super) fn emit(&self, event: ChatStreamEvent) {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst);
        let envelope = ChatStreamEnvelope {
            session_id: self.session_id.clone(),
            run_id: self.run_id.clone(),
            seq,
            event,
        };
        // 调用方 Webview 关闭时 Channel::send 返回错误，静默忽略以免后台任务 panic。
        let _ = self.on_event.send(envelope);
    }
}

/// 后台运行终态 RAII 守卫。
///
/// 不变量：
/// 1. 无论正常完成、取消、`MaxStepsExceeded`、受控失败，还是 panic / abort 意外退出，
///    必然先调用 `RunRegistry::release` 释放会话槽位（连同审批串行锁），再向 `Channel` 发送唯一 1 次 `run_finished`。
/// 2. 一旦正常调用 `finish`，`Drop` 不会重复释放或重复发送终态。
pub(super) struct RunTerminalGuard {
    runs: Arc<RunRegistry>,
    session_id: String,
    run_id: String,
    emitter: Arc<StreamEmitter>,
    finished: bool,
}

impl RunTerminalGuard {
    pub(super) fn new(
        runs: Arc<RunRegistry>,
        session_id: String,
        run_id: String,
        emitter: Arc<StreamEmitter>,
    ) -> Self {
        Self {
            runs,
            session_id,
            run_id,
            emitter,
            finished: false,
        }
    }

    pub(super) fn finish(
        mut self,
        outcome: RunFinishedOutcomeDto,
        usage: TokenUsageDto,
        finished_at_ms: i64,
        error: Option<IpcError>,
    ) {
        self.finished = true;
        self.runs.release(&self.session_id, &self.run_id);
        self.emitter.emit(ChatStreamEvent::RunFinished {
            outcome,
            usage,
            finished_at_ms,
            error,
        });
    }
}

impl Drop for RunTerminalGuard {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        self.finished = true;
        self.runs.release(&self.session_id, &self.run_id);
        self.emitter.emit(ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Failed,
            usage: TokenUsageDto::default(),
            finished_at_ms: super::now_unix_ms(),
            error: Some(IpcError {
                code: IpcErrorCode::InternalError,
                message: "后台对话任务异常中止".to_owned(),
                retryable: false,
            }),
        });
    }
}
