//! `InMemoryStorage` 文件快照记录与会话级原子回退截断实现。

use agent_core::{
    AttachmentOrigin, ContentBlock, CoreError, FileSnapshotRecord, Role, SessionRecord,
    read_unpoisoned, write_unpoisoned,
};

use super::attachments::reclaim_unreferenced_memory_blobs;
use super::{InMemoryStorage, validate_non_empty_id};

impl InMemoryStorage {
    pub(super) fn append_file_snapshots_sync(
        &self,
        session_id: &str,
        snapshots: &[FileSnapshotRecord],
    ) -> Result<(), CoreError> {
        validate_non_empty_id("session_id", session_id)?;
        if snapshots.is_empty() {
            return Ok(());
        }
        for snap in snapshots {
            validate_non_empty_id("snapshot.id", &snap.id)?;
            if snap.session_id != session_id {
                return Err(CoreError::InvalidInput {
                    message: format!(
                        "文件快照 `{}` 的 session_id 与目标会话 `{session_id}` 不一致",
                        snap.id
                    ),
                });
            }
        }
        let mut guard = write_unpoisoned(&self.inner);
        if !guard.sessions.contains_key(session_id) {
            return Err(CoreError::Storage {
                message: format!("会话 `{session_id}` 不存在"),
            });
        }
        let list = guard
            .file_snapshots
            .entry(session_id.to_owned())
            .or_default();
        for snap in snapshots {
            let duplicate = list.iter().any(|existing| {
                existing.turn_seq == snap.turn_seq && existing.path_key == snap.path_key
            });
            if !duplicate {
                list.push(snap.clone());
            }
        }
        Ok(())
    }

    pub(super) fn load_file_snapshots_from_sync(
        &self,
        session_id: &str,
        from_turn_seq: u64,
    ) -> Result<Vec<FileSnapshotRecord>, CoreError> {
        validate_non_empty_id("session_id", session_id)?;
        let guard = read_unpoisoned(&self.inner);
        let mut list: Vec<FileSnapshotRecord> = guard
            .file_snapshots
            .get(session_id)
            .map(|items| {
                items
                    .iter()
                    .filter(|s| s.turn_seq >= from_turn_seq)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        list.sort_by(|a, b| {
            a.turn_seq
                .cmp(&b.turn_seq)
                .then_with(|| a.created_at_ms.cmp(&b.created_at_ms))
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(list)
    }

    pub(super) fn rewind_session_to_sync(
        &self,
        session_id: &str,
        from_seq: u64,
        from_turn_seq: u64,
    ) -> Result<SessionRecord, CoreError> {
        validate_non_empty_id("session_id", session_id)?;
        let mut guard = write_unpoisoned(&self.inner);
        if !guard.sessions.contains_key(session_id) {
            return Err(CoreError::InvalidInput {
                message: format!("会话 `{session_id}` 不存在"),
            });
        }
        if let Some(msgs) = guard.messages.get_mut(session_id) {
            msgs.retain(|m| m.seq < from_seq);
        }
        if let Some(atts) = guard.session_attachments.get_mut(session_id) {
            atts.retain(|a| a.message_seq < from_seq);
        }
        reclaim_unreferenced_memory_blobs(&mut guard);
        let max_att_seq_no = guard
            .session_attachments
            .get(session_id)
            .and_then(|atts| {
                atts.iter()
                    .filter(|a| a.origin == AttachmentOrigin::User)
                    .filter_map(|a| a.seq_no)
                    .max()
            })
            .unwrap_or(0);
        let max_msg_seq_no = guard
            .messages
            .get(session_id)
            .and_then(|msgs| {
                msgs.iter()
                    .filter(|m| m.message.role == Role::User)
                    .flat_map(|m| m.message.content.iter())
                    .filter_map(|b| match b {
                        ContentBlock::ImageRef { seq_no, .. } => Some(*seq_no),
                        _ => None,
                    })
                    .max()
            })
            .unwrap_or(0);
        guard
            .attachment_seq_counters
            .insert(session_id.to_owned(), max_att_seq_no.max(max_msg_seq_no));
        if let Some(traces) = guard.traces.get_mut(session_id) {
            traces.retain(|t| t.turn_seq < from_turn_seq);
        }
        if let Some(snaps) = guard.file_snapshots.get_mut(session_id) {
            snaps.retain(|s| s.turn_seq < from_turn_seq);
        }
        if let Some(outcomes) = guard.turn_outcomes.get_mut(session_id) {
            outcomes.retain(|item| item.turn_seq < from_turn_seq);
        }
        if let Some(compactions) = guard.compactions.get_mut(session_id) {
            compactions.retain(|c| {
                c.source_max_seq < from_seq
                    && c.first_kept_seq <= from_seq
                    && c.anchor_turn_seq < from_turn_seq
            });
        }
        let max_msg_ts = guard
            .messages
            .get(session_id)
            .and_then(|msgs| msgs.iter().map(|m| m.created_at_ms).max());
        let max_trace_ts = guard
            .traces
            .get(session_id)
            .and_then(|traces| traces.iter().map(|t| t.created_at_ms).max());
        let max_outcome_ts = guard
            .turn_outcomes
            .get(session_id)
            .and_then(|outcomes| outcomes.iter().map(|item| item.finished_at_ms).max());
        let max_compaction_ts = guard
            .compactions
            .get(session_id)
            .and_then(|items| items.iter().map(|c| c.created_at_ms).max());
        let session =
            guard
                .sessions
                .get_mut(session_id)
                .ok_or_else(|| CoreError::InvalidInput {
                    message: format!("会话 `{session_id}` 不存在"),
                })?;
        let mut updated = session.created_at_ms;
        for ts in [max_msg_ts, max_trace_ts, max_outcome_ts, max_compaction_ts]
            .into_iter()
            .flatten()
        {
            updated = updated.max(ts);
        }
        session.updated_at_ms = updated;
        Ok(session.clone())
    }
}
