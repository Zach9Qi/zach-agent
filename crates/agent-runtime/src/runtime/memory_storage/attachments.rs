//! `InMemoryStorage` 图片附件内容寻址、原子落盘与两层清理实现（与 `SqliteStorage` Schema v13 对拍）。

use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

use agent_core::{
    AttachmentBlob, AttachmentCleanupReport, AttachmentMessageBuilder, CoreError, ImageFormat,
    MAX_TOTAL_ATTACHMENT_BYTES, NewAttachment, STAGED_ATTACHMENT_GRACE_MS, SessionAttachmentRecord,
    StoredMessage, UserAttachmentInput, ValidatedAttachment,
    build_user_message_with_attachment_records, is_valid_sha256_hex, read_unpoisoned,
    validate_new_tool_attachment, validate_new_user_attachment, validate_user_attachment_inputs,
    write_unpoisoned,
};
use sha2::{Digest, Sha256};

use super::{InMemoryStorage, InMemoryStoreInner, validate_non_empty_id};

#[derive(Debug, Clone)]
pub(super) struct InMemoryAttachmentBlob {
    pub(super) media_type: String,
    pub(super) byte_size: u64,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) created_at_ms: i64,
    pub(super) staged_at_ms: Option<i64>,
    pub(super) bytes: Vec<u8>,
}

pub(super) fn current_grace_cutoff_ms() -> i64 {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    now_ms.saturating_sub(STAGED_ATTACHMENT_GRACE_MS)
}

pub(super) fn reclaim_unreferenced_memory_blobs(
    guard: &mut InMemoryStoreInner,
    grace_cutoff_ms: i64,
) -> (u64, u64) {
    let active_hashes: HashSet<String> = guard
        .session_attachments
        .values()
        .flat_map(|set| set.iter().map(|(_, sha256)| sha256.clone()))
        .collect();
    let mut deleted = 0u64;
    let mut reclaimed = 0u64;
    guard.attachment_blobs.retain(|sha256, blob| {
        if active_hashes.contains(sha256)
            || blob.staged_at_ms.is_some_and(|ts| ts >= grace_cutoff_ms)
        {
            true
        } else {
            deleted = deleted.saturating_add(1);
            reclaimed = reclaimed.saturating_add(blob.byte_size);
            false
        }
    });
    (deleted, reclaimed)
}

fn insert_memory_attachment_and_blob(
    guard: &mut InMemoryStoreInner,
    session_id: &str,
    message_seq: u64,
    rec: &SessionAttachmentRecord,
    bytes: Option<Vec<u8>>,
) {
    if let Some(bytes) = bytes {
        guard
            .attachment_blobs
            .entry(rec.sha256.clone())
            .or_insert(InMemoryAttachmentBlob {
                media_type: rec.media_type.clone(),
                byte_size: rec.byte_size,
                width: rec.width,
                height: rec.height,
                created_at_ms: rec.created_at_ms,
                staged_at_ms: None,
                bytes,
            });
    }
    guard
        .session_attachments
        .entry(session_id.to_owned())
        .or_default()
        .insert((message_seq, rec.sha256.clone()));
}

impl InMemoryStorage {
    pub(super) fn stage_attachment_blob_sync(
        &self,
        attachment: NewAttachment,
        staged_at_ms: i64,
    ) -> Result<SessionAttachmentRecord, CoreError> {
        let validated = validate_new_user_attachment(&attachment)?;
        let sha256 = sha256_hex(&attachment.bytes);
        let mut guard = write_unpoisoned(&self.inner);
        let entry = guard
            .attachment_blobs
            .entry(sha256.clone())
            .and_modify(|existing| {
                existing.staged_at_ms = Some(existing.staged_at_ms.unwrap_or(0).max(staged_at_ms));
            })
            .or_insert_with(|| InMemoryAttachmentBlob {
                media_type: validated.media_type.clone(),
                byte_size: validated.byte_size,
                width: validated.width,
                height: validated.height,
                created_at_ms: staged_at_ms,
                staged_at_ms: Some(staged_at_ms),
                bytes: attachment.bytes,
            });
        Ok(SessionAttachmentRecord {
            sha256,
            media_type: validated.media_type,
            byte_size: validated.byte_size,
            width: validated.width,
            height: validated.height,
            created_at_ms: entry.created_at_ms,
        })
    }

    pub(super) fn persist_user_message_with_attachments_sync(
        &self,
        session_id: &str,
        attachments: Vec<UserAttachmentInput>,
        created_at_ms: i64,
        build_message: AttachmentMessageBuilder,
    ) -> Result<(StoredMessage, Vec<SessionAttachmentRecord>), CoreError> {
        validate_non_empty_id("session_id", session_id)?;
        let prevalidated = validate_user_attachment_inputs(&attachments)?;

        let mut guard = write_unpoisoned(&self.inner);
        if !guard.sessions.contains_key(session_id) {
            return Err(CoreError::Storage {
                message: format!("会话 `{session_id}` 不存在"),
            });
        }

        let mut validated = Vec::with_capacity(attachments.len());
        let mut hashes = Vec::with_capacity(attachments.len());
        let mut inline_blobs: Vec<Option<Vec<u8>>> = Vec::with_capacity(attachments.len());
        let mut total_bytes = 0u64;

        for (item, maybe_valid) in attachments.into_iter().zip(prevalidated) {
            match (item, maybe_valid) {
                (UserAttachmentInput::BlobRef { sha256 }, None) => {
                    let existing = guard.attachment_blobs.get(&sha256).ok_or_else(|| {
                        CoreError::InvalidInput {
                            message: format!("引用的预暂存图片 `{sha256}` 不存在，请重新选择图片"),
                        }
                    })?;
                    let format =
                        ImageFormat::from_media_type(&existing.media_type).ok_or_else(|| {
                            CoreError::Storage {
                                message: format!(
                                    "attachment_blobs `{sha256}` 的 media_type 非法: `{}`",
                                    existing.media_type
                                ),
                            }
                        })?;
                    let meta = ValidatedAttachment {
                        format,
                        media_type: existing.media_type.clone(),
                        byte_size: existing.byte_size,
                        width: existing.width,
                        height: existing.height,
                    };
                    total_bytes = total_bytes.checked_add(meta.byte_size).ok_or_else(|| {
                        CoreError::InvalidInput {
                            message: "单条消息图片总大小溢出".into(),
                        }
                    })?;
                    validated.push(meta);
                    hashes.push(sha256);
                    inline_blobs.push(None);
                }
                (UserAttachmentInput::Inline(att), Some(meta)) => {
                    total_bytes = total_bytes.checked_add(meta.byte_size).ok_or_else(|| {
                        CoreError::InvalidInput {
                            message: "单条消息图片总大小溢出".into(),
                        }
                    })?;
                    let hash = sha256_hex(&att.bytes);
                    validated.push(meta);
                    hashes.push(hash);
                    inline_blobs.push(Some(att.bytes));
                }
                _ => {
                    return Err(CoreError::Internal {
                        message: "附件预校验结果与输入变体不匹配".into(),
                    });
                }
            }
        }

        if total_bytes > MAX_TOTAL_ATTACHMENT_BYTES {
            return Err(CoreError::InvalidInput {
                message: format!(
                    "单条消息图片总大小 {total_bytes} 字节超过上限 {MAX_TOTAL_ATTACHMENT_BYTES} 字节"
                ),
            });
        }

        let next_seq = guard
            .messages
            .get(session_id)
            .and_then(|msgs| msgs.iter().map(|m| m.seq).max())
            .map_or(0, |s| s.saturating_add(1));

        let (stored, records) = build_user_message_with_attachment_records(
            session_id,
            next_seq,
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

        for (maybe_bytes, rec) in inline_blobs.into_iter().zip(records.iter()) {
            insert_memory_attachment_and_blob(&mut guard, session_id, next_seq, rec, maybe_bytes);
        }
        guard
            .messages
            .entry(session_id.to_owned())
            .or_default()
            .push(stored.clone());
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
        let validated = validate_new_tool_attachment(&attachment)?;
        let sha256 = sha256_hex(&attachment.bytes);

        let mut guard = write_unpoisoned(&self.inner);
        if !guard.sessions.contains_key(session_id) {
            return Err(CoreError::Storage {
                message: format!("写入工具图片失败：会话 `{session_id}` 不存在"),
            });
        }

        let record = SessionAttachmentRecord {
            sha256,
            media_type: validated.media_type,
            byte_size: validated.byte_size,
            width: validated.width,
            height: validated.height,
            created_at_ms,
        };
        insert_memory_attachment_and_blob(
            &mut guard,
            session_id,
            message_seq,
            &record,
            Some(attachment.bytes),
        );
        Ok(record)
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
        let grace_cutoff_ms = current_grace_cutoff_ms();
        let mut guard = write_unpoisoned(&self.inner);

        let (mut deleted_blobs, mut reclaimed_bytes) =
            reclaim_unreferenced_memory_blobs(&mut guard, grace_cutoff_ms);
        let mut total_bytes: u64 = guard.attachment_blobs.values().map(|b| b.byte_size).sum();

        let mut deleted_attachments = 0u64;
        if total_bytes > max_total_bytes {
            let mut candidates: Vec<(i64, i64, String, u64, String)> = Vec::new();
            for (sid, atts) in &guard.session_attachments {
                if running.contains(sid.as_str()) {
                    continue;
                }
                let (updated_at_ms, created_at_ms) = guard
                    .sessions
                    .get(sid)
                    .map_or((i64::MIN, i64::MIN), |s| (s.updated_at_ms, s.created_at_ms));
                for (msg_seq, sha256) in atts {
                    let is_protected = guard
                        .attachment_blobs
                        .get(sha256)
                        .and_then(|b| b.staged_at_ms)
                        .is_some_and(|ts| ts >= grace_cutoff_ms);
                    if is_protected {
                        continue;
                    }
                    candidates.push((
                        updated_at_ms,
                        created_at_ms,
                        sid.clone(),
                        *msg_seq,
                        sha256.clone(),
                    ));
                }
            }
            candidates.sort();

            for (_, _, sid, msg_seq, sha256) in candidates {
                if total_bytes <= max_total_bytes {
                    break;
                }
                let removed = guard
                    .session_attachments
                    .get_mut(&sid)
                    .is_some_and(|atts| atts.remove(&(msg_seq, sha256)));
                if removed {
                    deleted_attachments = deleted_attachments.saturating_add(1);
                    let (d, r) = reclaim_unreferenced_memory_blobs(&mut guard, grace_cutoff_ms);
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
