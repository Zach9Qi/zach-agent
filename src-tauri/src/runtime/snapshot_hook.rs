//! 单轮对话文件变更快照钩子：锚定 `UserMessagePersisted.turn_seq`，在 `after_tool` 与轮末强刷落盘（ADR-0023 第 3 节）。
//!
//! 不变量：
//! 1. `Hook::on_event` 仅在收到本会话 `AgentEvent::UserMessagePersisted` 时记录 `turn_seq`，
//!    绝不在返回 `()` 的 `on_event` 中执行任何数据库写入，避免静默吞错；
//! 2. `FileSnapshotRecorder::record_file_change` 在 `turn_seq == None` 时显式返回 `Err`，
//!    严禁兜底归入 `turn_seq = 0`；
//! 3. 仅在可返回 `Result` 的 `Hook::after_tool` 与轮次结束前显式调用的 `flush().await` 写库，
//!    若写库失败必须向上传播错误并完整保留未落盘缓冲，绝不静默丢失快照。

use std::collections::HashSet;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use agent_core::{
    AgentEvent, BoxFuture, CapturedFileChange, CoreError, FileSnapshotRecord, FileSnapshotRecorder,
    Hook, Storage, ToolCallContext, ToolOutput,
};

use super::now_unix_ms;

#[derive(Debug, Default)]
struct SnapshotHookState {
    turn_seq: Option<u64>,
    seen_keys: HashSet<String>,
    pending: Vec<FileSnapshotRecord>,
}

/// 绑定单次运行的文件写前快照采集器与异步落盘钩子（同时实现 `FileSnapshotRecorder` 与 `Hook`）。
pub struct TurnFileSnapshotHook {
    session_id: String,
    run_id: String,
    storage: Arc<dyn Storage>,
    state: Mutex<SnapshotHookState>,
    flush_lock: tokio::sync::Mutex<()>,
    seq_counter: AtomicU64,
}

impl fmt::Debug for TurnFileSnapshotHook {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        f.debug_struct("TurnFileSnapshotHook")
            .field("session_id", &self.session_id)
            .field("run_id", &self.run_id)
            .field("turn_seq", &guard.turn_seq)
            .field("pending_len", &guard.pending.len())
            .finish_non_exhaustive()
    }
}

impl TurnFileSnapshotHook {
    #[must_use]
    pub fn new(session_id: String, run_id: String, storage: Arc<dyn Storage>) -> Self {
        Self {
            session_id,
            run_id,
            storage,
            state: Mutex::new(SnapshotHookState::default()),
            flush_lock: tokio::sync::Mutex::new(()),
            seq_counter: AtomicU64::new(0),
        }
    }

    /// 将当前尚未持久化的快照批量写入底层存储；写库失败时完整保留缓冲并向上返回错误。
    pub async fn flush(&self) -> Result<(), CoreError> {
        let _flush_guard = self.flush_lock.lock().await;
        let batch: Vec<FileSnapshotRecord> = {
            let guard = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if guard.pending.is_empty() {
                return Ok(());
            }
            guard.pending.clone()
        };
        let committed_len = batch.len();
        self.storage
            .append_file_snapshots(&self.session_id, &batch)
            .await?;

        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let remove_len = committed_len.min(guard.pending.len());
        guard.pending.drain(..remove_len);
        Ok(())
    }

    /// 返回当前尚未落盘的缓冲快照条数（供单元测试断言失败保留与强刷清空）。
    #[cfg(test)]
    #[must_use]
    pub(crate) fn pending_count(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pending
            .len()
    }
}

impl FileSnapshotRecorder for TurnFileSnapshotHook {
    fn record_file_change(&self, change: CapturedFileChange) -> Result<(), CoreError> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(turn_seq) = guard.turn_seq else {
            return Err(CoreError::Internal {
                message: format!(
                    "拒绝写入文件快照：会话 `{}` 尚未收到 UserMessagePersisted 锚点（turn_seq 缺失）",
                    self.session_id
                ),
            });
        };
        if !guard.seen_keys.insert(change.path_key.clone()) {
            return Ok(());
        }
        let seq = self.seq_counter.fetch_add(1, Ordering::Relaxed);
        guard.pending.push(FileSnapshotRecord {
            id: format!("{}:snap:{seq}", self.run_id),
            session_id: self.session_id.clone(),
            turn_seq,
            run_id: self.run_id.clone(),
            workspace_root: change.workspace_root,
            canonical_path: change.canonical_path,
            relative_path: change.relative_path,
            inside_workspace: change.inside_workspace,
            path_key: change.path_key,
            pre_state: change.pre_state,
            created_parents: change.created_parents,
            created_at_ms: now_unix_ms(),
        });
        Ok(())
    }
}

impl Hook for TurnFileSnapshotHook {
    fn on_event<'a>(&'a self, event: &'a AgentEvent) -> BoxFuture<'a, ()> {
        // 仅在收到本会话 UserMessagePersisted 时锚定 turn_seq，绝不在返回 () 的事件回调中写库。
        if let AgentEvent::UserMessagePersisted {
            session_id,
            turn_seq,
            ..
        } = event
            && session_id == &self.session_id
        {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.turn_seq = Some(*turn_seq);
        }
        Box::pin(std::future::ready(()))
    }

    fn after_tool<'a>(
        &'a self,
        _call: &'a ToolCallContext,
        _output: &'a mut ToolOutput,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move { self.flush().await })
    }
}
