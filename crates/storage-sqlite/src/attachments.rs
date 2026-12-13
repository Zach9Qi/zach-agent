//! Schema v13 图片附件内容寻址落盘、原子媒体写入与两层防膨胀清理（ADR-0031）。

use std::collections::{HashMap, HashSet};
use std::fmt::Display;
use std::fs::File;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

use agent_core::{
    AttachmentBlob, AttachmentMessageBuilder, CoreError, ImageFormat, MAX_TOTAL_ATTACHMENT_BYTES,
    NewAttachment, SessionAttachmentRecord, StoredMessage, UserAttachmentInput,
    ValidatedAttachment, build_user_message_with_attachment_records, ignore_cleanup_err,
    is_valid_sha256_hex, lock_unpoisoned, validate_new_tool_attachment,
    validate_new_user_attachment, validate_user_attachment_inputs,
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use sha2::{Digest, Sha256};

use crate::snapshots::{i64_to_u64, u64_to_i64};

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
                match std::fs::symlink_metadata(&target) {
                    Ok(meta) if meta.is_file() => return Ok(()),
                    Ok(_) => {
                        return Err(CoreError::Storage {
                            message: format!(
                                "写入附件原件失败：目标路径 `{}` 不是常规文件",
                                target.display()
                            ),
                        });
                    }
                    Err(err) if err.kind() == ErrorKind::NotFound => {}
                    Err(err) => return Err(db_err("检查附件目标路径", err)),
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

    fn blob_exists(&self, sha256: &str, ext: &str) -> Result<bool, CoreError> {
        match self {
            Self::Disk { dir } => {
                match std::fs::symlink_metadata(dir.join(blob_filename(sha256, ext))) {
                    Ok(meta) => Ok(meta.is_file()),
                    Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
                    Err(err) => Err(db_err("检查附件原件存在性", err)),
                }
            }
            Self::Memory(map) => Ok(lock_unpoisoned(map).contains_key(sha256)),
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

fn insert_blob_and_attachment_in_tx(
    tx: &Transaction<'_>,
    session_id: &str,
    message_seq: u64,
    rec: &SessionAttachmentRecord,
) -> Result<(), CoreError> {
    let byte_size = u64_to_i64("attachment.byte_size", rec.byte_size)?;
    let msg_seq_raw = u64_to_i64("attachment.message_seq", message_seq)?;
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
        "INSERT OR IGNORE INTO session_attachments (session_id, message_seq, sha256) VALUES (?1, ?2, ?3)",
        params![session_id, msg_seq_raw, rec.sha256],
    )
    .map_err(|e| db_err("写入 session_attachments", e))?;
    Ok(())
}

fn load_blob_meta_in_tx(
    tx: &Transaction<'_>,
    sha256: &str,
) -> Result<Option<ValidatedAttachment>, CoreError> {
    let row: Option<(String, i64, i64, i64)> = tx
        .query_row(
            "SELECT media_type, byte_size, width, height FROM attachment_blobs WHERE sha256 = ?1",
            params![sha256],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(|e| db_err("查询预暂存 attachment_blobs", e))?;
    let Some((media_type, byte_size_raw, width_raw, height_raw)) = row else {
        return Ok(None);
    };
    let format = ImageFormat::from_media_type(&media_type).ok_or_else(|| CoreError::Storage {
        message: format!("attachment_blobs `{sha256}` 的 media_type 非法: `{media_type}`"),
    })?;
    let byte_size = i64_to_u64("attachment_blobs.byte_size", byte_size_raw)?;
    let width = u32::try_from(width_raw).map_err(|err| CoreError::Storage {
        message: format!("attachment_blobs `{sha256}` 的 width 越界: {err}"),
    })?;
    let height = u32::try_from(height_raw).map_err(|err| CoreError::Storage {
        message: format!("attachment_blobs `{sha256}` 的 height 越界: {err}"),
    })?;
    Ok(Some(ValidatedAttachment {
        format,
        media_type,
        byte_size,
        width,
        height,
    }))
}

pub(crate) fn stage_attachment_blob_sync(
    conn: &mut Connection,
    blobs: &BlobStorage,
    attachment: NewAttachment,
    staged_at_ms: i64,
) -> Result<SessionAttachmentRecord, CoreError> {
    let validated = validate_new_user_attachment(&attachment)?;
    let sha256 = sha256_hex(&attachment.bytes);
    let byte_size = u64_to_i64("attachment.byte_size", validated.byte_size)?;

    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|err| db_err("开启附件预暂存事务", err))?;

    let mut rollback = PendingBlobRollback::default();
    if let Err(err) = blobs.write_blob_if_missing(
        &sha256,
        validated.format.extension(),
        &attachment.bytes,
        &mut rollback,
    ) {
        rollback.rollback(blobs);
        return Err(err);
    }

    let db_res = (|| -> Result<SessionAttachmentRecord, CoreError> {
        tx.execute(
            "INSERT INTO attachment_blobs (sha256, media_type, byte_size, width, height, created_at_ms, staged_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(sha256) DO UPDATE SET
                 staged_at_ms = MAX(COALESCE(staged_at_ms, 0), excluded.staged_at_ms)",
            params![
                sha256,
                validated.media_type,
                byte_size,
                i64::from(validated.width),
                i64::from(validated.height),
                staged_at_ms,
                staged_at_ms,
            ],
        )
        .map_err(|e| db_err("写入预暂存 attachment_blobs", e))?;
        let created_at_ms: i64 = tx
            .query_row(
                "SELECT created_at_ms FROM attachment_blobs WHERE sha256 = ?1",
                params![sha256],
                |r| r.get(0),
            )
            .map_err(|e| db_err("读取预暂存 attachment_blobs created_at_ms", e))?;
        Ok(SessionAttachmentRecord {
            sha256,
            media_type: validated.media_type,
            byte_size: validated.byte_size,
            width: validated.width,
            height: validated.height,
            created_at_ms,
        })
    })();

    let record = match db_res {
        Ok(rec) => rec,
        Err(err) => {
            rollback.rollback(blobs);
            return Err(err);
        }
    };
    if let Err(err) = tx.commit() {
        rollback.rollback(blobs);
        return Err(db_err("提交附件预暂存事务", err));
    }
    Ok(record)
}

pub(crate) fn persist_user_message_with_attachments_sync(
    conn: &mut Connection,
    blobs: &BlobStorage,
    session_id: &str,
    attachments: Vec<UserAttachmentInput>,
    created_at_ms: i64,
    build_message: AttachmentMessageBuilder,
) -> Result<(StoredMessage, Vec<SessionAttachmentRecord>), CoreError> {
    let prevalidated = validate_user_attachment_inputs(&attachments)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| db_err("开启附件原子落盘事务", e))?;

    verify_session_exists_in_tx(&tx, session_id, "写入消息与附件失败")?;

    let mut validated = Vec::with_capacity(attachments.len());
    let mut hashes = Vec::with_capacity(attachments.len());
    let mut inline_blobs: Vec<Option<Vec<u8>>> = Vec::with_capacity(attachments.len());
    let mut total_bytes = 0u64;

    for (item, maybe_valid) in attachments.into_iter().zip(prevalidated) {
        match (item, maybe_valid) {
            (UserAttachmentInput::BlobRef { sha256 }, None) => {
                let meta =
                    load_blob_meta_in_tx(&tx, &sha256)?.ok_or_else(|| CoreError::InvalidInput {
                        message: format!("引用的预暂存图片 `{sha256}` 不存在，请重新选择图片"),
                    })?;
                if !blobs.blob_exists(&sha256, meta.format.extension())? {
                    return Err(CoreError::InvalidInput {
                        message: format!("引用的预暂存图片 `{sha256}` 原件缺失，请重新选择图片"),
                    });
                }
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

    let next_seq_raw: i64 = tx
        .query_row(
            "SELECT COALESCE(MAX(seq) + 1, 0) FROM messages WHERE session_id = ?1",
            params![session_id],
            |r| r.get(0),
        )
        .map_err(|e| db_err("计算 next_seq", e))?;
    let next_seq = i64_to_u64("messages.seq", next_seq_raw)?;

    let (stored, records) = build_user_message_with_attachment_records(
        session_id,
        next_seq,
        created_at_ms,
        &validated,
        &hashes,
        build_message,
    )?;
    let message_json =
        serde_json::to_string(&stored.message).map_err(|e| db_err("序列化用户消息 IR", e))?;

    let mut rollback = PendingBlobRollback::default();
    for ((maybe_bytes, valid), rec) in inline_blobs
        .iter()
        .zip(validated.iter())
        .zip(records.iter())
    {
        if let Some(bytes) = maybe_bytes
            && let Err(err) = blobs.write_blob_if_missing(
                &rec.sha256,
                valid.format.extension(),
                bytes,
                &mut rollback,
            )
        {
            rollback.rollback(blobs);
            return Err(err);
        }
    }

    let db_res = (|| -> Result<(), CoreError> {
        for rec in &records {
            insert_blob_and_attachment_in_tx(&tx, session_id, next_seq, rec)?;
        }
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
    let validated = validate_new_tool_attachment(&attachment)?;
    let sha256 = sha256_hex(&attachment.bytes);
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| db_err("开启工具图片外置事务", e))?;

    verify_session_exists_in_tx(&tx, session_id, "写入工具图片失败")?;

    let record = SessionAttachmentRecord {
        sha256,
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

    if let Err(err) = insert_blob_and_attachment_in_tx(&tx, session_id, message_seq, &record) {
        rollback.rollback(blobs);
        return Err(err);
    }
    if let Err(err) = tx.commit() {
        rollback.rollback(blobs);
        return Err(db_err("提交工具图片外置事务", err));
    }
    Ok(record)
}

pub(crate) fn load_attachment_blob_sync(
    conn: &Connection,
    blobs: &BlobStorage,
    sha256: &str,
) -> Result<Option<AttachmentBlob>, CoreError> {
    if !is_valid_sha256_hex(sha256) {
        return Ok(None);
    }
    let blob_media: Option<String> = conn
        .query_row(
            "SELECT media_type FROM attachment_blobs WHERE sha256 = ?1",
            params![sha256],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| db_err("查询附件原件记录", e))?;
    let Some(media_type) = blob_media else {
        return Ok(None);
    };
    let ext = ext_from_media_type(sha256, &media_type)?;
    Ok(blobs
        .read_blob(sha256, ext)?
        .map(|bytes| AttachmentBlob { media_type, bytes }))
}
