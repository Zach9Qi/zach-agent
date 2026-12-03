//! SQLite 连接 PRAGMA 初始化与基于 `PRAGMA user_version` 的版本迁移（见 ADR-0008、ADR-0011）。

use agent_core::CoreError;
use rusqlite::{Connection, TransactionBehavior};

/// 当前单文件 SQLite Schema 版本（写入 `PRAGMA user_version`）。
pub const CURRENT_SCHEMA_VERSION: u32 = 2;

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

/// v1 → v2（ADR-0011 第 2 节）：Trace 增加轮次锚点、运行 ID、显式终态与错误文本，
/// 旧数据按 `turn_seq = 0`、`status = 'completed'` 无损回填，并以按轮排序的新索引替换旧索引。
const MIGRATE_V1_TO_V2_SQL: &str = r#"
ALTER TABLE traces ADD COLUMN turn_seq INTEGER NOT NULL DEFAULT 0;
ALTER TABLE traces ADD COLUMN run_id TEXT NOT NULL DEFAULT '';
ALTER TABLE traces ADD COLUMN status TEXT NOT NULL DEFAULT 'completed';
ALTER TABLE traces ADD COLUMN error TEXT NULL;
DROP INDEX IF EXISTS idx_traces_session_step;
CREATE INDEX IF NOT EXISTS idx_traces_session_turn_step
    ON traces (session_id, turn_seq ASC, step_index ASC, created_at_ms ASC, id ASC);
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

    // 新库与 v1 存量库走同一条 v1 DDL + 增量迁移路径，保证两者最终表结构逐列一致。
    if tx_version == 0 {
        tx.execute_batch(SCHEMA_V1_SQL)
            .map_err(|err| CoreError::Storage {
                message: format!("执行 Schema v1 建表 DDL 失败: {err}"),
            })?;
    }
    if tx_version <= 1 {
        tx.execute_batch(MIGRATE_V1_TO_V2_SQL)
            .map_err(|err| CoreError::Storage {
                message: format!("执行 Schema v1 → v2 迁移失败: {err}"),
            })?;
    }
    if tx_version < current_version_i32 {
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

    use super::{BUSY_TIMEOUT_MS, CURRENT_SCHEMA_VERSION, SCHEMA_V1_SQL, configure_and_migrate};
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
                "idx_traces_session_turn_step",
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
        for bad_version in [3, 99, -1] {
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

    fn trace_columns(conn: &Connection) -> Vec<String> {
        let mut stmt = conn
            .prepare("SELECT name FROM pragma_table_info('traces') ORDER BY cid ASC")
            .expect("查询 traces 列失败");
        stmt.query_map([], |r| r.get(0))
            .expect("映射列名失败")
            .collect::<Result<Vec<_>, _>>()
            .expect("收集列名失败")
    }

    #[test]
    fn migrates_v1_traces_losslessly_to_v2_and_matches_fresh_schema() {
        let mut legacy = Connection::open_in_memory().expect("打开内存库失败");
        legacy.execute_batch(SCHEMA_V1_SQL).expect("建 v1 表失败");
        legacy
            .pragma_update(None, "user_version", 1)
            .expect("写 v1 版本失败");
        legacy
            .execute_batch(
                "INSERT INTO sessions (id, title, created_at_ms, updated_at_ms)
                     VALUES ('s1', 't', 1, 2);
                 INSERT INTO traces (
                     id, session_id, step_index, model, duration_ms, stop_reason_json,
                     input_tokens, output_tokens, tool_calls_json, created_at_ms
                 ) VALUES ('legacy-1', 's1', 0, 'm', 10, NULL, 1, 2, '[]', 3);",
            )
            .expect("写入 v1 存量数据失败");

        configure_and_migrate(&mut legacy, false).expect("v1 → v2 迁移失败");
        configure_and_migrate(&mut legacy, false).expect("v2 重复打开应幂等");

        let version: i32 = legacy
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .expect("读取 user_version 失败");
        assert_eq!(version, 2);
        let (turn_seq, run_id, status, error, duration): (i64, String, String, Option<String>, i64) =
            legacy
                .query_row(
                    "SELECT turn_seq, run_id, status, error, duration_ms FROM traces WHERE id = 'legacy-1'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .expect("读取迁移后存量 Trace 失败");
        assert_eq!(turn_seq, 0);
        assert_eq!(run_id, "");
        assert_eq!(status, "completed");
        assert_eq!(error, None);
        assert_eq!(duration, 10, "迁移不得改动原有列数据");

        let old_index: i64 = legacy
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'idx_traces_session_step'",
                [],
                |r| r.get(0),
            )
            .expect("查询旧索引失败");
        assert_eq!(old_index, 0, "v1 旧索引须被移除");

        let mut fresh = Connection::open_in_memory().expect("打开内存库失败");
        configure_and_migrate(&mut fresh, false).expect("新库迁移失败");
        assert_eq!(trace_columns(&fresh), trace_columns(&legacy));
        assert!(trace_columns(&fresh).ends_with(&[
            "turn_seq".to_owned(),
            "run_id".to_owned(),
            "status".to_owned(),
            "error".to_owned(),
        ]));
    }
}
