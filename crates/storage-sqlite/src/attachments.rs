//! Schema v11 图片附件内容寻址落盘、原子用户消息写入与 4 重防膨胀清理（ADR-0030）。

use std::collections::{HashMap, HashSet};
use std::fmt::Display;
use std::fs::File;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

use agent_core::{
    AttachmentCleanupReport, AttachmentContent, AttachmentMessageBuilder, CoreError, ImageFormat,
    NewAttachment, SessionAttachmentRecord, StoredMessage, ValidatedAttachment,
    build_user_message_with_attachment_records, ignore_cleanup_err, lock_unpoisoned,
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use sha2::{Digest, Sha256};

use crate::snapshots::{i64_to_u32, i64_to_u64, u64_to_i64};

static TMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone)]
pub(crate) enum BlobStorage {
    Disk { dir: PathBuf },
    Memory(Arc<StdMutex<HashMap<String, Vec<u8>>>>),
}

impl BlobStorage {
    pub(crate) fn for_db_path(db_path: &Path) -> Self {
        let base = db_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        Self::Disk {
            dir: base.join("attachments"),
        }
    }

    pub(crate) fn in_memory() -> Self {
        Self::Memory(Arc::new(StdMutex::new(HashMap::new())))
    }

    fn write_blob_if_missing(
        &self,
        sha256: &str,
        ext: &str,
        bytes: &[u8],
        rollback: &mut PendingBlobRollback,
    ) -> Result<(), CoreError> {
        match self {
            Self::Disk { dir } => {
                std::fs::create_dir_all(dir).map_err(|e| db_err("创建附件目录", e))?;
                let target = dir.join(blob_filename(sha256, ext));
                if target.is_file() {
                    return Ok(());
                }
                let seq = TMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
                let tmp = dir.join(format!("{sha256}.{ext}.{}.{seq}.tmp", std::process::id()));
                let write_res = (|| -> std::io::Result<()> {
                    let mut f = File::create(&tmp)?;
                    f.write_all(bytes)?;
                    f.sync_all()
                })();
                if let Err(err) = write_res {
                    ignore_cleanup_err(std::fs::remove_file(&tmp));
                    return Err(db_err("写入临时附件文件", err));
                }
                if let Err(err) = std::fs::rename(&tmp, &target) {
                    ignore_cleanup_err(std::fs::remove_file(&tmp));
                    return Err(db_err("原子重命名附件", err));
                }
                rollback.disk_paths.push(target);
                Ok(())
            }
            Self::Memory(map) => {
                let mut guard = lock_unpoisoned(map);
                if !guard.contains_key(sha256) {
                    guard.insert(sha256.to_owned(), bytes.to_vec());
                    rollback.memory_keys.push(sha256.to_owned());
                }
                Ok(())
            }
        }
    }

    fn read_blob(&self, sha256: &str, ext: &str) -> Result<Option<Vec<u8>>, CoreError> {
        match self {
            Self::Disk { dir } => match std::fs::read(dir.join(blob_filename(sha256, ext))) {
                Ok(bytes) => Ok(Some(bytes)),
                Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
                Err(err) => Err(db_err("读取附件原件", err)),
            },
            Self::Memory(map) => Ok(lock_unpoisoned(map).get(sha256).cloned()),
        }
    }

    pub(crate) fn remove_blobs(&self, blobs: &[ReclaimedBlob]) {
        match self {
            Self::Disk { dir } => {
                for blob in blobs {
                    ignore_cleanup_err(std::fs::remove_file(
                        dir.join(blob_filename(&blob.sha256, blob.ext)),
                    ));
                }
            }
            Self::Memory(map) => {
                let mut guard = lock_unpoisoned(map);
                for blob in blobs {
                    guard.remove(&blob.sha256);
                }
            }
        }
    }

    fn sweep_orphans(
        &self,
        active_filenames: &HashSet<String>,
        active_sha256s: &HashSet<String>,
    ) -> Result<u64, CoreError> {
        match self {
            Self::Disk { dir } if !dir.is_dir() => Ok(0),
            Self::Disk { dir } => {
                let mut deleted = 0u64;
                for entry_res in std::fs::read_dir(dir).map_err(|e| db_err("扫描附件目录", e))?
                {
                    let entry = entry_res.map_err(|e| db_err("读取附件目录项", e))?;
                    if !entry
                        .file_type()
                        .map_err(|e| db_err("读取文件类型", e))?
                        .is_file()
                    {
                        continue;
                    }
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name.ends_with(".tmp") || !active_filenames.contains(&name) {
                        match std::fs::remove_file(entry.path()) {
                            Ok(()) => deleted = deleted.saturating_add(1),
                            Err(err) if err.kind() == ErrorKind::NotFound => {}
                            Err(err) => return Err(db_err("清理孤儿附件", err)),
                        }
                    }
                }
                Ok(deleted)
            }
            Self::Memory(map) => {
                let mut guard = lock_unpoisoned(map);
                let before = guard.len();
                guard.retain(|sha256, _| active_sha256s.contains(sha256));
                Ok(u64::try_from(before.saturating_sub(guard.len())).unwrap_or(u64::MAX))
            }
        }
    }
}

#[derive(Default)]
struct PendingBlobRollback {
    disk_paths: Vec<PathBuf>,
    memory_keys: Vec<String>,
}

impl PendingBlobRollback {
    fn rollback(self, blobs: &BlobStorage) {
        match blobs {
            BlobStorage::Disk { .. } => {
                for path in self.disk_paths {
                    ignore_cleanup_err(std::fs::remove_file(path));
                }
            }
            BlobStorage::Memory(map) => {
                let mut guard = lock_unpoisoned(map);
                for key in self.memory_keys {
                    guard.remove(&key);
                }
            }
        }
    }
}

pub(crate) struct ReclaimedBlob {
    pub(crate) sha256: String,
    pub(crate) ext: &'static str,
    pub(crate) byte_size: u64,
}

fn db_err(op: &str, err: impl Display) -> CoreError {
    CoreError::Storage {
        message: format!("{op}失败: {err}"),
    }
}

fn blob_filename(sha256: &str, ext: &str) -> String {
    format!("{sha256}.{ext}")
}

fn ext_from_media_type(sha256: &str, media_type: &str) -> Result<&'static str, CoreError> {
    ImageFormat::from_media_type(media_type)
        .map(ImageFormat::extension)
        .ok_or_else(|| CoreError::Storage {
            message: format!("attachment_blobs `{sha256}` 的 media_type 非法: `{media_type}`"),
        })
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

pub(crate) fn reclaim_unreferenced_blobs_in_tx(
    tx: &Transaction<'_>,
) -> Result<Vec<ReclaimedBlob>, CoreError> {
    let mut stmt = tx
        .prepare(
            "SELECT sha256, media_type, byte_size FROM attachment_blobs
             WHERE NOT EXISTS (
                 SELECT 1 FROM session_attachments sa
                 WHERE sa.sha256 = attachment_blobs.sha256 AND sa.expired_at_ms IS NULL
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
                 WHERE sa.sha256 = attachment_blobs.sha256 AND sa.expired_at_ms IS NULL
             )",
            [],
        )
        .map_err(|e| db_err("清理无引用 attachment_blobs", e))?;
    }
    Ok(reclaimed)
}

pub(crate) fn persist_user_message_with_attachments_sync(
    conn: &mut Connection,
    blobs: &BlobStorage,
    session_id: &str,
    attachments: Vec<NewAttachment>,
    validated: Vec<ValidatedAttachment>,
    created_at_ms: i64,
    build_message: AttachmentMessageBuilder,
) -> Result<(StoredMessage, Vec<SessionAttachmentRecord>), CoreError> {
    let hashes: Vec<String> = attachments.iter().map(|a| sha256_hex(&a.bytes)).collect();
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| db_err("开启附件原子落盘事务", e))?;

    let exists: Option<String> = tx
        .query_row(
            "SELECT id FROM sessions WHERE id = ?1",
            params![session_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| db_err("核验会话", e))?;
    if exists.is_none() {
        return Err(CoreError::Storage {
            message: format!("写入消息与附件失败：会话 `{session_id}` 不存在"),
        });
    }

    let next_seq_raw: i64 = tx
        .query_row(
            "SELECT COALESCE(MAX(seq) + 1, 0) FROM messages WHERE session_id = ?1",
            params![session_id],
            |r| r.get(0),
        )
        .map_err(|e| db_err("计算 next_seq", e))?;
    let next_seq = i64_to_u64("messages.seq", next_seq_raw)?;
    let base_seq_no_raw: i64 = tx
        .query_row(
            "SELECT COALESCE(MAX(seq_no), 0) FROM session_attachments WHERE session_id = ?1",
            params![session_id],
            |r| r.get(0),
        )
        .map_err(|e| db_err("计算最大附件序号", e))?;
    let base_seq_no = i64_to_u32("session_attachments.seq_no", base_seq_no_raw)?;

    let (stored, records) = build_user_message_with_attachment_records(
        session_id,
        next_seq,
        base_seq_no,
        created_at_ms,
        &validated,
        &hashes,
        build_message,
    )?;
    let message_json =
        serde_json::to_string(&stored.message).map_err(|e| db_err("序列化用户消息 IR", e))?;

    let mut rollback = PendingBlobRollback::default();
    for ((att, valid), rec) in attachments.iter().zip(validated.iter()).zip(records.iter()) {
        if let Err(err) = blobs.write_blob_if_missing(
            &rec.sha256,
            valid.format.extension(),
            &att.bytes,
            &mut rollback,
        ) {
            rollback.rollback(blobs);
            return Err(err);
        }
    }

    let db_res =
        write_message_and_attachments_in_tx(&tx, &stored, next_seq_raw, &message_json, &records);
    if let Err(err) = db_res {
        rollback.rollback(blobs);
        return Err(err);
    }
    if let Err(err) = tx.commit() {
        rollback.rollback(blobs);
        return Err(db_err("提交附件原子落盘事务", err));
    }
    Ok((stored, records))
}

fn write_message_and_attachments_in_tx(
    tx: &Transaction<'_>,
    stored: &StoredMessage,
    next_seq_raw: i64,
    message_json: &str,
    records: &[SessionAttachmentRecord],
) -> Result<(), CoreError> {
    let mut blob_stmt = tx
        .prepare("INSERT OR IGNORE INTO attachment_blobs (sha256, media_type, byte_size, width, height, created_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)")
        .map_err(|e| db_err("准备 attachment_blobs 插入", e))?;
    let mut att_stmt = tx
        .prepare("INSERT INTO session_attachments (id, session_id, seq_no, message_seq, sha256, filename, media_type, byte_size, width, height, created_at_ms, expired_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, NULL)")
        .map_err(|e| db_err("准备 session_attachments 插入", e))?;
    for rec in records {
        let byte_size = u64_to_i64("attachment.byte_size", rec.byte_size)?;
        blob_stmt
            .execute(params![
                rec.sha256,
                rec.media_type,
                byte_size,
                i64::from(rec.width),
                i64::from(rec.height),
                rec.created_at_ms
            ])
            .map_err(|e| db_err("写入 attachment_blobs", e))?;
        att_stmt
            .execute(params![
                rec.id,
                rec.session_id,
                i64::from(rec.seq_no),
                next_seq_raw,
                rec.sha256,
                rec.filename,
                rec.media_type,
                byte_size,
                i64::from(rec.width),
                i64::from(rec.height),
                rec.created_at_ms
            ])
            .map_err(|e| db_err("写入 session_attachments", e))?;
    }
    drop(blob_stmt);
    drop(att_stmt);
    tx.execute(
        "INSERT INTO messages (id, session_id, seq, role, message_json, created_at_ms) VALUES (?1, ?2, ?3, 'user', ?4, ?5)",
        params![stored.id, stored.session_id, next_seq_raw, message_json, stored.created_at_ms],
    )
    .map_err(|e| db_err("写入用户消息", e))?;
    tx.execute(
        "UPDATE sessions SET updated_at_ms = MAX(updated_at_ms, ?1) WHERE id = ?2",
        params![stored.created_at_ms, stored.session_id],
    )
    .map_err(|e| db_err("更新会话 updated_at_ms", e))?;
    Ok(())
}

fn map_attachment_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionAttachmentRecord> {
    let to_err = |msg: &str| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Integer,
            Box::new(std::io::Error::new(std::io::ErrorKind::InvalidData, msg)),
        )
    };
    Ok(SessionAttachmentRecord {
        id: row.get(0)?,
        session_id: row.get(1)?,
        seq_no: u32::try_from(row.get::<_, i64>(2)?).map_err(|_| to_err("seq_no 越界"))?,
        message_seq: u64::try_from(row.get::<_, i64>(3)?)
            .map_err(|_| to_err("message_seq 越界"))?,
        sha256: row.get(4)?,
        filename: row.get(5)?,
        media_type: row.get(6)?,
        byte_size: u64::try_from(row.get::<_, i64>(7)?).map_err(|_| to_err("byte_size 越界"))?,
        width: u32::try_from(row.get::<_, i64>(8)?).map_err(|_| to_err("width 越界"))?,
        height: u32::try_from(row.get::<_, i64>(9)?).map_err(|_| to_err("height 越界"))?,
        created_at_ms: row.get(10)?,
        expired_at_ms: row.get(11)?,
    })
}

const ATTACHMENT_COLS: &str = "id, session_id, seq_no, message_seq, sha256, filename, media_type, byte_size, width, height, created_at_ms, expired_at_ms";

pub(crate) fn list_session_attachments_sync(
    conn: &Connection,
    session_id: &str,
) -> Result<Vec<SessionAttachmentRecord>, CoreError> {
    let mut stmt = conn
        .prepare(&format!("SELECT {ATTACHMENT_COLS} FROM session_attachments WHERE session_id = ?1 ORDER BY seq_no ASC"))
        .map_err(|e| db_err("准备会话附件查询", e))?;
    let rows = stmt
        .query_map(params![session_id], map_attachment_row)
        .map_err(|e| db_err("执行会话附件查询", e))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| db_err("读取会话附件行", e))?);
    }
    Ok(out)
}

pub(crate) fn load_attachment_sync(
    conn: &Connection,
    blobs: &BlobStorage,
    session_id: &str,
    attachment_id: &str,
) -> Result<Option<AttachmentContent>, CoreError> {
    let record = conn
        .query_row(
            &format!("SELECT {ATTACHMENT_COLS} FROM session_attachments WHERE id = ?1 AND session_id = ?2"),
            params![attachment_id, session_id],
            map_attachment_row,
        )
        .optional()
        .map_err(|e| db_err("查询附件", e))?;
    let Some(record) = record else {
        return Ok(None);
    };
    if record.expired_at_ms.is_some() {
        return Ok(Some(AttachmentContent::Expired { record }));
    }
    let blob_media: Option<String> = conn
        .query_row(
            "SELECT media_type FROM attachment_blobs WHERE sha256 = ?1",
            params![record.sha256],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| db_err("查询附件原件记录", e))?;
    let Some(media_type) = blob_media else {
        return Ok(Some(AttachmentContent::Missing { record }));
    };
    let ext = ext_from_media_type(&record.sha256, &media_type)?;
    Ok(Some(match blobs.read_blob(&record.sha256, ext)? {
        Some(bytes) => AttachmentContent::Active { record, bytes },
        None => AttachmentContent::Missing { record },
    }))
}

fn expire_session_attachments_in_tx(
    tx: &Transaction<'_>,
    sid: &str,
    now_ms: i64,
) -> Result<u64, CoreError> {
    let changed = tx
        .execute(
            "UPDATE session_attachments SET expired_at_ms = ?1 WHERE session_id = ?2 AND expired_at_ms IS NULL",
            params![now_ms, sid],
        )
        .map_err(|e| db_err("写附件过期墓碑", e))?;
    Ok(u64::try_from(changed).unwrap_or(0))
}

pub(crate) fn cleanup_attachments_sync(
    conn: &mut Connection,
    blobs: &BlobStorage,
    retention_days: u32,
    max_total_bytes: u64,
    running_session_ids: &[String],
    now_ms: i64,
) -> Result<AttachmentCleanupReport, CoreError> {
    let running: HashSet<&str> = running_session_ids.iter().map(String::as_str).collect();
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| db_err("开启附件清理事务", e))?;

    let candidates: Vec<(String, i64)> = {
        let mut stmt = tx
            .prepare(
                "SELECT s.id, s.updated_at_ms FROM sessions s
                 WHERE EXISTS (SELECT 1 FROM session_attachments sa WHERE sa.session_id = s.id AND sa.expired_at_ms IS NULL)
                 ORDER BY s.updated_at_ms ASC, s.created_at_ms ASC, s.id ASC",
            )
            .map_err(|e| db_err("准备待清理会话查询", e))?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .map_err(|e| db_err("执行待清理会话查询", e))?;
        let mut list = Vec::new();
        for row in rows {
            let pair = row.map_err(|e| db_err("读取待清理会话", e))?;
            if !running.contains(pair.0.as_str()) {
                list.push(pair);
            }
        }
        list
    };

    let mut expired_attachments = 0u64;
    let mut evicted_sessions = HashSet::new();
    if retention_days > 0 {
        let ttl_ms = i128::from(retention_days) * 86_400_000_i128;
        for (sid, updated_at_ms) in &candidates {
            if i128::from(now_ms) - i128::from(*updated_at_ms) > ttl_ms {
                expired_attachments = expired_attachments
                    .saturating_add(expire_session_attachments_in_tx(&tx, sid, now_ms)?);
                evicted_sessions.insert(sid.as_str());
            }
        }
    }

    let mut reclaimed = reclaim_unreferenced_blobs_in_tx(&tx)?;
    let total_raw: i64 = tx
        .query_row(
            "SELECT COALESCE(SUM(byte_size), 0) FROM attachment_blobs",
            [],
            |r| r.get(0),
        )
        .map_err(|e| db_err("统计活跃附件总大小", e))?;
    let mut total_bytes = i64_to_u64("SUM(attachment_blobs.byte_size)", total_raw)?;

    for (sid, _) in &candidates {
        if total_bytes <= max_total_bytes {
            break;
        }
        if evicted_sessions.contains(sid.as_str()) {
            continue;
        }
        expired_attachments =
            expired_attachments.saturating_add(expire_session_attachments_in_tx(&tx, sid, now_ms)?);
        let newly_reclaimed = reclaim_unreferenced_blobs_in_tx(&tx)?;
        for item in &newly_reclaimed {
            total_bytes = total_bytes.saturating_sub(item.byte_size);
        }
        reclaimed.extend(newly_reclaimed);
    }

    let (active_filenames, active_sha256s) = collect_active_blobs_in_tx(&tx)?;
    tx.commit().map_err(|e| db_err("提交附件清理事务", e))?;

    let deleted_blobs = u64::try_from(reclaimed.len()).unwrap_or(u64::MAX);
    let reclaimed_bytes = reclaimed.iter().map(|b| b.byte_size).sum();
    blobs.remove_blobs(&reclaimed);
    let deleted_orphan_files = blobs.sweep_orphans(&active_filenames, &active_sha256s)?;

    Ok(AttachmentCleanupReport {
        expired_attachments,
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
