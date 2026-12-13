//! 消息表的批量预处理、原子追加与按序读取。

use agent_core::{CoreError, Message, StoredMessage};
use rusqlite::{Connection, TransactionBehavior, params};

use crate::snapshots::{i64_to_u64, role_to_str, u64_to_i64, validate_non_empty};

pub(crate) struct PreparedMessageRow {
    pub(crate) id: String,
    pub(crate) session_id: String,
    pub(crate) seq: i64,
    pub(crate) role: &'static str,
    pub(crate) message_json: String,
    pub(crate) created_at_ms: i64,
}

pub(crate) fn prepare_messages_batch(
    session_id: &str,
    messages: &[StoredMessage],
) -> Result<Vec<PreparedMessageRow>, CoreError> {
    agent_core::validate_no_inline_base64_messages(messages)?;
    let mut prepared = Vec::with_capacity(messages.len());
    for item in messages {
        validate_non_empty("message.id", &item.id)?;
        if item.session_id != session_id {
            return Err(CoreError::InvalidInput {
                message: format!(
                    "消息 `{}` 的 session_id (`{}`) 与目标会话 `{session_id}` 不一致",
                    item.id, item.session_id
                ),
            });
        }
        let seq = u64_to_i64("message.seq", item.seq)?;
        let message_json =
            serde_json::to_string(&item.message).map_err(|err| CoreError::Storage {
                message: format!("序列化消息 `{}` IR 失败: {err}", item.id),
            })?;
        prepared.push(PreparedMessageRow {
            id: item.id.clone(),
            session_id: item.session_id.clone(),
            seq,
            role: role_to_str(item.message.role),
            message_json,
            created_at_ms: item.created_at_ms,
        });
    }
    Ok(prepared)
}

pub(crate) fn append_messages_sync(
    conn: &mut Connection,
    session_id: &str,
    prepared: &[PreparedMessageRow],
    batch_max_ts: i64,
) -> Result<(), CoreError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|err| CoreError::Storage {
            message: format!("开启消息写入事务失败: {err}"),
        })?;

    {
        let mut insert_stmt = tx
            .prepare(
                "INSERT INTO messages (id, session_id, seq, role, message_json, created_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )
            .map_err(|err| CoreError::Storage {
                message: format!("准备消息插入语句失败: {err}"),
            })?;

        for item in prepared {
            insert_stmt
                .execute(params![
                    item.id,
                    item.session_id,
                    item.seq,
                    item.role,
                    item.message_json,
                    item.created_at_ms,
                ])
                .map_err(|err| CoreError::Storage {
                    message: format!("写入消息 `{}` 失败: {err}", item.id),
                })?;
        }
    }

    let affected = tx
        .execute(
            "UPDATE sessions
             SET updated_at_ms = MAX(updated_at_ms, ?1)
             WHERE id = ?2",
            params![batch_max_ts, session_id],
        )
        .map_err(|err| CoreError::Storage {
            message: format!("更新会话 `{session_id}` updated_at_ms 失败: {err}"),
        })?;
    if affected != 1 {
        return Err(CoreError::Storage {
            message: format!(
                "更新会话 `{session_id}` updated_at_ms 异常：预期影响 1 行，实际 {affected} 行"
            ),
        });
    }

    tx.commit().map_err(|err| CoreError::Storage {
        message: format!("提交消息写入事务失败: {err}"),
    })?;
    Ok(())
}

pub(crate) fn load_messages_sync(
    conn: &Connection,
    session_id: &str,
) -> Result<Vec<StoredMessage>, CoreError> {
    let mut stmt = conn
        .prepare(
            "SELECT id, session_id, seq, message_json, created_at_ms
             FROM messages
             WHERE session_id = ?1
             ORDER BY seq ASC",
        )
        .map_err(|err| CoreError::Storage {
            message: format!("准备消息查询失败: {err}"),
        })?;
    let rows = stmt
        .query_map(params![session_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })
        .map_err(|err| CoreError::Storage {
            message: format!("执行消息查询失败: {err}"),
        })?;

    let mut messages = Vec::new();
    for row in rows {
        let (id, session_id, seq_raw, message_json, created_at_ms) =
            row.map_err(|err| CoreError::Storage {
                message: format!("读取消息行失败: {err}"),
            })?;
        let seq = i64_to_u64("messages.seq", seq_raw)?;
        let message: Message =
            serde_json::from_str(&message_json).map_err(|err| CoreError::Storage {
                message: format!("反序列化消息 `{id}` IR 失败: {err}"),
            })?;
        messages.push(StoredMessage {
            id,
            session_id,
            seq,
            message,
            created_at_ms,
        });
    }
    Ok(messages)
}
