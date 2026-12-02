//! SQLite 连接 PRAGMA 初始化与基于 `PRAGMA user_version` 的版本迁移（见 ADR-0008）。

use agent_core::CoreError;
use rusqlite::{Connection, TransactionBehavior};

/// 当前单文件 SQLite Schema 版本（写入 `PRAGMA user_version`）。
pub const CURRENT_SCHEMA_VERSION: u32 = 1;

/// 连接锁等待超时（毫秒），防止 WAL 并发写时瞬时触发 `SQLITE_BUSY`。
pub(crate) const BUSY_TIMEOUT_MS: u32 = 5000;

const SCHEMA_V1_SQL: &str = r#"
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
"#;

/// 配置连接 PRAGMA 并在 `BEGIN IMMEDIATE` 事务内执行幂等 Schema 迁移。
///
/// 顺序约定：先设置 `busy_timeout` 与 `foreign_keys`，再预检查 `user_version` 以便对未来版本库
/// 零侵入直接拒绝（不改动既有文件的 `journal_mode`），之后才为文件库启用 WAL 并执行事务迁移。
pub(crate) fn configure_and_migrate(
    conn: &mut Connection,
    is_file_db: bool,
) -> Result<(), CoreError> {
    // 必须先设 busy_timeout，避免并发打开同一文件库切 WAL 时立刻返回 SQLITE_BUSY。
    conn.pragma_update(None, "busy_timeout", BUSY_TIMEOUT_MS)
        .map_err(|err| CoreError::Storage {
            message: format!("设置 PRAGMA busy_timeout 失败: {err}"),
        })?;
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(|err| CoreError::Storage {
            message: format!("设置 PRAGMA foreign_keys 失败: {err}"),
        })?;

    let fk_enabled: i64 = conn
        .pragma_query_value(None, "foreign_keys", |row| row.get(0))
        .map_err(|err| CoreError::Storage {
            message: format!("校验 PRAGMA foreign_keys 失败: {err}"),
        })?;
    if fk_enabled != 1 {
        return Err(CoreError::Storage {
            message: "当前 SQLite 引擎未启用 foreign_keys 约束".into(),
        });
    }

    let current_version_i32 =
        i32::try_from(CURRENT_SCHEMA_VERSION).map_err(|_| CoreError::Internal {
            message: "CURRENT_SCHEMA_VERSION 超出 SQLite user_version i32 范围".into(),
        })?;

    // 在修改文件 journal_mode 之前预检版本，拒绝打开高版本或非法负版本数据库且不修改文件头。
    let pre_version = read_user_version(conn)?;
    ensure_supported_version(pre_version, current_version_i32)?;

    if is_file_db {
        let mode: String = conn
            .pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))
            .map_err(|err| CoreError::Storage {
                message: format!("设置 PRAGMA journal_mode = WAL 失败: {err}"),
            })?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(CoreError::Storage {
                message: format!("文件型数据库启用 WAL 失败，当前模式为 `{mode}`"),
            });
        }
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(|err| CoreError::Storage {
                message: format!("设置 PRAGMA synchronous = NORMAL 失败: {err}"),
            })?;
    }

    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|err| CoreError::Storage {
            message: format!("开启迁移 BEGIN IMMEDIATE 事务失败: {err}"),
        })?;

    let tx_version = read_user_version(&tx)?;
    ensure_supported_version(tx_version, current_version_i32)?;

    if tx_version == 0 {
        tx.execute_batch(SCHEMA_V1_SQL)
            .map_err(|err| CoreError::Storage {
                message: format!("执行 Schema v1 建表 DDL 失败: {err}"),
            })?;
        tx.pragma_update(None, "user_version", current_version_i32)
            .map_err(|err| CoreError::Storage {
                message: format!("写入 PRAGMA user_version = {current_version_i32} 失败: {err}"),
            })?;
    }

    tx.commit().map_err(|err| CoreError::Storage {
        message: format!("提交 Schema 迁移事务失败: {err}"),
    })?;

    Ok(())
}

fn read_user_version(conn: &Connection) -> Result<i32, CoreError> {
    conn.pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|err| CoreError::Storage {
            message: format!("读取 PRAGMA user_version 失败: {err}"),
        })
}

fn ensure_supported_version(found: i32, supported: i32) -> Result<(), CoreError> {
    if found < 0 || found > supported {
        return Err(CoreError::Storage {
            message: format!(
                "不支持的 SQLite Schema 版本 {found}（当前客户端仅支持 0..={supported}）"
            ),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::{BUSY_TIMEOUT_MS, CURRENT_SCHEMA_VERSION, configure_and_migrate};
    use agent_core::CoreError;

    #[test]
    fn memory_migration_sets_pragmas_tables_indexes_and_is_idempotent() {
        let mut conn = Connection::open_in_memory().expect("打开内存库失败");
        configure_and_migrate(&mut conn, false).expect("首次迁移失败");
        // 二次迁移保持幂等。
        configure_and_migrate(&mut conn, false).expect("重复迁移应幂等成功");

        let user_version: i32 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .expect("读取 user_version 失败");
        assert_eq!(
            user_version,
            i32::try_from(CURRENT_SCHEMA_VERSION).expect("版本号不超 i32")
        );

        let fk: i64 = conn
            .pragma_query_value(None, "foreign_keys", |r| r.get(0))
            .expect("读取 foreign_keys 失败");
        assert_eq!(fk, 1);

        let timeout: u32 = conn
            .pragma_query_value(None, "busy_timeout", |r| r.get(0))
            .expect("读取 busy_timeout 失败");
        assert_eq!(timeout, BUSY_TIMEOUT_MS);

        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name ASC")
            .expect("查询表清单失败");
        let tables: Vec<String> = stmt
            .query_map([], |r| r.get(0))
            .expect("映射表名失败")
            .collect::<Result<Vec<_>, _>>()
            .expect("收集表名失败");
        assert_eq!(tables, vec!["messages", "sessions", "traces"]);

        let mut idx_stmt = conn
            .prepare(
                "SELECT name FROM sqlite_master WHERE type = 'index' AND name LIKE 'idx_%' ORDER BY name ASC",
            )
            .expect("查询索引清单失败");
        let indexes: Vec<String> = idx_stmt
            .query_map([], |r| r.get(0))
            .expect("映射索引名失败")
            .collect::<Result<Vec<_>, _>>()
            .expect("收集索引名失败");
        assert_eq!(
            indexes,
            vec![
                "idx_messages_session_seq",
                "idx_sessions_updated",
                "idx_traces_session_step",
            ]
        );
    }

    #[test]
    fn file_migration_enables_wal_normal_sync_foreign_keys_and_busy_timeout() {
        let dir = tempfile::tempdir().expect("创建临时目录失败");
        let db_path = dir.path().join("pragma-check.sqlite");
        let mut conn = Connection::open(&db_path).expect("打开临时文件库失败");
        configure_and_migrate(&mut conn, true).expect("文件库迁移失败");

        let mode: String = conn
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .expect("读取 journal_mode 失败");
        assert_eq!(mode.to_ascii_lowercase(), "wal");

        // SQLite PRAGMA synchronous: 0=OFF, 1=NORMAL, 2=FULL, 3=EXTRA。
        let sync_mode: i64 = conn
            .pragma_query_value(None, "synchronous", |r| r.get(0))
            .expect("读取 synchronous 失败");
        assert_eq!(sync_mode, 1);

        let fk: i64 = conn
            .pragma_query_value(None, "foreign_keys", |r| r.get(0))
            .expect("读取 foreign_keys 失败");
        assert_eq!(fk, 1);

        let timeout: u32 = conn
            .pragma_query_value(None, "busy_timeout", |r| r.get(0))
            .expect("读取 busy_timeout 失败");
        assert_eq!(timeout, BUSY_TIMEOUT_MS);

        let version: i32 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .expect("读取 user_version 失败");
        assert_eq!(
            version,
            i32::try_from(CURRENT_SCHEMA_VERSION).expect("版本号不超 i32")
        );
    }

    #[test]
    fn migration_rejects_future_and_negative_user_version() {
        for bad_version in [2, 99, -1] {
            let mut conn = Connection::open_in_memory().expect("打开内存库失败");
            conn.pragma_update(None, "user_version", bad_version)
                .expect("写入测试 user_version 失败");
            let err =
                configure_and_migrate(&mut conn, false).expect_err("非法 Schema 版本必须被拒绝");
            assert!(
                matches!(err, CoreError::Storage { .. }),
                "版本 {bad_version} 应返回 CoreError::Storage，实际：{err:?}"
            );
            let after: i32 = conn
                .pragma_query_value(None, "user_version", |r| r.get(0))
                .expect("复查 user_version 失败");
            assert_eq!(after, bad_version, "拒绝后不得改写 user_version");
        }
    }
}
