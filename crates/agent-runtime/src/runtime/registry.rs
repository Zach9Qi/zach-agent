//! 会话独占槽位登记表 `RunRegistry`、RAII 守卫、事件流信封发送器与槽位托管审批锁。

mod emitter;

use std::collections::HashMap;
#[cfg(test)]
use std::sync::Weak;
use std::sync::{Arc, Mutex};

use agent_core::{
    ApprovalBroker, CancelSource, CancelToken, RunControl, ShellKind, lock_unpoisoned,
};

use crate::dto::IpcError;

pub(super) use emitter::{RunTerminalGuard, StreamEmitter};

#[derive(Debug, Clone)]
pub(super) struct RunApprovalContext {
    pub(super) canonical_workspace_root: Option<String>,
    /// 本轮 shell 快照的种类（ADR-0022 第 5 节 / ADR-0028 第 4 节）。
    pub(super) shell_kind: Option<ShellKind>,
    pub(super) protected_paths: Vec<String>,
}

/// 活跃 `Running` 槽位暴露给审批解析流的只读句柄快照。
pub(super) struct RunningApprovalSlot {
    pub(super) resolve_lock: Arc<tokio::sync::Mutex<()>>,
    pub(super) broker: Arc<ApprovalBroker>,
    pub(super) approval_context: Option<RunApprovalContext>,
}

#[derive(Debug)]
enum SessionSlot {
    Running {
        run_id: String,
        control: Arc<RunControl>,
        approval_broker: Arc<ApprovalBroker>,
        approval_context: Option<RunApprovalContext>,
        /// 单次运行专属的异步审批裁决串行锁：随 `Running` 槽位创建与释放，兼容 `policy_write_lock` await。
        resolve_lock: Arc<tokio::sync::Mutex<()>>,
    },
    Compacting {
        cancel: CancelSource,
        compaction_id: String,
    },
    Deleting,
    UpdatingWorkspace,
    Rewinding,
}

/// 会话压缩独占槽位的 RAII 守卫：在预检、摘要调用与落库期间阻断并发运行、删除、切换工作区、
/// 回退与重入压缩，无论正常返回、错误退出还是取消/panic/Future drop 均自动释放槽位。
#[derive(Debug)]
pub struct CompactSlotGuard<'a> {
    runs: &'a RunRegistry,
    session_id: String,
    compaction_id: String,
    cancel: CancelSource,
}

impl CompactSlotGuard<'_> {
    /// 返回与本次压缩槽位绑定的取消观察端。
    #[must_use]
    pub fn cancel_token(&self) -> CancelToken {
        self.cancel.token()
    }

    /// 返回本次压缩槽位的唯一标识。
    #[must_use]
    pub fn compaction_id(&self) -> &str {
        &self.compaction_id
    }
}

impl Drop for CompactSlotGuard<'_> {
    fn drop(&mut self) {
        self.runs
            .release_compacting(&self.session_id, &self.compaction_id);
    }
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

fn reject_if_busy(
    active: &HashMap<String, SessionSlot>,
    session_id: &str,
    action: &str,
) -> Result<(), IpcError> {
    let Some(slot) = active.get(session_id) else {
        return Ok(());
    };
    let status = match slot {
        SessionSlot::Running { .. } => "正在生成中",
        SessionSlot::Compacting { .. } => "正在压缩上下文中",
        SessionSlot::Deleting => "正在删除中",
        SessionSlot::UpdatingWorkspace => "正在更新工作区中",
        SessionSlot::Rewinding => "正在执行回退中",
    };
    Err(IpcError::run_already_active(format!(
        "会话 `{session_id}` {status}，无法{action}"
    )))
}

/// 按 `session_id` 互斥的会话槽位登记表（同步锁确保可在 `Drop` 中无阻塞释放）。
///
/// 同一会话同时只能处于 `Running`、`Compacting`、`Deleting`、`UpdatingWorkspace` 或 `Rewinding` 之一，
/// 消除压缩、删除、切换工作区、回退与发消息之间的 TOCTOU 竞态，并为每次运行绑定独立 `Arc<ApprovalBroker>` 与审批串行锁。
#[derive(Debug, Default)]
pub struct RunRegistry {
    active: Mutex<HashMap<String, SessionSlot>>,
}

impl RunRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 抢占指定会话的运行槽位并绑定本次运行专属 `Arc<RunControl>`、`Arc<ApprovalBroker>` 与 `resolve_lock`；
    /// 若该会话处于任意活跃态，立即返回 `RUN_ALREADY_ACTIVE`。
    pub fn try_acquire(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Result<(Arc<RunControl>, Arc<ApprovalBroker>), IpcError> {
        let mut guard = lock_unpoisoned(&self.active);
        reject_if_busy(&guard, session_id, "发起新运行")?;
        let control = Arc::new(RunControl::new());
        let approval_broker = Arc::new(ApprovalBroker::new());
        guard.insert(
            session_id.to_owned(),
            SessionSlot::Running {
                run_id: run_id.to_owned(),
                control: Arc::clone(&control),
                approval_broker: Arc::clone(&approval_broker),
                approval_context: None,
                resolve_lock: Arc::new(tokio::sync::Mutex::new(())),
            },
        );
        Ok((control, approval_broker))
    }

    /// 抢占指定会话的压缩独占槽位；若该会话处于任意活跃态，立即返回 `RUN_ALREADY_ACTIVE`。
    pub fn acquire_compacting(
        &self,
        session_id: &str,
        compaction_id: &str,
    ) -> Result<CompactSlotGuard<'_>, IpcError> {
        let mut guard = lock_unpoisoned(&self.active);
        reject_if_busy(&guard, session_id, "压缩上下文")?;
        let cancel = CancelSource::new();
        guard.insert(
            session_id.to_owned(),
            SessionSlot::Compacting {
                cancel: cancel.clone(),
                compaction_id: compaction_id.to_owned(),
            },
        );
        Ok(CompactSlotGuard {
            runs: self,
            session_id: session_id.to_owned(),
            compaction_id: compaction_id.to_owned(),
            cancel,
        })
    }

    /// 抢占指定会话的删除独占槽位；若该会话处于任意活跃态，立即返回 `RUN_ALREADY_ACTIVE`。
    pub fn try_acquire_delete(&self, session_id: &str) -> Result<DeleteSlotGuard<'_>, IpcError> {
        let mut guard = lock_unpoisoned(&self.active);
        reject_if_busy(&guard, session_id, "删除会话")?;
        guard.insert(session_id.to_owned(), SessionSlot::Deleting);
        Ok(DeleteSlotGuard {
            runs: self,
            session_id: session_id.to_owned(),
        })
    }

    /// 抢占指定会话的工作区更新独占槽位；若该会话处于任意活跃态，立即返回 `RUN_ALREADY_ACTIVE`。
    pub fn try_acquire_workspace_update(
        &self,
        session_id: &str,
    ) -> Result<WorkspaceSlotGuard<'_>, IpcError> {
        let mut guard = lock_unpoisoned(&self.active);
        reject_if_busy(&guard, session_id, "切换工作区")?;
        guard.insert(session_id.to_owned(), SessionSlot::UpdatingWorkspace);
        Ok(WorkspaceSlotGuard {
            runs: self,
            session_id: session_id.to_owned(),
        })
    }

    /// 抢占指定会话的审批模式更新独占槽位；若该会话处于任意活跃态，立即返回 `RUN_ALREADY_ACTIVE`。
    pub fn try_acquire_mode_update(
        &self,
        session_id: &str,
    ) -> Result<WorkspaceSlotGuard<'_>, IpcError> {
        let mut guard = lock_unpoisoned(&self.active);
        reject_if_busy(&guard, session_id, "修改审批模式")?;
        guard.insert(session_id.to_owned(), SessionSlot::UpdatingWorkspace);
        Ok(WorkspaceSlotGuard {
            runs: self,
            session_id: session_id.to_owned(),
        })
    }

    /// 抢占指定会话的预设更新独占槽位；若该会话处于任意活跃态，立即返回 `RUN_ALREADY_ACTIVE`。
    pub fn try_acquire_preset_update(
        &self,
        session_id: &str,
    ) -> Result<WorkspaceSlotGuard<'_>, IpcError> {
        let mut guard = lock_unpoisoned(&self.active);
        reject_if_busy(&guard, session_id, "切换角色预设")?;
        guard.insert(session_id.to_owned(), SessionSlot::UpdatingWorkspace);
        Ok(WorkspaceSlotGuard {
            runs: self,
            session_id: session_id.to_owned(),
        })
    }

    /// 校验指定会话当前未占用任何活跃槽位；若存在活跃槽位，立即返回 `RUN_ALREADY_ACTIVE`（供 `preview_rewind` 使用）。
    pub fn ensure_idle(&self, session_id: &str) -> Result<(), IpcError> {
        let guard = lock_unpoisoned(&self.active);
        reject_if_busy(&guard, session_id, "预览回退")
    }

    /// 抢占指定会话的回退独占槽位；若该会话处于任意活跃态，立即返回 `RUN_ALREADY_ACTIVE`。
    pub fn try_acquire_rewind(&self, session_id: &str) -> Result<RewindSlotGuard<'_>, IpcError> {
        let mut guard = lock_unpoisoned(&self.active);
        reject_if_busy(&guard, session_id, "执行回退")?;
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
        let mut guard = lock_unpoisoned(&self.active);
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
        let guard = lock_unpoisoned(&self.active);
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
        let mut guard = lock_unpoisoned(&self.active);
        if matches!(
            guard.get(session_id),
            Some(SessionSlot::Running { run_id: current, .. }) if current == run_id
        ) {
            guard.remove(session_id);
        }
    }

    /// 仅当登记的 `Compacting` 槽位 `compaction_id` 匹配时释放会话槽位，防止旧守卫误释放后续新槽位。
    pub fn release_compacting(&self, session_id: &str, compaction_id: &str) {
        let mut guard = lock_unpoisoned(&self.active);
        if matches!(
            guard.get(session_id),
            Some(SessionSlot::Compacting { compaction_id: current, .. }) if current == compaction_id
        ) {
            guard.remove(session_id);
        }
    }

    fn release_delete(&self, session_id: &str) {
        let mut guard = lock_unpoisoned(&self.active);
        if matches!(guard.get(session_id), Some(SessionSlot::Deleting)) {
            guard.remove(session_id);
        }
    }

    fn release_workspace_update(&self, session_id: &str) {
        let mut guard = lock_unpoisoned(&self.active);
        if matches!(guard.get(session_id), Some(SessionSlot::UpdatingWorkspace)) {
            guard.remove(session_id);
        }
    }

    fn release_rewind(&self, session_id: &str) {
        let mut guard = lock_unpoisoned(&self.active);
        if matches!(guard.get(session_id), Some(SessionSlot::Rewinding)) {
            guard.remove(session_id);
        }
    }

    /// 触发目标活跃运行或压缩任务的取消信号（幂等）；未找到、处于删除/工作区更新/回退态或 ID 不匹配时返回 `false`。
    #[must_use]
    pub fn cancel(&self, session_id: &str, run_id: Option<&str>) -> bool {
        enum CancelTarget {
            Running(Arc<RunControl>),
            Compacting(CancelSource),
        }

        let target = {
            let guard = lock_unpoisoned(&self.active);
            guard.get(session_id).and_then(|slot| match slot {
                SessionSlot::Running {
                    run_id: current,
                    control,
                    ..
                } if run_id.is_none_or(|expected| current == expected) => {
                    Some(CancelTarget::Running(Arc::clone(control)))
                }
                SessionSlot::Compacting {
                    compaction_id: current,
                    cancel,
                } if run_id.is_none_or(|expected| current == expected) => {
                    Some(CancelTarget::Compacting(cancel.clone()))
                }
                _ => None,
            })
        };
        match target {
            Some(CancelTarget::Running(control)) => {
                control.cancel();
                true
            }
            Some(CancelTarget::Compacting(cancel)) => {
                cancel.cancel();
                true
            }
            None => false,
        }
    }

    /// 跳过目标活跃运行当前代的重试退避等待并立即唤醒重试循环（先释放槽位锁再触发唤醒）；
    /// 非 `Running`、ID 不匹配或当前不在活跃退避等待期时返回 `false`。
    #[must_use]
    pub fn skip_retry_wait(&self, session_id: &str, run_id: Option<&str>) -> bool {
        let target = {
            let guard = lock_unpoisoned(&self.active);
            match guard.get(session_id) {
                Some(SessionSlot::Running {
                    run_id: current,
                    control,
                    ..
                }) if run_id.is_none_or(|expected| current == expected) => {
                    Some(Arc::clone(control))
                }
                _ => None,
            }
        };
        target.is_some_and(|control| control.skip_retry_wait())
    }

    /// 查询指定会话当前是否被任意独占活动槽位占用（`Running`/`Compacting`/`Deleting`/`UpdatingWorkspace`/`Rewinding`）。
    #[must_use]
    pub fn has_active_slot(&self, session_id: &str) -> bool {
        lock_unpoisoned(&self.active).contains_key(session_id)
    }

    /// 查询指定会话当前是否被活跃运行（`Running`）占用。
    #[must_use]
    pub fn is_active(&self, session_id: &str) -> bool {
        let guard = lock_unpoisoned(&self.active);
        matches!(guard.get(session_id), Some(SessionSlot::Running { .. }))
    }

    /// 返回当前处于任意独占活动槽位中的会话 ID 列表，供附件后台清理避让。
    pub(super) fn active_session_ids(&self) -> Vec<String> {
        lock_unpoisoned(&self.active).keys().cloned().collect()
    }

    /// 查询指定会话当前是否被压缩独占槽位（`Compacting`）占用。
    #[must_use]
    pub fn is_compacting(&self, session_id: &str) -> bool {
        let guard = lock_unpoisoned(&self.active);
        matches!(guard.get(session_id), Some(SessionSlot::Compacting { .. }))
    }

    /// 查询指定会话当前是否被删除独占槽位（`Deleting`）占用。
    #[must_use]
    pub fn is_deleting(&self, session_id: &str) -> bool {
        let guard = lock_unpoisoned(&self.active);
        matches!(guard.get(session_id), Some(SessionSlot::Deleting))
    }

    /// 查询指定会话当前是否被工作区更新独占槽位（`UpdatingWorkspace`）占用。
    #[must_use]
    pub fn is_updating_workspace(&self, session_id: &str) -> bool {
        let guard = lock_unpoisoned(&self.active);
        matches!(guard.get(session_id), Some(SessionSlot::UpdatingWorkspace))
    }

    /// 查询指定会话当前是否被回退独占槽位（`Rewinding`）占用。
    #[must_use]
    pub fn is_rewinding(&self, session_id: &str) -> bool {
        let guard = lock_unpoisoned(&self.active);
        matches!(guard.get(session_id), Some(SessionSlot::Rewinding))
    }

    #[cfg(test)]
    pub(super) fn active_slot_count(&self) -> usize {
        lock_unpoisoned(&self.active).len()
    }

    #[cfg(test)]
    pub(super) fn running_resolve_lock_weak(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Option<Weak<tokio::sync::Mutex<()>>> {
        let guard = lock_unpoisoned(&self.active);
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
        let guard = lock_unpoisoned(&self.active);
        match guard.get(session_id) {
            Some(SessionSlot::Running { run_id, .. }) => Some(run_id.clone()),
            _ => None,
        }
    }
}
