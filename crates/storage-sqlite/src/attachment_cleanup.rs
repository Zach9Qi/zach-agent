//! Schema v12 附件三级防膨胀清理（级联/回退无引用回收、配额 LRU 与启动期 Mark-and-Sweep 孤儿清扫）。

use std::collections::HashSet;

use agent_core::{AttachmentCleanupReport, CoreError};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use crate::attachments::{BlobStorage, ReclaimedBlob, blob_filename, db_err, ext_from_media_type};
use crate::snapshots::i64_to_u64;

pub(crate) fn reclaim_unreferenced_blobs_in_tx(
    tx: &Transaction<'_>,
) -> Result<Vec<ReclaimedBlob>, CoreError> {
    let mut stmt = tx
        .prepare(
            "SELECT sha256, media_type, byte_size FROM attachment_blobs
             WHERE NOT EXISTS (
                 SELECT 1 FROM session_attachments sa
                 WHERE sa.sha256 = attachment_blobs.sha256
             )",
        )
        .map_err(|e| db_err("准备无引用附件查询", e))?;
    let rows = stmt
        .query_map([], |r| {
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
             )",
            [],
        )
        .map_err(|e| db_err("清理无引用 attachment_blobs", e))?;
    }
    Ok(reclaimed)
}

fn reclaim_blob_if_unreferenced_in_tx(
    tx: &Transaction<'_>,
    sha256: &str,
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
    let blob: Option<(String, i64)> = tx
        .query_row(
            "SELECT media_type, byte_size FROM attachment_blobs WHERE sha256 = ?1",
            params![sha256],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| db_err("查询待回收 blob", e))?;
    let Some((media_type, size_raw)) = blob else {
        return Ok(None);
    };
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
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| db_err("开启附件清理事务", e))?;

    let mut reclaimed = reclaim_unreferenced_blobs_in_tx(&tx)?;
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
        let candidates: Vec<(String, String)> = {
            let mut stmt = tx
                .prepare(
                    "SELECT sa.id, sa.session_id, sa.sha256
                     FROM session_attachments sa
                     JOIN sessions s ON s.id = sa.session_id
                     ORDER BY
                         s.updated_at_ms ASC,
                         CASE sa.origin WHEN 'tool' THEN 0 ELSE 1 END ASC,
                         sa.created_at_ms ASC,
                         sa.message_seq ASC,
                         COALESCE(sa.seq_no, 0) ASC,
                         sa.id ASC",
                )
                .map_err(|e| db_err("准备 LRU 待淘汰附件查询", e))?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })
                .map_err(|e| db_err("执行 LRU 待淘汰附件查询", e))?;
            let mut list = Vec::new();
            for row in rows {
                let (att_id, sid, sha256) = row.map_err(|e| db_err("读取待淘汰附件行", e))?;
                if !running.contains(sid.as_str()) {
                    list.push((att_id, sha256));
                }
            }
            list
        };

        for (att_id, sha256) in candidates {
            if total_bytes <= max_total_bytes {
                break;
            }
            let affected = tx
                .execute(
                    "DELETE FROM session_attachments WHERE id = ?1",
                    params![att_id],
                )
                .map_err(|e| db_err("LRU 删除附件引用", e))?;
            if affected > 0 {
                deleted_attachments = deleted_attachments.saturating_add(1);
                if let Some(item) = reclaim_blob_if_unreferenced_in_tx(&tx, &sha256)? {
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
