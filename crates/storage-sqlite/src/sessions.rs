//! 会话表的同步 CRUD 事务操作。

use agent_core::{CoreError, SessionRecord};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use crate::snapshots::map_session_row;

pub(crate) fn create_session_sync(
    conn: &Connection,
    session: &SessionRecord,
) -> Result<(), CoreError> {
    conn.execute(
        "INSERT INTO sessions (id, title, model, workspace_root, created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            session.id,
            session.title,
            session.model,
            session.workspace_root,
            session.created_at_ms,
            session.updated_at_ms,
        ],
    )
    .map_err(|err| CoreError::Storage {
        message: format!("创建会话 `{}` 失败: {err}", session.id),
    })?;
    Ok(())
}

pub(crate) fn get_session_sync(
    conn: &Connection,
    session_id: &str,
) -> Result<Option<SessionRecord>, CoreError> {
    conn.query_row(
        "SELECT id, title, model, workspace_root, created_at_ms, updated_at_ms
         FROM sessions
         WHERE id = ?1",
        params![session_id],
        map_session_row,
    )
    .optional()
    .map_err(|err| CoreError::Storage {
        message: format!("查询会话失败: {err}"),
    })
}

pub(crate) fn list_sessions_sync(conn: &Connection) -> Result<Vec<SessionRecord>, CoreError> {
    let mut stmt = conn
        .prepare(
            "SELECT id, title, model, workspace_root, created_at_ms, updated_at_ms
             FROM sessions
             ORDER BY updated_at_ms DESC, created_at_ms DESC, id ASC",
        )
        .map_err(|err| CoreError::Storage {
            message: format!("准备列出会话查询失败: {err}"),
        })?;
    let rows = stmt
        .query_map([], map_session_row)
        .map_err(|err| CoreError::Storage {
            message: format!("执行列出会话查询失败: {err}"),
        })?;
    let mut sessions = Vec::new();
    for row in rows {
        sessions.push(row.map_err(|err| CoreError::Storage {
            message: format!("读取会话记录失败: {err}"),
        })?);
    }
    Ok(sessions)
}

pub(crate) fn rename_session_sync(
    conn: &mut Connection,
    session_id: &str,
    title: &str,
) -> Result<Option<SessionRecord>, CoreError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|err| CoreError::Storage {
            message: format!("开启重命名会话事务失败: {err}"),
        })?;
    let affected = tx
        .execute(
            "UPDATE sessions SET title = ?1 WHERE id = ?2",
            params![title, session_id],
        )
        .map_err(|err| CoreError::Storage {
            message: format!("重命名会话 `{session_id}` 失败: {err}"),
        })?;
    if affected == 0 {
        tx.commit().map_err(|err| CoreError::Storage {
            message: format!("提交重命名会话事务失败: {err}"),
        })?;
        return Ok(None);
    }
    let updated = tx
        .query_row(
            "SELECT id, title, model, workspace_root, created_at_ms, updated_at_ms
             FROM sessions
             WHERE id = ?1",
            params![session_id],
            map_session_row,
        )
        .optional()
        .map_err(|err| CoreError::Storage {
            message: format!("查询重命名后的会话 `{session_id}` 失败: {err}"),
        })?;
    tx.commit().map_err(|err| CoreError::Storage {
        message: format!("提交重命名会话事务失败: {err}"),
    })?;
    Ok(updated)
}

pub(crate) fn update_session_workspace_sync(
    conn: &mut Connection,
    session_id: &str,
    workspace_root: Option<&str>,
) -> Result<Option<SessionRecord>, CoreError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|err| CoreError::Storage {
            message: format!("开启更新会话工作区事务失败: {err}"),
        })?;
    let affected = tx
        .execute(
            "UPDATE sessions SET workspace_root = ?1 WHERE id = ?2",
            params![workspace_root, session_id],
        )
        .map_err(|err| CoreError::Storage {
            message: format!("更新会话 `{session_id}` 工作区失败: {err}"),
        })?;
    if affected == 0 {
        tx.commit().map_err(|err| CoreError::Storage {
            message: format!("提交更新会话工作区事务失败: {err}"),
        })?;
        return Ok(None);
    }
    let updated = tx
        .query_row(
            "SELECT id, title, model, workspace_root, created_at_ms, updated_at_ms
             FROM sessions
             WHERE id = ?1",
            params![session_id],
            map_session_row,
        )
        .optional()
        .map_err(|err| CoreError::Storage {
            message: format!("查询更新工作区后的会话 `{session_id}` 失败: {err}"),
        })?;
    tx.commit().map_err(|err| CoreError::Storage {
        message: format!("提交更新会话工作区事务失败: {err}"),
    })?;
    Ok(updated)
}

pub(crate) fn delete_session_sync(
    conn: &mut Connection,
    session_id: &str,
) -> Result<bool, CoreError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|err| CoreError::Storage {
            message: format!("开启删除会话事务失败: {err}"),
        })?;
    let affected = tx
        .execute("DELETE FROM sessions WHERE id = ?1", params![session_id])
        .map_err(|err| CoreError::Storage {
            message: format!("删除会话 `{session_id}` 失败: {err}"),
        })?;
    tx.commit().map_err(|err| CoreError::Storage {
        message: format!("提交删除会话事务失败: {err}"),
    })?;
    Ok(affected > 0)
}
