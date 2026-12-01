//! 连接 PRAGMA 与基于 `PRAGMA user_version` 的 Schema 迁移（ADR-0008 第 2、3 节）。

use std::time::Duration;

use agent_core::CoreError;
use rusqlite::{Connection, TransactionBehavior};

use crate::error::sqlite_err;

/// 本客户端读写的 Schema 版本；更高版本的数据库一律拒绝打开。
pub const CURRENT_SCHEMA_VERSION: i64 = 1;

const BUSY_TIMEOUT: Duration = Duration::from_millis(5_000);

const SCHEMA_V1: &str = "
CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY NOT NULL,
    title TEXT NOT NULL,
    model TEXT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_sessions_updated
    ON sessions (updated_at_ms DESC, created_at_ms DESC, id ASC);

CREATE TABLE IF NOT EXISTS messages (
    id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    seq INTEGER NOT NULL,
    role TEXT NOT NULL,
    message_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    UNIQUE (session_id, seq)
);
CREATE INDEX IF NOT EXISTS idx_messages_session_seq
    ON messages (session_id, seq ASC);

CREATE TABLE IF NOT EXISTS traces (
    id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    step_index INTEGER NOT NULL,
    model TEXT NULL,
    duration_ms INTEGER NOT NULL,
    stop_reason_json TEXT NULL,
    input_tokens INTEGER NOT NULL,
    output_tokens INTEGER NOT NULL,
    cache_read_tokens INTEGER NULL,
    cache_creation_tokens INTEGER NULL,
    reasoning_tokens INTEGER NULL,
    total_tokens INTEGER NULL,
    tool_calls_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_traces_session_step
    ON traces (session_id, step_index ASC, created_at_ms ASC, id ASC);
";

/// 初始化新打开的连接：PRAGMA、迁移，文件库再切换 WAL。
///
/// 先迁移后切 WAL：版本检查失败时不改动既有文件的日志模式，保证“拒绝打开即不触碰”。
pub(crate) fn initialize(conn: &mut Connection, file_backed: bool) -> Result<(), CoreError> {
    conn.busy_timeout(BUSY_TIMEOUT)
        .map_err(sqlite_err("设置 busy_timeout 失败"))?;
    conn.pragma_update(None, "foreign_keys", true)
        .map_err(sqlite_err("启用外键约束失败"))?;
    let foreign_keys: bool = conn
        .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
        .map_err(sqlite_err("读取外键约束状态失败"))?;
    if !foreign_keys {
        return Err(CoreError::Storage {
            message: "SQLite 连接未能启用外键约束".to_owned(),
        });
    }

    migrate(conn)?;

    if file_backed {
        let mode: String = conn
            .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
            .map_err(sqlite_err("切换 WAL 日志模式失败"))?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(CoreError::Storage {
                message: format!("数据库无法进入 WAL 日志模式（当前 {mode}）"),
            });
        }
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(sqlite_err("设置 synchronous 失败"))?;
    }
    Ok(())
}

/// 在 `BEGIN IMMEDIATE` 事务内读取并升级 `user_version`，多个连接同时打开新文件时只有一个执行建表。
fn migrate(conn: &mut Connection) -> Result<(), CoreError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sqlite_err("开启迁移事务失败"))?;
    let version: i64 = tx
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(sqlite_err("读取 Schema 版本失败"))?;
    match version {
        0 => {
            tx.execute_batch(SCHEMA_V1)
                .map_err(sqlite_err("执行 v1 建表迁移失败"))?;
            tx.pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION)
                .map_err(sqlite_err("写入 Schema 版本失败"))?;
        }
        CURRENT_SCHEMA_VERSION => {}
        // 事务随 `tx` 析构回滚。
        v if v > CURRENT_SCHEMA_VERSION => {
            return Err(CoreError::Storage {
                message: format!(
                    "数据库 Schema 版本 {v} 高于本客户端支持的 {CURRENT_SCHEMA_VERSION}，请升级应用后再打开"
                ),
            });
        }
        v => {
            return Err(CoreError::Storage {
                message: format!("数据库 Schema 版本 {v} 无效"),
            });
        }
    }
    tx.commit().map_err(sqlite_err("提交迁移事务失败"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn user_version(conn: &Connection) -> i64 {
        conn.query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn fresh_database_is_migrated_to_v1_with_all_tables() {
        let mut conn = Connection::open_in_memory().unwrap();
        initialize(&mut conn, false).unwrap();
        assert_eq!(user_version(&conn), CURRENT_SCHEMA_VERSION);
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN ('sessions', 'messages', 'traces')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 3);
        let busy: i64 = conn
            .query_row("PRAGMA busy_timeout", [], |r| r.get(0))
            .unwrap();
        assert_eq!(busy, 5_000);
        let fk: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .unwrap();
        assert_eq!(fk, 1);
    }

    #[test]
    fn file_backed_connection_uses_wal_and_normal_sync() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = Connection::open(dir.path().join("t.db")).unwrap();
        initialize(&mut conn, true).unwrap();
        let mode: String = conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode.to_ascii_lowercase(), "wal");
        // 1 = NORMAL；WAL 下默认 FULL(2)，必须显式设置。
        let sync: i64 = conn
            .query_row("PRAGMA synchronous", [], |r| r.get(0))
            .unwrap();
        assert_eq!(sync, 1);
    }

    #[test]
    fn migration_is_idempotent() {
        let mut conn = Connection::open_in_memory().unwrap();
        initialize(&mut conn, false).unwrap();
        conn.execute("INSERT INTO sessions VALUES ('s', 't', NULL, 1, 1)", [])
            .unwrap();
        initialize(&mut conn, false).unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
        assert_eq!(user_version(&conn), CURRENT_SCHEMA_VERSION);
    }

    #[test]
    fn future_and_negative_versions_are_rejected_without_changes() {
        for version in [2_i64, 99, -1] {
            let mut conn = Connection::open_in_memory().unwrap();
            conn.pragma_update(None, "user_version", version).unwrap();
            let err = initialize(&mut conn, false).unwrap_err();
            assert!(matches!(err, CoreError::Storage { .. }), "{err:?}");
            assert_eq!(user_version(&conn), version);
            let tables: i64 = conn
                .query_row("SELECT COUNT(*) FROM sqlite_master", [], |r| r.get(0))
                .unwrap();
            assert_eq!(tables, 0, "拒绝时不得建表");
        }
    }

    #[test]
    fn schema_enforces_foreign_keys_and_unique_seq() {
        let mut conn = Connection::open_in_memory().unwrap();
        initialize(&mut conn, false).unwrap();
        let orphan = conn.execute(
            "INSERT INTO messages VALUES ('m', 'ghost', 0, 'user', '{}', 1)",
            [],
        );
        assert!(orphan.is_err(), "外键必须拒绝孤立消息");
        conn.execute("INSERT INTO sessions VALUES ('s', 't', NULL, 1, 1)", [])
            .unwrap();
        conn.execute(
            "INSERT INTO messages VALUES ('m1', 's', 0, 'user', '{}', 1)",
            [],
        )
        .unwrap();
        let dup = conn.execute(
            "INSERT INTO messages VALUES ('m2', 's', 0, 'user', '{}', 1)",
            [],
        );
        assert!(dup.is_err(), "(session_id, seq) 必须唯一");
        conn.execute("DELETE FROM sessions WHERE id = 's'", [])
            .unwrap();
        let left: i64 = conn
            .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0, "ON DELETE CASCADE");
    }
}
