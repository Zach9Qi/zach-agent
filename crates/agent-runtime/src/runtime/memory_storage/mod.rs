//! 进程内内存会话存储实现 `InMemoryStorage`（用于无磁盘测试隔离与默认占位）。

mod attachments;
mod records;
mod sessions;
mod snapshots_and_rewind;

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use agent_core::{
    ApprovalMode, AttachmentBlob, AttachmentCleanupReport, AttachmentContent,
    AttachmentMessageBuilder, BoxFuture, CompactionRecord, CoreError, FileSnapshotRecord,
    NewAttachment, SessionAttachmentRecord, SessionRecord, Storage, StoredMessage, TraceEntry,
    TurnOutcomeRecord,
};

use self::attachments::InMemoryAttachmentBlob;

#[derive(Debug, Default)]
pub(super) struct InMemoryStoreInner {
    pub(super) sessions: HashMap<String, SessionRecord>,
    pub(super) messages: HashMap<String, Vec<StoredMessage>>,
    pub(super) traces: HashMap<String, Vec<TraceEntry>>,
    pub(super) file_snapshots: HashMap<String, Vec<FileSnapshotRecord>>,
    pub(super) turn_outcomes: HashMap<String, Vec<TurnOutcomeRecord>>,
    pub(super) compactions: HashMap<String, Vec<CompactionRecord>>,
    attachment_blobs: HashMap<String, InMemoryAttachmentBlob>,
    session_attachments: HashMap<String, Vec<SessionAttachmentRecord>>,
    pub(super) attachment_seq_counters: HashMap<String, u32>,
}

/// 进程内权威会话存储：实现 `agent_core::Storage`，完整保存 IR 历史与 `ReasoningOpaque`。
///
/// 生产环境由 `lib.rs` 装配 SQLite 存储插件，测试环境可直接使用本内存实现隔离磁盘。
#[derive(Debug, Clone, Default)]
pub struct InMemoryStorage {
    pub(super) inner: Arc<RwLock<InMemoryStoreInner>>,
}

impl InMemoryStorage {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub(crate) fn clear_attachment_blobs_for_test(&self) {
        if let Ok(mut guard) = self.inner.write() {
            guard.attachment_blobs.clear();
        }
    }

    #[cfg(test)]
    pub(crate) fn corrupt_attachment_blob_for_test(&self, sha256: &str, bytes: Vec<u8>) {
        if let Ok(mut guard) = self.inner.write()
            && let Some(blob) = guard.attachment_blobs.get_mut(sha256)
        {
            blob.byte_size = bytes.len() as u64;
            blob.bytes = bytes;
        }
    }
}

pub(super) fn validate_non_empty_id(field: &str, value: &str) -> Result<(), CoreError> {
    if value.trim().is_empty() {
        return Err(CoreError::InvalidInput {
            message: format!("{field} 不能为空"),
        });
    }
    Ok(())
}

pub(super) fn validate_optional_workspace_root(
    workspace_root: Option<&str>,
) -> Result<(), CoreError> {
    if let Some(ws) = workspace_root
        && (ws.trim().is_empty() || ws.contains('\0'))
    {
        return Err(CoreError::InvalidInput {
            message: "workspace_root 不能为空或包含空字符 (\\0)".into(),
        });
    }
    Ok(())
}

impl Storage for InMemoryStorage {
    fn create_session(&self, session: SessionRecord) -> BoxFuture<'_, Result<(), CoreError>> {
        Box::pin(async move { self.create_session_sync(session) })
    }

    fn get_session<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(async move { self.get_session_sync(session_id) })
    }

    fn list_sessions(&self) -> BoxFuture<'_, Result<Vec<SessionRecord>, CoreError>> {
        Box::pin(async move { self.list_sessions_sync() })
    }

    fn append_messages<'a>(
        &'a self,
        session_id: &'a str,
        messages: &'a [StoredMessage],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move { self.append_messages_sync(session_id, messages) })
    }

    fn load_messages<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<StoredMessage>, CoreError>> {
        Box::pin(async move { self.load_messages_sync(session_id) })
    }

    fn append_traces<'a>(
        &'a self,
        session_id: &'a str,
        entries: &'a [TraceEntry],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move { self.append_traces_sync(session_id, entries) })
    }

    fn load_traces<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TraceEntry>, CoreError>> {
        Box::pin(async move { self.load_traces_sync(session_id) })
    }

    fn rename_session<'a>(
        &'a self,
        session_id: &'a str,
        title: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(async move { self.rename_session_sync(session_id, title) })
    }

    fn update_session_workspace<'a>(
        &'a self,
        session_id: &'a str,
        workspace_root: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(async move { self.update_session_workspace_sync(session_id, workspace_root) })
    }

    fn update_session_approval_mode<'a>(
        &'a self,
        session_id: &'a str,
        mode: ApprovalMode,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(async move { self.update_session_approval_mode_sync(session_id, mode) })
    }

    fn delete_session<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Result<bool, CoreError>> {
        Box::pin(async move { self.delete_session_sync(session_id) })
    }

    fn record_turn_outcome<'a>(
        &'a self,
        record: &'a TurnOutcomeRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move { self.record_turn_outcome_sync(record) })
    }

    fn load_turn_outcomes<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TurnOutcomeRecord>, CoreError>> {
        Box::pin(async move { self.load_turn_outcomes_sync(session_id) })
    }

    fn append_file_snapshots<'a>(
        &'a self,
        session_id: &'a str,
        snapshots: &'a [FileSnapshotRecord],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move { self.append_file_snapshots_sync(session_id, snapshots) })
    }

    fn load_file_snapshots_from<'a>(
        &'a self,
        session_id: &'a str,
        from_turn_seq: u64,
    ) -> BoxFuture<'a, Result<Vec<FileSnapshotRecord>, CoreError>> {
        Box::pin(async move { self.load_file_snapshots_from_sync(session_id, from_turn_seq) })
    }

    fn append_compaction<'a>(
        &'a self,
        record: &'a CompactionRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move { self.append_compaction_sync(record) })
    }

    fn load_compactions<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<CompactionRecord>, CoreError>> {
        Box::pin(async move { self.load_compactions_sync(session_id) })
    }

    fn rewind_session_to<'a>(
        &'a self,
        session_id: &'a str,
        from_seq: u64,
        from_turn_seq: u64,
    ) -> BoxFuture<'a, Result<SessionRecord, CoreError>> {
        Box::pin(async move { self.rewind_session_to_sync(session_id, from_seq, from_turn_seq) })
    }

    fn load_session_cost_micro_usd<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<u64>, CoreError>> {
        Box::pin(async move { self.load_session_cost_micro_usd_sync(session_id) })
    }

    fn load_all_session_costs_micro_usd(
        &self,
    ) -> BoxFuture<'_, Result<HashMap<String, u64>, CoreError>> {
        Box::pin(async move { self.load_all_session_costs_micro_usd_sync() })
    }

    fn persist_user_message_with_attachments<'a>(
        &'a self,
        session_id: &'a str,
        attachments: Vec<NewAttachment>,
        created_at_ms: i64,
        build_message: AttachmentMessageBuilder,
    ) -> BoxFuture<'a, Result<(StoredMessage, Vec<SessionAttachmentRecord>), CoreError>> {
        Box::pin(async move {
            self.persist_user_message_with_attachments_sync(
                session_id,
                attachments,
                created_at_ms,
                build_message,
            )
        })
    }

    fn persist_tool_attachment<'a>(
        &'a self,
        session_id: &'a str,
        message_seq: u64,
        attachment: NewAttachment,
        created_at_ms: i64,
    ) -> BoxFuture<'a, Result<SessionAttachmentRecord, CoreError>> {
        Box::pin(async move {
            self.persist_tool_attachment_sync(session_id, message_seq, attachment, created_at_ms)
        })
    }

    fn list_session_attachments<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<SessionAttachmentRecord>, CoreError>> {
        Box::pin(async move { self.list_session_attachments_sync(session_id) })
    }

    fn load_attachment<'a>(
        &'a self,
        session_id: &'a str,
        attachment_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<AttachmentContent>, CoreError>> {
        Box::pin(async move { self.load_attachment_sync(session_id, attachment_id) })
    }

    fn load_attachment_blob<'a>(
        &'a self,
        sha256: &'a str,
    ) -> BoxFuture<'a, Result<Option<AttachmentBlob>, CoreError>> {
        Box::pin(async move { self.load_attachment_blob_sync(sha256) })
    }

    fn cleanup_attachments<'a>(
        &'a self,
        max_total_bytes: u64,
        running_session_ids: &'a [String],
    ) -> BoxFuture<'a, Result<AttachmentCleanupReport, CoreError>> {
        Box::pin(async move { self.cleanup_attachments_sync(max_total_bytes, running_session_ids) })
    }
}
