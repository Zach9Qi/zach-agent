//! 文件变更前快照持久化、按轮查询、单事务回退截断与公共校验/编解码辅助（ADR-0023 第 2 节）。

use agent_core::{
    ApprovalMode, ContentBlock, CoreError, FileSnapshotPreState, FileSnapshotRecord, Message, Role,
    SessionRecord,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use crate::attachment_cleanup::reclaim_unreferenced_blobs_in_tx;
use crate::attachments::BlobStorage;

pub(crate) fn map_session_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionRecord> {
    let raw_mode: String = row.get(4)?;
    let approval_mode = ApprovalMode::parse(&raw_mode).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            4,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("无效的 approval_mode 值: {raw_mode}"),
            )),
        )
    })?;
    Ok(SessionRecord {
        id: row.get(0)?,
        title: row.get(1)?,
        model: row.get(2)?,
        workspace_root: row.get(3)?,
        approval_mode,
        created_at_ms: row.get(5)?,
        updated_at_ms: row.get(6)?,
    })
}

pub(crate) fn validate_non_empty(field: &str, value: &str) -> Result<(), CoreError> {
    if value.trim().is_empty() {
        return Err(CoreError::InvalidInput {
            message: format!("{field} 不能为空或纯空白"),
        });
    }
    Ok(())
}

pub(crate) fn validate_optional_workspace_root(
    workspace_root: Option<&str>,
) -> Result<(), CoreError> {
    if let Some(ws) = workspace_root {
        if ws.trim().is_empty() {
            return Err(CoreError::InvalidInput {
                message: "workspace_root 不能为空或纯空白".into(),
            });
        }
        if ws.contains('\0') {
            return Err(CoreError::InvalidInput {
                message: "workspace_root 不能包含空字符 (\\0)".into(),
            });
        }
    }
    Ok(())
}

pub(crate) fn u64_to_i64(field: &str, value: u64) -> Result<i64, CoreError> {
    i64::try_from(value).map_err(|_| CoreError::InvalidInput {
        message: format!("{field} ({value}) 超出 SQLite INTEGER 最大值 i64::MAX"),
    })
}

pub(crate) fn opt_u64_to_i64(field: &str, value: Option<u64>) -> Result<Option<i64>, CoreError> {
    value.map(|v| u64_to_i64(field, v)).transpose()
}

pub(crate) fn i64_to_u64(field: &str, value: i64) -> Result<u64, CoreError> {
    u64::try_from(value).map_err(|_| CoreError::Storage {
        message: format!("数据库字段 {field} 包含非法负值 {value}"),
    })
}

pub(crate) fn i64_to_u32(field: &str, value: i64) -> Result<u32, CoreError> {
    u32::try_from(value).map_err(|_| CoreError::Storage {
        message: format!("数据库字段 {field} 超出 u32 范围: {value}"),
    })
}

pub(crate) fn role_to_str(role: Role) -> &'static str {
    match role {
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    }
}

pub(crate) struct PreparedSnapshotRow {
    id: String,
    session_id: String,
    turn_seq: i64,
    run_id: String,
    workspace_root: String,
    canonical_path: String,
    relative_path: Option<String>,
    inside_workspace: i64,
    path_key: String,
    pre_state_kind: &'static str,
    pre_content_blob: Option<Vec<u8>>,
    oversized_byte_len: Option<i64>,
    created_parents_json: String,
    created_at_ms: i64,
}

struct RawSnapshotRow {
    id: String,
    session_id: String,
    turn_seq: i64,
    run_id: String,
    workspace_root: String,
    canonical_path: String,
    relative_path: Option<String>,
    inside_workspace: i64,
    path_key: String,
    pre_state_kind: String,
    pre_content_blob: Option<Vec<u8>>,
    oversized_byte_len: Option<i64>,
    created_parents_json: String,
    created_at_ms: i64,
}

pub(crate) fn prepare_snapshots_batch(
    session_id: &str,
    snapshots: &[FileSnapshotRecord],
) -> Result<Vec<PreparedSnapshotRow>, CoreError> {
    let mut prepared = Vec::with_capacity(snapshots.len());
    for snap in snapshots {
        validate_non_empty("snapshot.id", &snap.id)?;
        if snap.session_id != session_id {
            return Err(CoreError::InvalidInput {
                message: format!(
                    "文件快照 `{}` 的 session_id (`{}`) 与目标会话 `{session_id}` 不一致",
                    snap.id, snap.session_id
                ),
            });
        }
        validate_non_empty("snapshot.run_id", &snap.run_id)?;
        validate_optional_workspace_root(Some(&snap.workspace_root))?;
        validate_non_empty("snapshot.canonical_path", &snap.canonical_path)?;
        validate_non_empty("snapshot.path_key", &snap.path_key)?;
        let turn_seq = u64_to_i64("snapshot.turn_seq", snap.turn_seq)?;
        let (pre_state_kind, pre_content_blob, oversized_byte_len) = match &snap.pre_state {
            FileSnapshotPreState::Absent => ("absent", None, None),
            FileSnapshotPreState::Bytes(bytes) => ("bytes", Some(bytes.clone()), None),
            FileSnapshotPreState::Oversized { byte_len } => (
                "oversized",
                None,
                Some(u64_to_i64("snapshot.oversized_byte_len", *byte_len)?),
            ),
        };
        let created_parents_json =
            serde_json::to_string(&snap.created_parents).map_err(|err| CoreError::Storage {
                message: format!("序列化文件快照 `{}` created_parents 失败: {err}", snap.id),
            })?;
        prepared.push(PreparedSnapshotRow {
            id: snap.id.clone(),
            session_id: snap.session_id.clone(),
            turn_seq,
            run_id: snap.run_id.clone(),
            workspace_root: snap.workspace_root.clone(),
            canonical_path: snap.canonical_path.clone(),
            relative_path: snap.relative_path.clone(),
            inside_workspace: i64::from(snap.inside_workspace),
            path_key: snap.path_key.clone(),
            pre_state_kind,
            pre_content_blob,
            oversized_byte_len,
            created_parents_json,
            created_at_ms: snap.created_at_ms,
        });
    }
    Ok(prepared)
}

pub(crate) fn append_file_snapshots_sync(
    conn: &mut Connection,
    session_id: &str,
    prepared: &[PreparedSnapshotRow],
) -> Result<(), CoreError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|err| CoreError::Storage {
            message: format!("开启文件快照写入事务失败: {err}"),
        })?;

    let exists: Option<String> = tx
        .query_row(
            "SELECT id FROM sessions WHERE id = ?1",
            params![session_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|err| CoreError::Storage {
            message: format!("核验快照目标会话 `{session_id}` 失败: {err}"),
        })?;
    if exists.is_none() {
        return Err(CoreError::Storage {
            message: format!("写入文件快照失败：会话 `{session_id}` 不存在"),
        });
    }

    {
        let mut insert_stmt = tx
            .prepare(
                "INSERT OR IGNORE INTO file_snapshots (
                    id, session_id, turn_seq, run_id, workspace_root, canonical_path,
                    relative_path, inside_workspace, path_key, pre_state_kind,
                    pre_content_blob, oversized_byte_len, created_parents_json, created_at_ms
                 ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14
                 )",
            )
            .map_err(|err| CoreError::Storage {
                message: format!("准备文件快照插入语句失败: {err}"),
            })?;

        for item in prepared {
            insert_stmt
                .execute(params![
                    item.id,
                    item.session_id,
                    item.turn_seq,
                    item.run_id,
                    item.workspace_root,
                    item.canonical_path,
                    item.relative_path,
                    item.inside_workspace,
                    item.path_key,
                    item.pre_state_kind,
                    item.pre_content_blob,
                    item.oversized_byte_len,
                    item.created_parents_json,
                    item.created_at_ms,
                ])
                .map_err(|err| CoreError::Storage {
                    message: format!("写入文件快照 `{}` 失败: {err}", item.id),
                })?;
        }
    }

    tx.commit().map_err(|err| CoreError::Storage {
        message: format!("提交文件快照写入事务失败: {err}"),
    })?;
    Ok(())
}

pub(crate) fn load_file_snapshots_from_sync(
    conn: &mut Connection,
    session_id: &str,
    from_turn_seq: i64,
) -> Result<Vec<FileSnapshotRecord>, CoreError> {
    let mut stmt = conn
        .prepare(
            "SELECT
                id, session_id, turn_seq, run_id, workspace_root, canonical_path,
                relative_path, inside_workspace, path_key, pre_state_kind,
                pre_content_blob, oversized_byte_len, created_parents_json, created_at_ms
             FROM file_snapshots
             WHERE session_id = ?1 AND turn_seq >= ?2
             ORDER BY turn_seq ASC, created_at_ms ASC, id ASC",
        )
        .map_err(|err| CoreError::Storage {
            message: format!("准备文件快照查询失败: {err}"),
        })?;
    let rows = stmt
        .query_map(params![session_id, from_turn_seq], |row| {
            Ok(RawSnapshotRow {
                id: row.get(0)?,
                session_id: row.get(1)?,
                turn_seq: row.get(2)?,
                run_id: row.get(3)?,
                workspace_root: row.get(4)?,
                canonical_path: row.get(5)?,
                relative_path: row.get(6)?,
                inside_workspace: row.get(7)?,
                path_key: row.get(8)?,
                pre_state_kind: row.get(9)?,
                pre_content_blob: row.get(10)?,
                oversized_byte_len: row.get(11)?,
                created_parents_json: row.get(12)?,
                created_at_ms: row.get(13)?,
            })
        })
        .map_err(|err| CoreError::Storage {
            message: format!("执行文件快照查询失败: {err}"),
        })?;

    let mut records = Vec::new();
    for row in rows {
        let raw = row.map_err(|err| CoreError::Storage {
            message: format!("读取文件快照行失败: {err}"),
        })?;
        records.push(decode_snapshot_row(raw)?);
    }
    Ok(records)
}

fn decode_snapshot_row(raw: RawSnapshotRow) -> Result<FileSnapshotRecord, CoreError> {
    let turn_seq = i64_to_u64("file_snapshots.turn_seq", raw.turn_seq)?;
    let inside_workspace = match raw.inside_workspace {
        0 => false,
        1 => true,
        other => {
            return Err(CoreError::Storage {
                message: format!(
                    "文件快照 `{}` 的 inside_workspace 取值非法: {other}",
                    raw.id
                ),
            });
        }
    };
    let pre_state = match raw.pre_state_kind.as_str() {
        "absent" => FileSnapshotPreState::Absent,
        "bytes" => {
            let bytes = raw.pre_content_blob.ok_or_else(|| CoreError::Storage {
                message: format!("文件快照 `{}` 缺少 pre_content_blob", raw.id),
            })?;
            FileSnapshotPreState::Bytes(bytes)
        }
        "oversized" => {
            let len_raw = raw.oversized_byte_len.ok_or_else(|| CoreError::Storage {
                message: format!("文件快照 `{}` 缺少 oversized_byte_len", raw.id),
            })?;
            let byte_len = i64_to_u64("file_snapshots.oversized_byte_len", len_raw)?;
            FileSnapshotPreState::Oversized { byte_len }
        }
        other => {
            return Err(CoreError::Storage {
                message: format!(
                    "文件快照 `{}` 的 pre_state_kind 无法识别: `{other}`",
                    raw.id
                ),
            });
        }
    };
    let created_parents: Vec<String> =
        serde_json::from_str(&raw.created_parents_json).map_err(|err| CoreError::Storage {
            message: format!("反序列化文件快照 `{}` created_parents 失败: {err}", raw.id),
        })?;

    Ok(FileSnapshotRecord {
        id: raw.id,
        session_id: raw.session_id,
        turn_seq,
        run_id: raw.run_id,
        workspace_root: raw.workspace_root,
        canonical_path: raw.canonical_path,
        relative_path: raw.relative_path,
        inside_workspace,
        path_key: raw.path_key,
        pre_state,
        created_parents,
        created_at_ms: raw.created_at_ms,
    })
}

pub(crate) fn rewind_session_to_sync(
    conn: &mut Connection,
    blobs: &BlobStorage,
    session_id: &str,
    from_seq: i64,
    from_turn_seq: i64,
) -> Result<SessionRecord, CoreError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|err| CoreError::Storage {
            message: format!("开启会话回退截断事务失败: {err}"),
        })?;

    let exists: Option<String> = tx
        .query_row(
            "SELECT id FROM sessions WHERE id = ?1",
            params![session_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|err| CoreError::Storage {
            message: format!("核验待回退会话 `{session_id}` 失败: {err}"),
        })?;
    if exists.is_none() {
        return Err(CoreError::InvalidInput {
            message: format!("会话 `{session_id}` 不存在"),
        });
    }

    tx.execute(
        "DELETE FROM messages WHERE session_id = ?1 AND seq >= ?2",
        params![session_id, from_seq],
    )
    .map_err(|err| CoreError::Storage {
        message: format!("回退删除会话 `{session_id}` 消息失败: {err}"),
    })?;

    tx.execute(
        "DELETE FROM session_attachments WHERE session_id = ?1 AND message_seq >= ?2",
        params![session_id, from_seq],
    )
    .map_err(|err| CoreError::Storage {
        message: format!("回退删除会话 `{session_id}` 图片附件失败: {err}"),
    })?;

    let reclaimed = reclaim_unreferenced_blobs_in_tx(&tx)?;

    tx.execute(
        "DELETE FROM traces WHERE session_id = ?1 AND turn_seq >= ?2",
        params![session_id, from_turn_seq],
    )
    .map_err(|err| CoreError::Storage {
        message: format!("回退删除会话 `{session_id}` Trace 失败: {err}"),
    })?;

    tx.execute(
        "DELETE FROM file_snapshots WHERE session_id = ?1 AND turn_seq >= ?2",
        params![session_id, from_turn_seq],
    )
    .map_err(|err| CoreError::Storage {
        message: format!("回退删除会话 `{session_id}` 文件快照失败: {err}"),
    })?;

    tx.execute(
        "DELETE FROM turn_outcomes WHERE session_id = ?1 AND turn_seq >= ?2",
        params![session_id, from_turn_seq],
    )
    .map_err(|err| CoreError::Storage {
        message: format!("回退删除会话 `{session_id}` 回合终态失败: {err}"),
    })?;

    tx.execute(
        "DELETE FROM session_compactions
         WHERE session_id = ?1
           AND (source_max_seq >= ?2 OR first_kept_seq > ?2 OR anchor_turn_seq >= ?3)",
        params![session_id, from_seq, from_turn_seq],
    )
    .map_err(|err| CoreError::Storage {
        message: format!("回退删除会话 `{session_id}` 压缩检查点失败: {err}"),
    })?;

    let max_att_seq_no: i64 = tx
        .query_row(
            "SELECT COALESCE(MAX(seq_no), 0) FROM session_attachments WHERE session_id = ?1 AND origin = 'user'",
            params![session_id],
            |r| r.get(0),
        )
        .map_err(|err| CoreError::Storage {
            message: format!("回退重算会话 `{session_id}` 附件序号失败: {err}"),
        })?;
    let mut recomputed_seq_counter = u32::try_from(max_att_seq_no).unwrap_or(0);
    {
        let mut msg_stmt = tx
            .prepare("SELECT message_json FROM messages WHERE session_id = ?1 AND role = 'user'")
            .map_err(|err| CoreError::Storage {
                message: format!("回退重算附件计数读取消息失败: {err}"),
            })?;
        let rows = msg_stmt
            .query_map(params![session_id], |r| r.get::<_, String>(0))
            .map_err(|err| CoreError::Storage {
                message: format!("回退重算附件计数映射消息失败: {err}"),
            })?;
        for row in rows {
            let raw_json = row.map_err(|err| CoreError::Storage {
                message: format!("回退重算附件计数读取消息行失败: {err}"),
            })?;
            let msg: Message =
                serde_json::from_str(&raw_json).map_err(|err| CoreError::Storage {
                    message: format!("回退重算附件计数反序列化消息失败: {err}"),
                })?;
            for block in msg.content {
                if let ContentBlock::ImageRef { seq_no, .. } = block {
                    recomputed_seq_counter = recomputed_seq_counter.max(seq_no);
                }
            }
        }
    }

    // 子表全空时 COALESCE 回落 created_at_ms，防止 MAX(..., NULL) 产生 NULL 触发 NOT NULL 约束失败。
    tx.execute(
        "UPDATE sessions
         SET updated_at_ms = MAX(
             created_at_ms,
             COALESCE((SELECT MAX(created_at_ms) FROM messages WHERE session_id = ?1), created_at_ms),
             COALESCE((SELECT MAX(created_at_ms) FROM traces WHERE session_id = ?1), created_at_ms),
             COALESCE((SELECT MAX(finished_at_ms) FROM turn_outcomes WHERE session_id = ?1), created_at_ms),
             COALESCE((SELECT MAX(created_at_ms) FROM session_compactions WHERE session_id = ?1), created_at_ms)
         ),
         attachment_seq_counter = ?2
         WHERE id = ?1",
        params![session_id, i64::from(recomputed_seq_counter)],
    )
    .map_err(|err| CoreError::Storage {
        message: format!("回退重算会话 `{session_id}` updated_at_ms 失败: {err}"),
    })?;

    let updated = tx
        .query_row(
            "SELECT id, title, model, workspace_root, approval_mode, created_at_ms, updated_at_ms
             FROM sessions
             WHERE id = ?1",
            params![session_id],
            map_session_row,
        )
        .map_err(|err| CoreError::Storage {
            message: format!("回退后读取会话 `{session_id}` 失败: {err}"),
        })?;

    tx.commit().map_err(|err| CoreError::Storage {
        message: format!("提交会话回退截断事务失败: {err}"),
    })?;
    blobs.remove_blobs(&reclaimed);

    Ok(updated)
}
