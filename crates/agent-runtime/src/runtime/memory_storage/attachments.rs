//! `InMemoryStorage` 图片附件内容寻址、原子落盘与 3 层清理实现（与 `SqliteStorage` 100% 对拍）。

use std::collections::HashSet;

use agent_core::{
    AttachmentBlob, AttachmentCleanupReport, AttachmentContent, AttachmentMessageBuilder,
    AttachmentOrigin, CoreError, NewAttachment, SessionAttachmentRecord, StoredMessage,
    build_user_message_with_attachment_records, is_valid_sha256_hex, read_unpoisoned,
    validate_new_attachment, validate_new_attachments, write_unpoisoned,
};
use sha2::{Digest, Sha256};

use super::{InMemoryStorage, InMemoryStoreInner, validate_non_empty_id};

#[derive(Debug, Clone)]
pub(super) struct InMemoryAttachmentBlob {
    pub(super) media_type: String,
    pub(super) byte_size: u64,
    pub(super) bytes: Vec<u8>,
}

pub(super) fn reclaim_unreferenced_memory_blobs(guard: &mut InMemoryStoreInner) -> (u64, u64) {
    let active_hashes: HashSet<String> = guard
        .session_attachments
        .values()
        .flatten()
        .map(|att| att.sha256.clone())
        .collect();
    let mut deleted = 0u64;
    let mut reclaimed = 0u64;
    guard.attachment_blobs.retain(|sha256, blob| {
        if active_hashes.contains(sha256) {
            true
        } else {
            deleted = deleted.saturating_add(1);
            reclaimed = reclaimed.saturating_add(blob.byte_size);
            false
        }
    });
    (deleted, reclaimed)
}

fn push_attachment_and_blob(
    guard: &mut InMemoryStoreInner,
    session_id: &str,
    rec: SessionAttachmentRecord,
    bytes: Vec<u8>,
) {
    guard
        .attachment_blobs
        .entry(rec.sha256.clone())
        .or_insert(InMemoryAttachmentBlob {
            media_type: rec.media_type.clone(),
            byte_size: rec.byte_size,
            bytes,
        });
    guard
        .session_attachments
        .entry(session_id.to_owned())
        .or_default()
        .push(rec);
}

impl InMemoryStorage {
    pub(super) fn persist_user_message_with_attachments_sync(
        &self,
        session_id: &str,
        attachments: Vec<NewAttachment>,
        created_at_ms: i64,
        build_message: AttachmentMessageBuilder,
    ) -> Result<(StoredMessage, Vec<SessionAttachmentRecord>), CoreError> {
        validate_non_empty_id("session_id", session_id)?;
        let validated = validate_new_attachments(&attachments)?;
        let hashes: Vec<String> = attachments.iter().map(|a| sha256_hex(&a.bytes)).collect();

        let mut guard = write_unpoisoned(&self.inner);
        if !guard.sessions.contains_key(session_id) {
            return Err(CoreError::Storage {
                message: format!("会话 `{session_id}` 不存在"),
            });
        }
        let next_seq = guard
            .messages
            .get(session_id)
            .and_then(|msgs| msgs.iter().map(|m| m.seq).max())
            .map_or(0, |s| s.saturating_add(1));
        let base_seq_no = guard
            .attachment_seq_counters
            .get(session_id)
            .copied()
            .unwrap_or(0);

        let (stored, records) = build_user_message_with_attachment_records(
            session_id,
            next_seq,
            base_seq_no,
            created_at_ms,
            &validated,
            &hashes,
            build_message,
        )?;
        if guard.messages.values().flatten().any(|m| m.id == stored.id) {
            return Err(CoreError::Storage {
                message: format!("消息主键 `{}` 已存在", stored.id),
            });
        }

        let next_counter = records
            .last()
            .and_then(|rec| rec.seq_no)
            .unwrap_or(base_seq_no);
        for (att, rec) in attachments.into_iter().zip(records.iter()) {
            push_attachment_and_blob(&mut guard, session_id, rec.clone(), att.bytes);
        }
        guard
            .messages
            .entry(session_id.to_owned())
            .or_default()
            .push(stored.clone());
        let counter_slot = guard
            .attachment_seq_counters
            .entry(session_id.to_owned())
            .or_insert(0);
        *counter_slot = (*counter_slot).max(next_counter);
        if let Some(session) = guard.sessions.get_mut(session_id) {
            session.updated_at_ms = session.updated_at_ms.max(created_at_ms);
        }
        Ok((stored, records))
    }

    pub(super) fn persist_tool_attachment_sync(
        &self,
        session_id: &str,
        message_seq: u64,
        attachment: NewAttachment,
        created_at_ms: i64,
    ) -> Result<SessionAttachmentRecord, CoreError> {
        validate_non_empty_id("session_id", session_id)?;
        let validated = validate_new_attachment(&attachment)?;
        let sha256 = sha256_hex(&attachment.bytes);

        let mut guard = write_unpoisoned(&self.inner);
        if !guard.sessions.contains_key(session_id) {
            return Err(CoreError::Storage {
                message: format!("写入工具图片失败：会话 `{session_id}` 不存在"),
            });
        }

        let existing_ids: HashSet<&str> = guard
            .session_attachments
            .get(session_id)
            .map(|atts| {
                atts.iter()
                    .filter(|att| {
                        att.origin == AttachmentOrigin::Tool && att.message_seq == message_seq
                    })
                    .map(|att| att.id.as_str())
                    .collect()
            })
            .unwrap_or_default();
        let mut suffix = existing_ids.len();
        let attachment_id = loop {
            let candidate = format!("{session_id}:tool:{message_seq}:{suffix}");
            if !existing_ids.contains(candidate.as_str()) {
                break candidate;
            }
            suffix = suffix.saturating_add(1);
        };

        let record = SessionAttachmentRecord {
            id: attachment_id,
            session_id: session_id.to_owned(),
            origin: AttachmentOrigin::Tool,
            seq_no: None,
            message_seq,
            sha256,
            filename: validated.filename,
            media_type: validated.media_type,
            byte_size: validated.byte_size,
            width: validated.width,
            height: validated.height,
            created_at_ms,
        };
        push_attachment_and_blob(&mut guard, session_id, record.clone(), attachment.bytes);
        Ok(record)
    }

    pub(super) fn list_session_attachments_sync(
        &self,
        session_id: &str,
    ) -> Result<Vec<SessionAttachmentRecord>, CoreError> {
        validate_non_empty_id("session_id", session_id)?;
        let guard = read_unpoisoned(&self.inner);
        let mut list = guard
            .session_attachments
            .get(session_id)
            .cloned()
            .unwrap_or_default();
        list.sort_by(|a, b| {
            let origin_rank = |origin: AttachmentOrigin| match origin {
                AttachmentOrigin::User => 0u8,
                AttachmentOrigin::Tool => 1u8,
            };
            origin_rank(a.origin)
                .cmp(&origin_rank(b.origin))
                .then_with(|| a.seq_no.unwrap_or(0).cmp(&b.seq_no.unwrap_or(0)))
                .then_with(|| a.message_seq.cmp(&b.message_seq))
                .then_with(|| a.created_at_ms.cmp(&b.created_at_ms))
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(list)
    }

    pub(super) fn load_attachment_sync(
        &self,
        session_id: &str,
        attachment_id: &str,
    ) -> Result<Option<AttachmentContent>, CoreError> {
        validate_non_empty_id("session_id", session_id)?;
        validate_non_empty_id("attachment_id", attachment_id)?;
        let guard = read_unpoisoned(&self.inner);
        let Some(record) = guard
            .session_attachments
            .get(session_id)
            .and_then(|atts| atts.iter().find(|a| a.id == attachment_id))
            .cloned()
        else {
            return Ok(None);
        };
        Ok(Some(match guard.attachment_blobs.get(&record.sha256) {
            Some(blob) => AttachmentContent::Active {
                record,
                bytes: blob.bytes.clone(),
            },
            None => AttachmentContent::Missing { record },
        }))
    }

    pub(super) fn load_attachment_blob_sync(
        &self,
        sha256: &str,
    ) -> Result<Option<AttachmentBlob>, CoreError> {
        validate_non_empty_id("sha256", sha256)?;
        if !is_valid_sha256_hex(sha256) {
            return Ok(None);
        }
        let guard = read_unpoisoned(&self.inner);
        Ok(guard
            .attachment_blobs
            .get(sha256)
            .map(|blob| AttachmentBlob {
                media_type: blob.media_type.clone(),
                bytes: blob.bytes.clone(),
            }))
    }

    pub(super) fn cleanup_attachments_sync(
        &self,
        max_total_bytes: u64,
        running_session_ids: &[String],
    ) -> Result<AttachmentCleanupReport, CoreError> {
        let running: HashSet<&str> = running_session_ids.iter().map(String::as_str).collect();
        let mut guard = write_unpoisoned(&self.inner);

        let (mut deleted_blobs, mut reclaimed_bytes) =
            reclaim_unreferenced_memory_blobs(&mut guard);
        let mut total_bytes: u64 = guard.attachment_blobs.values().map(|b| b.byte_size).sum();

        let mut deleted_attachments = 0u64;
        if total_bytes > max_total_bytes {
            let mut candidates: Vec<(i64, u8, i64, u64, u32, String, String)> = Vec::new();
            for (sid, atts) in &guard.session_attachments {
                if running.contains(sid.as_str()) {
                    continue;
                }
                let updated_at_ms = guard
                    .sessions
                    .get(sid)
                    .map_or(i64::MIN, |s| s.updated_at_ms);
                for att in atts {
                    let origin_rank = match att.origin {
                        AttachmentOrigin::Tool => 0u8,
                        AttachmentOrigin::User => 1u8,
                    };
                    candidates.push((
                        updated_at_ms,
                        origin_rank,
                        att.created_at_ms,
                        att.message_seq,
                        att.seq_no.unwrap_or(0),
                        att.id.clone(),
                        sid.clone(),
                    ));
                }
            }
            candidates.sort();

            for (_, _, _, _, _, att_id, sid) in candidates {
                if total_bytes <= max_total_bytes {
                    break;
                }
                let removed = guard.session_attachments.get_mut(&sid).is_some_and(|atts| {
                    let before = atts.len();
                    atts.retain(|a| a.id != att_id);
                    atts.len() < before
                });
                if removed {
                    deleted_attachments = deleted_attachments.saturating_add(1);
                    let (d, r) = reclaim_unreferenced_memory_blobs(&mut guard);
                    deleted_blobs = deleted_blobs.saturating_add(d);
                    reclaimed_bytes = reclaimed_bytes.saturating_add(r);
                    total_bytes = total_bytes.saturating_sub(r);
                }
            }
        }

        Ok(AttachmentCleanupReport {
            deleted_attachments,
            deleted_blobs,
            reclaimed_bytes,
            deleted_orphan_files: 0,
        })
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0x0F)]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::sha256_hex;

    #[test]
    fn sha256_hex_matches_nist_single_and_multi_block_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }
}
