//! Schema v13 附件两层防膨胀清理（级联/回退无引用回收、配额 LRU 与启动期孤儿/`.tmp` 清扫）。

use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

use agent_core::{AttachmentCleanupReport, CoreError, STAGED_ATTACHMENT_GRACE_MS};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use crate::attachments::{BlobStorage, ReclaimedBlob, blob_filename, db_err, ext_from_media_type};
use crate::snapshots::i64_to_u64;

pub(crate) fn current_grace_cutoff_ms() -> i64 {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    now_ms.saturating_sub(STAGED_ATTACHMENT_GRACE_MS)
}

pub(crate) fn reclaim_unreferenced_blobs_in_tx(
    tx: &Transaction<'_>,
    grace_cutoff_ms: i64,
) -> Result<Vec<ReclaimedBlob>, CoreError> {
    let mut stmt = tx
        .prepare(
            "SELECT sha256, media_type, byte_size FROM attachment_blobs
             WHERE NOT EXISTS (
                 SELECT 1 FROM session_attachments sa
                 WHERE sa.sha256 = attachment_blobs.sha256
             )
               AND (staged_at_ms IS NULL OR staged_at_ms < ?1)",
        )
        .map_err(|e| db_err("准备无引用附件查询", e))?;
    let rows = stmt
        .query_map(params![grace_cutoff_ms], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .map_err(|e| db_err("执行无引用附件查询", e))?;

    let mut reclaimed = Vec::new();
    for row in rows {
        let (sha256, media_type, size_raw) = row.map_err(|e| db_err("读取无引用附件行", e))?;
        let ext = ext_from_media_type(&sha256, &media_type)?;
        let byte_size = i64_to_u64("attachment_blobs.byte_size", size_raw)?;
        reclaimed.push(ReclaimedBlob {
            sha256,
            ext,
            byte_size,
        });
    }
    drop(stmt);

    if !reclaimed.is_empty() {
        tx.execute(
            "DELETE FROM attachment_blobs WHERE NOT EXISTS (
                 SELECT 1 FROM session_attachments sa
                 WHERE sa.sha256 = attachment_blobs.sha256
             )
               AND (staged_at_ms IS NULL OR staged_at_ms < ?1)",
            params![grace_cutoff_ms],
        )
        .map_err(|e| db_err("清理无引用 attachment_blobs", e))?;
    }
    Ok(reclaimed)
}

fn reclaim_blob_if_unreferenced_in_tx(
    tx: &Transaction<'_>,
    sha256: &str,
    grace_cutoff_ms: i64,
) -> Result<Option<ReclaimedBlob>, CoreError> {
    let remaining_refs: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM session_attachments WHERE sha256 = ?1",
            params![sha256],
            |r| r.get(0),
        )
        .map_err(|e| db_err("查询附件引用计数", e))?;
    if remaining_refs > 0 {
        return Ok(None);
    }
    let blob: Option<(String, i64, Option<i64>)> = tx
        .query_row(
            "SELECT media_type, byte_size, staged_at_ms FROM attachment_blobs WHERE sha256 = ?1",
            params![sha256],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| db_err("查询待回收 blob", e))?;
    let Some((media_type, size_raw, staged_at_ms)) = blob else {
        return Ok(None);
    };
    if staged_at_ms.is_some_and(|ts| ts >= grace_cutoff_ms) {
        return Ok(None);
    }
    tx.execute(
        "DELETE FROM attachment_blobs WHERE sha256 = ?1",
        params![sha256],
    )
    .map_err(|e| db_err("删除零引用 blob", e))?;
    let ext = ext_from_media_type(sha256, &media_type)?;
    let byte_size = i64_to_u64("attachment_blobs.byte_size", size_raw)?;
    Ok(Some(ReclaimedBlob {
        sha256: sha256.to_owned(),
        ext,
        byte_size,
    }))
}

pub(crate) fn cleanup_attachments_sync(
    conn: &mut Connection,
    blobs: &BlobStorage,
    max_total_bytes: u64,
    running_session_ids: &[String],
) -> Result<AttachmentCleanupReport, CoreError> {
    let running: HashSet<&str> = running_session_ids.iter().map(String::as_str).collect();
    let grace_cutoff_ms = current_grace_cutoff_ms();
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| db_err("开启附件清理事务", e))?;

    let mut reclaimed = reclaim_unreferenced_blobs_in_tx(&tx, grace_cutoff_ms)?;
    let total_raw: i64 = tx
        .query_row(
            "SELECT COALESCE(SUM(byte_size), 0) FROM attachment_blobs",
            [],
            |r| r.get(0),
        )
        .map_err(|e| db_err("统计活跃附件总大小", e))?;
    let mut total_bytes = i64_to_u64("SUM(attachment_blobs.byte_size)", total_raw)?;

    let mut deleted_attachments = 0u64;
    if total_bytes > max_total_bytes {
        let candidates: Vec<(String, i64, String)> = {
            let mut stmt = tx
                .prepare(
                    "SELECT sa.session_id, sa.message_seq, sa.sha256
                     FROM session_attachments sa
                     JOIN sessions s ON s.id = sa.session_id
                     JOIN attachment_blobs ab ON ab.sha256 = sa.sha256
                     WHERE ab.staged_at_ms IS NULL OR ab.staged_at_ms < ?1
                     ORDER BY
                         s.updated_at_ms ASC,
                         s.created_at_ms ASC,
                         sa.session_id ASC,
                         sa.message_seq ASC,
                         sa.sha256 ASC",
                )
                .map_err(|e| db_err("准备 LRU 待淘汰附件查询", e))?;
            let rows = stmt
                .query_map(params![grace_cutoff_ms], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })
                .map_err(|e| db_err("执行 LRU 待淘汰附件查询", e))?;
            let mut list = Vec::new();
            for row in rows {
                let (sid, msg_seq, sha256) = row.map_err(|e| db_err("读取待淘汰附件行", e))?;
                if !running.contains(sid.as_str()) {
                    list.push((sid, msg_seq, sha256));
                }
            }
            list
        };

        for (sid, msg_seq, sha256) in candidates {
            if total_bytes <= max_total_bytes {
                break;
            }
            let affected = tx
                .execute(
                    "DELETE FROM session_attachments WHERE session_id = ?1 AND message_seq = ?2 AND sha256 = ?3",
                    params![sid, msg_seq, sha256],
                )
                .map_err(|e| db_err("LRU 删除附件引用", e))?;
            if affected > 0 {
                deleted_attachments = deleted_attachments.saturating_add(1);
                if let Some(item) =
                    reclaim_blob_if_unreferenced_in_tx(&tx, &sha256, grace_cutoff_ms)?
                {
                    total_bytes = total_bytes.saturating_sub(item.byte_size);
                    reclaimed.push(item);
                }
            }
        }
    }

    let (active_filenames, active_sha256s) = collect_active_blobs_in_tx(&tx)?;
    tx.commit().map_err(|e| db_err("提交附件清理事务", e))?;

    let deleted_blobs = u64::try_from(reclaimed.len()).unwrap_or(u64::MAX);
    let reclaimed_bytes = reclaimed.iter().map(|b| b.byte_size).sum();
    blobs.remove_blobs(&reclaimed);
    let deleted_orphan_files = blobs.sweep_orphans(&active_filenames, &active_sha256s)?;

    Ok(AttachmentCleanupReport {
        deleted_attachments,
        deleted_blobs,
        reclaimed_bytes,
        deleted_orphan_files,
    })
}

fn collect_active_blobs_in_tx(
    tx: &Transaction<'_>,
) -> Result<(HashSet<String>, HashSet<String>), CoreError> {
    let mut stmt = tx
        .prepare("SELECT sha256, media_type FROM attachment_blobs")
        .map_err(|e| db_err("查询剩余活跃附件", e))?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| db_err("映射剩余活跃附件", e))?;
    let mut names = HashSet::new();
    let mut hashes = HashSet::new();
    for row in rows {
        let (sha256, media_type) = row.map_err(|e| db_err("读取剩余活跃附件行", e))?;
        let ext = ext_from_media_type(&sha256, &media_type)?;
        names.insert(blob_filename(&sha256, ext));
        hashes.insert(sha256);
    }
    Ok((names, hashes))
}
