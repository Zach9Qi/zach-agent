//! Schema v12 图片附件内容寻址落盘、原子媒体写入与 3 层防膨胀清理（ADR-0030）。

use std::collections::{HashMap, HashSet};
use std::fmt::Display;
use std::fs::File;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

use agent_core::{
    AttachmentContent, AttachmentMessageBuilder, AttachmentOrigin, AttachmentStatus, CoreError,
    ImageFormat, NewAttachment, SessionAttachmentRecord, StoredMessage, ValidatedAttachment,
    build_user_message_with_attachment_records, ignore_cleanup_err, lock_unpoisoned,
    validate_new_attachment,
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

    fn blob_exists(&self, sha256: &str, ext: &str) -> Result<bool, CoreError> {
        match self {
            Self::Disk { dir } => match std::fs::metadata(dir.join(blob_filename(sha256, ext))) {
                Ok(meta) => Ok(meta.is_file()),
                Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
                Err(err) => Err(db_err("核验附件原件存在性", err)),
            },
            Self::Memory(map) => Ok(lock_unpoisoned(map).contains_key(sha256)),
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

    pub(crate) fn sweep_orphans(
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

pub(crate) fn db_err(op: &str, err: impl Display) -> CoreError {
    CoreError::Storage {
        message: format!("{op}失败: {err}"),
    }
}

pub(crate) fn blob_filename(sha256: &str, ext: &str) -> String {
    format!("{sha256}.{ext}")
}

pub(crate) fn ext_from_media_type(
    sha256: &str,
    media_type: &str,
) -> Result<&'static str, CoreError> {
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

fn verify_session_exists_in_tx(
    tx: &Transaction<'_>,
    session_id: &str,
    op: &str,
) -> Result<(), CoreError> {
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
            message: format!("{op}：会话 `{session_id}` 不存在"),
        });
    }
    Ok(())
}

fn origin_db_str(origin: AttachmentOrigin) -> &'static str {
    match origin {
        AttachmentOrigin::User => "user",
        AttachmentOrigin::Tool => "tool",
    }
}

fn insert_blob_and_attachment_in_tx(
    tx: &Transaction<'_>,
    rec: &SessionAttachmentRecord,
) -> Result<(), CoreError> {
    let byte_size = u64_to_i64("attachment.byte_size", rec.byte_size)?;
    let msg_seq_raw = u64_to_i64("attachment.message_seq", rec.message_seq)?;
    let seq_no_raw = rec.seq_no.map(i64::from);
    tx.execute(
        "INSERT OR IGNORE INTO attachment_blobs (sha256, media_type, byte_size, width, height, created_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            rec.sha256,
            rec.media_type,
            byte_size,
            i64::from(rec.width),
            i64::from(rec.height),
            rec.created_at_ms
        ],
    )
    .map_err(|e| db_err("写入 attachment_blobs", e))?;
    tx.execute(
        "INSERT INTO session_attachments (id, session_id, origin, seq_no, message_seq, sha256, filename, media_type, byte_size, width, height, created_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            rec.id,
            rec.session_id,
            origin_db_str(rec.origin),
            seq_no_raw,
            msg_seq_raw,
            rec.sha256,
            rec.filename,
            rec.media_type,
            byte_size,
            i64::from(rec.width),
            i64::from(rec.height),
            rec.created_at_ms
        ],
    )
    .map_err(|e| db_err("写入 session_attachments", e))?;
    Ok(())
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

    verify_session_exists_in_tx(&tx, session_id, "写入消息与附件失败")?;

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
            "SELECT attachment_seq_counter FROM sessions WHERE id = ?1",
            params![session_id],
            |r| r.get(0),
        )
        .map_err(|e| db_err("读取会话附件序号计数器", e))?;
    let base_seq_no = i64_to_u32("sessions.attachment_seq_counter", base_seq_no_raw)?;

    let (stored, records) = build_user_message_with_attachment_records(
        session_id,
        next_seq,
        base_seq_no,
        created_at_ms,
        &validated,
        &hashes,
        build_message,
    )?;
    let next_counter = records
        .last()
        .and_then(|rec| rec.seq_no)
        .unwrap_or(base_seq_no);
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

    let db_res = (|| -> Result<(), CoreError> {
        for rec in &records {
            insert_blob_and_attachment_in_tx(&tx, rec)?;
        }
        tx.execute(
            "INSERT INTO messages (id, session_id, seq, role, message_json, created_at_ms) VALUES (?1, ?2, ?3, 'user', ?4, ?5)",
            params![stored.id, stored.session_id, next_seq_raw, message_json, stored.created_at_ms],
        )
        .map_err(|e| db_err("写入用户消息", e))?;
        tx.execute(
            "UPDATE sessions SET updated_at_ms = MAX(updated_at_ms, ?1), attachment_seq_counter = MAX(attachment_seq_counter, ?2) WHERE id = ?3",
            params![stored.created_at_ms, i64::from(next_counter), stored.session_id],
        )
        .map_err(|e| db_err("更新会话 updated_at_ms 与附件计数", e))?;
        Ok(())
    })();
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

pub(crate) fn persist_tool_attachment_sync(
    conn: &mut Connection,
    blobs: &BlobStorage,
    session_id: &str,
    message_seq: u64,
    attachment: NewAttachment,
    created_at_ms: i64,
) -> Result<SessionAttachmentRecord, CoreError> {
    let validated = validate_new_attachment(&attachment)?;
    let sha256 = sha256_hex(&attachment.bytes);
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| db_err("开启工具图片外置事务", e))?;

    verify_session_exists_in_tx(&tx, session_id, "写入工具图片失败")?;

    let existing_ids: HashSet<String> = {
        let mut stmt = tx
            .prepare(
                "SELECT id FROM session_attachments WHERE session_id = ?1 AND origin = 'tool' AND message_seq = ?2",
            )
            .map_err(|e| db_err("查询同序号工具图片 ID", e))?;
        let rows = stmt
            .query_map(
                params![
                    session_id,
                    u64_to_i64("attachment.message_seq", message_seq)?
                ],
                |r| r.get::<_, String>(0),
            )
            .map_err(|e| db_err("映射同序号工具图片 ID", e))?;
        let mut set = HashSet::new();
        for row in rows {
            set.insert(row.map_err(|e| db_err("读取工具图片 ID", e))?);
        }
        set
    };
    let mut suffix = existing_ids.len();
    let attachment_id = loop {
        let candidate = format!("{session_id}:tool:{message_seq}:{suffix}");
        if !existing_ids.contains(&candidate) {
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

    let mut rollback = PendingBlobRollback::default();
    if let Err(err) = blobs.write_blob_if_missing(
        &record.sha256,
        validated.format.extension(),
        &attachment.bytes,
        &mut rollback,
    ) {
        rollback.rollback(blobs);
        return Err(err);
    }

    if let Err(err) = insert_blob_and_attachment_in_tx(&tx, &record) {
        rollback.rollback(blobs);
        return Err(err);
    }
    if let Err(err) = tx.commit() {
        rollback.rollback(blobs);
        return Err(db_err("提交工具图片外置事务", err));
    }
    Ok(record)
}

fn map_attachment_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionAttachmentRecord> {
    let to_err = |msg: &str| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Integer,
            Box::new(std::io::Error::new(std::io::ErrorKind::InvalidData, msg)),
        )
    };
    let origin_raw: String = row.get(2)?;
    let origin = match origin_raw.as_str() {
        "user" => AttachmentOrigin::User,
        "tool" => AttachmentOrigin::Tool,
        _ => return Err(to_err("origin 非法")),
    };
    let seq_no = row
        .get::<_, Option<i64>>(3)?
        .map(|val| u32::try_from(val).map_err(|_| to_err("seq_no 越界")))
        .transpose()?;
    Ok(SessionAttachmentRecord {
        id: row.get(0)?,
        session_id: row.get(1)?,
        origin,
        seq_no,
        message_seq: u64::try_from(row.get::<_, i64>(4)?)
            .map_err(|_| to_err("message_seq 越界"))?,
        sha256: row.get(5)?,
        filename: row.get(6)?,
        media_type: row.get(7)?,
        byte_size: u64::try_from(row.get::<_, i64>(8)?).map_err(|_| to_err("byte_size 越界"))?,
        width: u32::try_from(row.get::<_, i64>(9)?).map_err(|_| to_err("width 越界"))?,
        height: u32::try_from(row.get::<_, i64>(10)?).map_err(|_| to_err("height 越界"))?,
        created_at_ms: row.get(11)?,
    })
}

const ATTACHMENT_COLS: &str = "id, session_id, origin, seq_no, message_seq, sha256, filename, media_type, byte_size, width, height, created_at_ms";

pub(crate) fn list_session_attachments_sync(
    conn: &Connection,
    session_id: &str,
) -> Result<Vec<SessionAttachmentRecord>, CoreError> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {ATTACHMENT_COLS}
             FROM session_attachments
             WHERE session_id = ?1
             ORDER BY CASE origin WHEN 'user' THEN 0 ELSE 1 END ASC, COALESCE(seq_no, 0) ASC, message_seq ASC, created_at_ms ASC, id ASC"
        ))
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

fn query_attachment_record_and_ext(
    conn: &Connection,
    session_id: &str,
    attachment_id: &str,
) -> Result<Option<(SessionAttachmentRecord, Option<&'static str>)>, CoreError> {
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
    let blob_media: Option<String> = conn
        .query_row(
            "SELECT media_type FROM attachment_blobs WHERE sha256 = ?1",
            params![record.sha256],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| db_err("查询附件原件记录", e))?;
    let ext = blob_media
        .as_deref()
        .map(|mt| ext_from_media_type(&record.sha256, mt))
        .transpose()?;
    Ok(Some((record, ext)))
}

pub(crate) fn inspect_attachment_sync(
    conn: &Connection,
    blobs: &BlobStorage,
    session_id: &str,
    attachment_id: &str,
) -> Result<Option<AttachmentStatus>, CoreError> {
    let Some((record, ext)) = query_attachment_record_and_ext(conn, session_id, attachment_id)?
    else {
        return Ok(None);
    };
    let Some(ext) = ext else {
        return Ok(Some(AttachmentStatus::Missing { record }));
    };
    Ok(Some(if blobs.blob_exists(&record.sha256, ext)? {
        AttachmentStatus::Active { record }
    } else {
        AttachmentStatus::Missing { record }
    }))
}

pub(crate) fn load_attachment_sync(
    conn: &Connection,
    blobs: &BlobStorage,
    session_id: &str,
    attachment_id: &str,
) -> Result<Option<AttachmentContent>, CoreError> {
    let Some((record, ext)) = query_attachment_record_and_ext(conn, session_id, attachment_id)?
    else {
        return Ok(None);
    };
    let Some(ext) = ext else {
        return Ok(Some(AttachmentContent::Missing { record }));
    };
    Ok(Some(match blobs.read_blob(&record.sha256, ext)? {
        Some(bytes) => AttachmentContent::Active { record, bytes },
        None => AttachmentContent::Missing { record },
    }))
}
