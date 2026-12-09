//! SQLite 连接 PRAGMA 初始化与单版本 Schema 建表（见 ADR-0008、ADR-0011）。
//!
//! 首个正式版本前不做迁移（AGENTS.md“发布前不做兼容”）：`PRAGMA user_version` 只作 Schema 指纹，
//! 空库直接建当前表结构，其余版本一律拒绝，由用户删除本地库后重建。

use agent_core::CoreError;
use rusqlite::{Connection, TransactionBehavior};

/// 当前单文件 SQLite Schema 版本（写入 `PRAGMA user_version`）；改 Schema 时直接改 DDL 并递增。
pub const CURRENT_SCHEMA_VERSION: u32 = 5;

/// 连接锁等待超时（毫秒），防止 WAL 并发写时瞬时触发 `SQLITE_BUSY`。
pub(crate) const BUSY_TIMEOUT_MS: u32 = 5000;

const SCHEMA_SQL: &str = r#"
CREATE TABLE sessions (
    id TEXT PRIMARY KEY NOT NULL,
    title TEXT NOT NULL,
    model TEXT NULL,
    workspace_root TEXT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE INDEX idx_sessions_updated
    ON sessions (updated_at_ms DESC, created_at_ms DESC, id ASC);

CREATE TABLE messages (
    id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    seq INTEGER NOT NULL,
    role TEXT NOT NULL,
    message_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    UNIQUE (session_id, seq)
);
CREATE INDEX idx_messages_session_seq
    ON messages (session_id, seq ASC);

CREATE TABLE traces (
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
    created_at_ms INTEGER NOT NULL,
    turn_seq INTEGER NOT NULL,
    run_id TEXT NOT NULL,
    status TEXT NOT NULL,
    error TEXT NULL,
    first_token_ms INTEGER NULL,
    model_duration_ms INTEGER NULL
);
CREATE INDEX idx_traces_session_turn_step
    ON traces (session_id, turn_seq ASC, step_index ASC, created_at_ms ASC, id ASC);

CREATE TABLE file_snapshots (
    id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    turn_seq INTEGER NOT NULL,
    run_id TEXT NOT NULL,
    workspace_root TEXT NOT NULL,
    canonical_path TEXT NOT NULL,
    relative_path TEXT NULL,
    inside_workspace INTEGER NOT NULL,
    path_key TEXT NOT NULL,
    pre_state_kind TEXT NOT NULL,
    pre_content_blob BLOB NULL,
    oversized_byte_len INTEGER NULL,
    created_parents_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    UNIQUE (session_id, turn_seq, path_key)
);
CREATE INDEX idx_file_snapshots_session_turn
    ON file_snapshots (session_id, turn_seq ASC, created_at_ms ASC, id ASC);
"#;

/// 配置连接 PRAGMA，并在 `BEGIN IMMEDIATE` 事务内为空库建表。
///
/// 顺序约定：先设置 `busy_timeout` 与 `foreign_keys`，再预检查 `user_version` 以便对非当前版本库
/// 零侵入直接拒绝（不改动既有文件的 `journal_mode`），之后才为文件库启用 WAL 并在事务内建表。
pub(crate) fn configure_and_init_schema(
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

    // 在修改文件 journal_mode 之前预检版本，拒绝打开非当前版本数据库且不修改文件头。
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
            message: format!("开启建表 BEGIN IMMEDIATE 事务失败: {err}"),
        })?;

    // 预检与加锁之间可能有并发连接已完成建表，需在事务内复核。
    let tx_version = read_user_version(&tx)?;
    ensure_supported_version(tx_version, current_version_i32)?;

    if tx_version == 0 {
        tx.execute_batch(SCHEMA_SQL)
            .map_err(|err| CoreError::Storage {
                message: format!("执行 Schema v{current_version_i32} 建表 DDL 失败: {err}"),
            })?;
        tx.pragma_update(None, "user_version", current_version_i32)
            .map_err(|err| CoreError::Storage {
                message: format!("写入 PRAGMA user_version = {current_version_i32} 失败: {err}"),
            })?;
    }

    tx.commit().map_err(|err| CoreError::Storage {
        message: format!("提交 Schema 建表事务失败: {err}"),
    })?;

    Ok(())
}

fn read_user_version(conn: &Connection) -> Result<i32, CoreError> {
    conn.pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|err| CoreError::Storage {
            message: format!("读取 PRAGMA user_version 失败: {err}"),
        })
}

/// 只接受空库（`0`）与当前版本；其余版本不迁移，提示用户删除本地库重建。
fn ensure_supported_version(found: i32, current: i32) -> Result<(), CoreError> {
    if found != 0 && found != current {
        return Err(CoreError::Storage {
            message: format!(
                "不支持的 SQLite Schema 版本 {found}（当前仅支持 {current}）。\
                 首个正式版本前不做数据迁移，请删除本地数据库文件\
                 （连同同目录的 -wal、-shm 文件）后重启以重建"
            ),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::{BUSY_TIMEOUT_MS, CURRENT_SCHEMA_VERSION, configure_and_init_schema};
    use agent_core::CoreError;

    #[test]
    fn memory_init_sets_pragmas_tables_indexes_and_is_idempotent() {
        let mut conn = Connection::open_in_memory().expect("打开内存库失败");
        configure_and_init_schema(&mut conn, false).expect("首次建表失败");
        // 二次打开保持幂等。
        configure_and_init_schema(&mut conn, false).expect("重复打开应幂等成功");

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
        assert_eq!(
            tables,
            vec!["file_snapshots", "messages", "sessions", "traces"]
        );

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
                "idx_file_snapshots_session_turn",
                "idx_messages_session_seq",
                "idx_sessions_updated",
                "idx_traces_session_turn_step",
            ]
        );
    }

    #[test]
    fn file_init_enables_wal_normal_sync_foreign_keys_and_busy_timeout() {
        let dir = tempfile::tempdir().expect("创建临时目录失败");
        let db_path = dir.path().join("pragma-check.sqlite");
        let mut conn = Connection::open(&db_path).expect("打开临时文件库失败");
        configure_and_init_schema(&mut conn, true).expect("文件库建表失败");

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
    fn rejects_non_current_user_version() {
        for bad_version in [1, 2, 3, 4, 6, 99, -1] {
            let mut conn = Connection::open_in_memory().expect("打开内存库失败");
            conn.pragma_update(None, "user_version", bad_version)
                .expect("写入测试 user_version 失败");
            let err = configure_and_init_schema(&mut conn, false)
                .expect_err("非法 Schema 版本必须被拒绝");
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

    fn session_columns(conn: &Connection) -> Vec<String> {
        let mut stmt = conn
            .prepare("SELECT name FROM pragma_table_info('sessions') ORDER BY cid ASC")
            .expect("查询 sessions 列失败");
        stmt.query_map([], |r| r.get(0))
            .expect("映射列名失败")
            .collect::<Result<Vec<_>, _>>()
            .expect("收集列名失败")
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

    fn file_snapshot_columns(conn: &Connection) -> Vec<String> {
        let mut stmt = conn
            .prepare("SELECT name FROM pragma_table_info('file_snapshots') ORDER BY cid ASC")
            .expect("查询 file_snapshots 列失败");
        stmt.query_map([], |r| r.get(0))
            .expect("映射列名失败")
            .collect::<Result<Vec<_>, _>>()
            .expect("收集列名失败")
    }

    /// 发布前不做迁移：v1 存量库必须被拒绝，且表结构、数据与版本号零改写。
    #[test]
    fn rejects_v1_database_without_modifying_it() {
        let mut legacy = Connection::open_in_memory().expect("打开内存库失败");
        legacy
            .execute_batch(
                "CREATE TABLE traces (
                     id TEXT PRIMARY KEY NOT NULL,
                     session_id TEXT NOT NULL,
                     step_index INTEGER NOT NULL,
                     duration_ms INTEGER NOT NULL
                 );
                 INSERT INTO traces (id, session_id, step_index, duration_ms)
                     VALUES ('legacy-1', 's1', 0, 10);
                 PRAGMA user_version = 1;",
            )
            .expect("构造 v1 存量库失败");
        let columns_before = trace_columns(&legacy);

        let err = configure_and_init_schema(&mut legacy, false).expect_err("v1 库必须被拒绝");
        let CoreError::Storage { message } = &err else {
            panic!("v1 库应返回 CoreError::Storage，实际：{err:?}");
        };
        assert!(
            message.contains("删除"),
            "错误信息须提示删除本地库重建：{message}"
        );

        let version: i32 = legacy
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .expect("读取 user_version 失败");
        assert_eq!(version, 1, "拒绝后不得改写 user_version");
        assert_eq!(
            trace_columns(&legacy),
            columns_before,
            "拒绝后不得改动表结构"
        );
        let duration: i64 = legacy
            .query_row(
                "SELECT duration_ms FROM traces WHERE id = 'legacy-1'",
                [],
                |r| r.get(0),
            )
            .expect("v1 存量数据必须完好");
        assert_eq!(duration, 10);
    }

    #[test]
    fn fresh_schema_creates_current_session_and_trace_columns_directly() {
        let mut fresh = Connection::open_in_memory().expect("打开内存库失败");
        configure_and_init_schema(&mut fresh, false).expect("新库建表失败");
        assert_eq!(
            session_columns(&fresh),
            [
                "id",
                "title",
                "model",
                "workspace_root",
                "created_at_ms",
                "updated_at_ms",
            ]
        );
        assert_eq!(
            trace_columns(&fresh),
            [
                "id",
                "session_id",
                "step_index",
                "model",
                "duration_ms",
                "stop_reason_json",
                "input_tokens",
                "output_tokens",
                "cache_read_tokens",
                "cache_creation_tokens",
                "reasoning_tokens",
                "total_tokens",
                "tool_calls_json",
                "created_at_ms",
                "turn_seq",
                "run_id",
                "status",
                "error",
                "first_token_ms",
                "model_duration_ms",
            ]
        );
        assert_eq!(
            file_snapshot_columns(&fresh),
            [
                "id",
                "session_id",
                "turn_seq",
                "run_id",
                "workspace_root",
                "canonical_path",
                "relative_path",
                "inside_workspace",
                "path_key",
                "pre_state_kind",
                "pre_content_blob",
                "oversized_byte_len",
                "created_parents_json",
                "created_at_ms",
            ]
        );
        // 新增列由写入方显式给出；漏绑时应触发 NOT NULL 报错，而不是静默写入回填值。
        let defaults: Vec<(String, Option<String>)> = fresh
            .prepare(
                "SELECT name, dflt_value FROM pragma_table_info('traces') \
                 WHERE name IN ('turn_seq', 'run_id', 'status') ORDER BY cid ASC",
            )
            .expect("查询列默认值失败")
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .expect("映射列默认值失败")
            .collect::<Result<Vec<_>, _>>()
            .expect("收集列默认值失败");
        assert_eq!(
            defaults,
            vec![
                ("turn_seq".to_owned(), None),
                ("run_id".to_owned(), None),
                ("status".to_owned(), None),
            ],
            "turn_seq/run_id/status 不设回填默认值"
        );
    }
}
