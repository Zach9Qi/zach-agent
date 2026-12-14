//! `InMemoryStorage` 会话元数据与对话消息读写实现。

use std::collections::HashSet;

use agent_core::{
    ApprovalMode, CoreError, SessionRecord, StoredMessage, read_unpoisoned,
    validate_optional_preset_id, write_unpoisoned,
};

use super::attachments::{current_grace_cutoff_ms, reclaim_unreferenced_memory_blobs};
use super::{InMemoryStorage, validate_non_empty_id, validate_optional_workspace_root};

impl InMemoryStorage {
    pub(super) fn create_session_sync(&self, session: SessionRecord) -> Result<(), CoreError> {
        validate_non_empty_id("session.id", &session.id)?;
        validate_optional_workspace_root(session.workspace_root.as_deref())?;
        validate_optional_preset_id(session.preset_id.as_deref())?;
        let mut guard = write_unpoisoned(&self.inner);
        if guard.sessions.contains_key(&session.id) {
            return Err(CoreError::Storage {
                message: format!("会话 `{}` 已存在", session.id),
            });
        }
        let id = session.id.clone();
        guard.sessions.insert(id.clone(), session);
        guard.messages.entry(id.clone()).or_default();
        guard.traces.entry(id.clone()).or_default();
        guard.file_snapshots.entry(id.clone()).or_default();
        guard.turn_outcomes.entry(id.clone()).or_default();
        guard.compactions.entry(id.clone()).or_default();
        guard.session_attachments.entry(id).or_default();
        Ok(())
    }

    pub(super) fn get_session_sync(
        &self,
        session_id: &str,
    ) -> Result<Option<SessionRecord>, CoreError> {
        validate_non_empty_id("session_id", session_id)?;
        let guard = read_unpoisoned(&self.inner);
        Ok(guard.sessions.get(session_id).cloned())
    }

    pub(super) fn list_sessions_sync(&self) -> Result<Vec<SessionRecord>, CoreError> {
        let guard = read_unpoisoned(&self.inner);
        let mut list: Vec<SessionRecord> = guard.sessions.values().cloned().collect();
        list.sort_by(|a, b| {
            b.updated_at_ms
                .cmp(&a.updated_at_ms)
                .then(b.created_at_ms.cmp(&a.created_at_ms))
                .then(a.id.cmp(&b.id))
        });
        Ok(list)
    }

    pub(super) fn append_messages_sync(
        &self,
        session_id: &str,
        messages: &[StoredMessage],
    ) -> Result<(), CoreError> {
        validate_non_empty_id("session_id", session_id)?;
        agent_core::validate_no_inline_base64_messages(messages)?;
        if messages.is_empty() {
            return Ok(());
        }
        let mut max_ts = i64::MIN;
        for msg in messages {
            validate_non_empty_id("message.id", &msg.id)?;
            if msg.session_id != session_id {
                return Err(CoreError::InvalidInput {
                    message: format!(
                        "消息 `{}` 的 session_id (`{}`) 与目标会话 `{session_id}` 不一致",
                        msg.id, msg.session_id
                    ),
                });
            }
            max_ts = max_ts.max(msg.created_at_ms);
        }
        let mut guard = write_unpoisoned(&self.inner);
        if !guard.sessions.contains_key(session_id) {
            return Err(CoreError::Storage {
                message: format!("会话 `{session_id}` 不存在"),
            });
        }
        let mut seen_ids: HashSet<&str> = HashSet::with_capacity(messages.len());
        let mut seen_seqs: HashSet<u64> = HashSet::with_capacity(messages.len());
        let existing_session_msgs = guard.messages.get(session_id);
        for msg in messages {
            if !seen_ids.insert(msg.id.as_str())
                || guard
                    .messages
                    .values()
                    .flatten()
                    .any(|existing| existing.id == msg.id)
            {
                return Err(CoreError::Storage {
                    message: format!("消息主键 `{}` 已存在", msg.id),
                });
            }
            if !seen_seqs.insert(msg.seq)
                || existing_session_msgs
                    .is_some_and(|items| items.iter().any(|existing| existing.seq == msg.seq))
            {
                return Err(CoreError::Storage {
                    message: format!("会话 `{session_id}` 的消息序号 `{}` 已存在", msg.seq),
                });
            }
        }
        guard
            .messages
            .entry(session_id.to_owned())
            .or_default()
            .extend(messages.iter().cloned());
        if let Some(session) = guard.sessions.get_mut(session_id) {
            session.updated_at_ms = session.updated_at_ms.max(max_ts);
        }
        Ok(())
    }

    pub(super) fn load_messages_sync(
        &self,
        session_id: &str,
    ) -> Result<Vec<StoredMessage>, CoreError> {
        validate_non_empty_id("session_id", session_id)?;
        let guard = read_unpoisoned(&self.inner);
        let mut list = guard.messages.get(session_id).cloned().unwrap_or_default();
        list.sort_by_key(|m| m.seq);
        Ok(list)
    }

    pub(super) fn rename_session_sync(
        &self,
        session_id: &str,
        title: &str,
    ) -> Result<Option<SessionRecord>, CoreError> {
        validate_non_empty_id("session_id", session_id)?;
        validate_non_empty_id("title", title)?;
        let mut guard = write_unpoisoned(&self.inner);
        let Some(record) = guard.sessions.get_mut(session_id) else {
            return Ok(None);
        };
        record.title = title.to_owned();
        Ok(Some(record.clone()))
    }

    pub(super) fn update_session_workspace_sync(
        &self,
        session_id: &str,
        workspace_root: Option<&str>,
    ) -> Result<Option<SessionRecord>, CoreError> {
        validate_non_empty_id("session_id", session_id)?;
        validate_optional_workspace_root(workspace_root)?;
        let mut guard = write_unpoisoned(&self.inner);
        let Some(record) = guard.sessions.get_mut(session_id) else {
            return Ok(None);
        };
        record.workspace_root = workspace_root.map(str::to_owned);
        Ok(Some(record.clone()))
    }

    pub(super) fn update_session_approval_mode_sync(
        &self,
        session_id: &str,
        mode: ApprovalMode,
    ) -> Result<Option<SessionRecord>, CoreError> {
        validate_non_empty_id("session_id", session_id)?;
        let mut guard = write_unpoisoned(&self.inner);
        let Some(record) = guard.sessions.get_mut(session_id) else {
            return Ok(None);
        };
        record.approval_mode = mode;
        Ok(Some(record.clone()))
    }

    pub(super) fn update_session_preset_sync(
        &self,
        session_id: &str,
        preset_id: Option<&str>,
    ) -> Result<Option<SessionRecord>, CoreError> {
        validate_non_empty_id("session_id", session_id)?;
        validate_optional_preset_id(preset_id)?;
        let mut guard = write_unpoisoned(&self.inner);
        let Some(record) = guard.sessions.get_mut(session_id) else {
            return Ok(None);
        };
        record.preset_id = preset_id.map(str::to_owned);
        Ok(Some(record.clone()))
    }

    pub(super) fn delete_session_sync(&self, session_id: &str) -> Result<bool, CoreError> {
        validate_non_empty_id("session_id", session_id)?;
        let mut guard = write_unpoisoned(&self.inner);
        let removed = guard.sessions.remove(session_id).is_some();
        guard.messages.remove(session_id);
        guard.traces.remove(session_id);
        guard.file_snapshots.remove(session_id);
        guard.turn_outcomes.remove(session_id);
        guard.compactions.remove(session_id);
        guard.session_attachments.remove(session_id);
        reclaim_unreferenced_memory_blobs(&mut guard, current_grace_cutoff_ms());
        Ok(removed)
    }
}
