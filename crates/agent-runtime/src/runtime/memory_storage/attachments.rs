//! `InMemoryStorage` 图片附件内容寻址、原子落盘与 3 层清理实现（与 `SqliteStorage` 100% 对拍）。

use std::collections::HashSet;

use agent_core::{
    AttachmentCleanupReport, AttachmentContent, AttachmentMessageBuilder, AttachmentOrigin,
    CoreError, NewAttachment, SessionAttachmentRecord, StoredMessage,
    build_user_message_with_attachment_records, read_unpoisoned, validate_new_attachment,
    validate_new_attachments, write_unpoisoned,
};

use super::{InMemoryStorage, InMemoryStoreInner, validate_non_empty_id};

#[derive(Debug, Clone)]
pub(super) struct InMemoryAttachmentBlob {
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

/// 纯 Rust FIPS 180-4 SHA-256，保证 `InMemoryStorage` 零新增依赖且与 `sha2::Sha256` 逐字节一致。
fn sha256_hex(data: &[u8]) -> String {
    #[rustfmt::skip]
    const K: [u32; 64] = [
        0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1, 0x923f_82a4, 0xab1c_5ed5,
        0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe, 0x9bdc_06a7, 0xc19b_f174,
        0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f, 0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da,
        0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7, 0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967,
        0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc, 0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85,
        0xa2bf_e8a1, 0xa81a_664b, 0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070,
        0x19a4_c116, 0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
        0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208, 0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7, 0xc671_78f2,
    ];
    let mut state: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];
    let mut padded = Vec::with_capacity((data.len() + 9).div_ceil(64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&(data.len() as u64).wrapping_mul(8).to_be_bytes());

    let (blocks, _) = padded.as_chunks::<64>();
    for block in blocks {
        let mut w = [0u32; 64];
        let (words, _) = block.as_chunks::<4>();
        for (i, chunk) in words.iter().enumerate() {
            w[i] = u32::from_be_bytes(*chunk);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, delta) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(delta);
        }
    }

    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut hex = String::with_capacity(64);
    for word in state {
        for byte in word.to_be_bytes() {
            hex.push(char::from(HEX[usize::from(byte >> 4)]));
            hex.push(char::from(HEX[usize::from(byte & 0x0F)]));
        }
    }
    hex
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
        // 56 字节跨入第 2 分块（len % 64 == 56 时必须追加整块填充）
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }
}
