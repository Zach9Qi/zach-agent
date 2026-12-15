#![cfg(test)]

use agent_core::CoreError;
use rusqlite::Connection;

use super::{BUSY_TIMEOUT_MS, CURRENT_SCHEMA_VERSION, configure_and_init_schema};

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
    assert_eq!(
        BUSY_TIMEOUT_MS, 5_000,
        "生产默认 busy_timeout 必须保持 5000ms"
    );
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
        vec![
            "attachment_blobs",
            "file_snapshots",
            "messages",
            "session_attachments",
            "session_compactions",
            "sessions",
            "traces",
            "turn_outcomes",
        ]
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
            "idx_session_attachments_sha256",
            "idx_session_compactions_session_order",
            "idx_sessions_updated",
            "idx_traces_session_turn_step",
            "idx_turn_outcomes_session_turn",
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
    assert_eq!(
        BUSY_TIMEOUT_MS, 5_000,
        "生产默认 busy_timeout 必须保持 5000ms"
    );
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
    for bad_version in [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 99, -1] {
        let mut conn = Connection::open_in_memory().expect("打开内存库失败");
        conn.pragma_update(None, "user_version", bad_version)
            .expect("写入测试 user_version 失败");
        let err =
            configure_and_init_schema(&mut conn, false).expect_err("非法 Schema 版本必须被拒绝");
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

fn turn_outcome_columns(conn: &Connection) -> Vec<String> {
    let mut stmt = conn
        .prepare("SELECT name FROM pragma_table_info('turn_outcomes') ORDER BY cid ASC")
        .expect("查询 turn_outcomes 列失败");
    stmt.query_map([], |r| r.get(0))
        .expect("映射列名失败")
        .collect::<Result<Vec<_>, _>>()
        .expect("收集列名失败")
}

fn session_compaction_columns(conn: &Connection) -> Vec<String> {
    let mut stmt = conn
        .prepare("SELECT name FROM pragma_table_info('session_compactions') ORDER BY cid ASC")
        .expect("查询 session_compactions 列失败");
    stmt.query_map([], |r| r.get(0))
        .expect("映射列名失败")
        .collect::<Result<Vec<_>, _>>()
        .expect("收集列名失败")
}

fn table_columns(conn: &Connection, table: &str) -> Vec<String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT name FROM pragma_table_info('{table}') ORDER BY cid ASC"
        ))
        .expect("查询列失败");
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
            "approval_mode",
            "preset_id",
            "created_at_ms",
            "updated_at_ms",
        ]
    );
    let preset_col: (Option<String>, i64) = fresh
        .query_row(
            "SELECT dflt_value, \"notnull\" FROM pragma_table_info('sessions') WHERE name = 'preset_id'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("查询 sessions.preset_id 列元信息失败");
    assert_eq!(
        preset_col,
        (None, 0),
        "sessions.preset_id 必须允许 NULL 且不设默认值"
    );
    assert_eq!(
        trace_columns(&fresh),
        [
            "id",
            "session_id",
            "step_index",
            "request_model",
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
            "context_through_seq",
            "context_hard_truncated",
            "context_compaction_id",
            "context_fingerprint",
            "cost_micro_usd",
            "attempts_json",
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
    assert_eq!(
        turn_outcome_columns(&fresh),
        [
            "session_id",
            "turn_seq",
            "run_id",
            "outcome_kind",
            "error",
            "finished_at_ms",
        ]
    );
    assert_eq!(
        session_compaction_columns(&fresh),
        [
            "id",
            "session_id",
            "anchor_turn_seq",
            "source_max_seq",
            "first_kept_seq",
            "summary_text",
            "details_json",
            "created_at_ms",
        ]
    );
    assert_eq!(
        table_columns(&fresh, "attachment_blobs"),
        [
            "sha256",
            "media_type",
            "byte_size",
            "width",
            "height",
            "created_at_ms",
            "staged_at_ms",
        ]
    );
    assert_eq!(
        table_columns(&fresh, "session_attachments"),
        ["session_id", "message_seq", "sha256"]
    );
    let staged_col: (Option<String>, i64) = fresh
        .query_row(
            "SELECT dflt_value, \"notnull\" FROM pragma_table_info('attachment_blobs') WHERE name = 'staged_at_ms'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("查询 attachment_blobs.staged_at_ms 列元信息失败");
    assert_eq!(
        staged_col,
        (None, 0),
        "attachment_blobs.staged_at_ms 必须允许 NULL 且不设默认值"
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
    let cost_col: (Option<String>, i64) = fresh
        .query_row(
            "SELECT dflt_value, \"notnull\" FROM pragma_table_info('traces') WHERE name = 'cost_micro_usd'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("查询 traces.cost_micro_usd 列元信息失败");
    assert_eq!(
        cost_col,
        (None, 0),
        "traces.cost_micro_usd 必须允许 NULL 且不设默认值"
    );
    let attempts_col: (Option<String>, i64) = fresh
        .query_row(
            "SELECT dflt_value, \"notnull\" FROM pragma_table_info('traces') WHERE name = 'attempts_json'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("查询 traces.attempts_json 列元信息失败");
    assert_eq!(
        attempts_col,
        (None, 1),
        "traces.attempts_json 必须为 NOT NULL 且不设隐式回填默认值"
    );
}

#[test]
fn schema_v13_session_attachments_foreign_keys_and_pk_dedup_hold() {
    let mut fresh = Connection::open_in_memory().expect("打开内存库失败");
    configure_and_init_schema(&mut fresh, false).expect("新库建表失败");

    fresh
        .execute(
            "INSERT INTO sessions (id, title, model, workspace_root, approval_mode, created_at_ms, updated_at_ms)
             VALUES ('s1', 't', NULL, NULL, 'auto_edit', 1, 1)",
            [],
        )
        .expect("插入测试会话失败");
    fresh
        .execute(
            "INSERT INTO attachment_blobs (sha256, media_type, byte_size, width, height, created_at_ms)
             VALUES ('sha', 'image/png', 10, 1, 1, 1)",
            [],
        )
        .expect("插入测试 blob 失败");

    assert!(
        fresh
            .execute(
                "INSERT INTO session_attachments (session_id, message_seq, sha256)
                 VALUES ('missing-session', 0, 'sha')",
                [],
            )
            .is_err(),
        "session_attachments 必须通过外键拒绝不存在的 session_id"
    );
    assert!(
        fresh
            .execute(
                "INSERT INTO session_attachments (session_id, message_seq, sha256)
                 VALUES ('s1', 0, 'missing-sha')",
                [],
            )
            .is_err(),
        "session_attachments 必须通过外键拒绝不存在的 sha256"
    );

    fresh
        .execute(
            "INSERT INTO session_attachments (session_id, message_seq, sha256)
             VALUES ('s1', 0, 'sha')",
            [],
        )
        .expect("合法联合主键行应可写入");
    assert!(
        fresh
            .execute(
                "INSERT INTO session_attachments (session_id, message_seq, sha256)
                 VALUES ('s1', 0, 'sha')",
                [],
            )
            .is_err(),
        "同 (session_id, message_seq, sha256) 普通 INSERT 必须触发主键冲突"
    );
    fresh
        .execute(
            "INSERT OR IGNORE INTO session_attachments (session_id, message_seq, sha256)
             VALUES ('s1', 0, 'sha')",
            [],
        )
        .expect("INSERT OR IGNORE 对同消息重复图去重应成功");
    assert!(
        fresh
            .execute("DELETE FROM attachment_blobs WHERE sha256 = 'sha'", [])
            .is_err(),
        "存在子表引用时不得直接删除 attachment_blobs（必须先删子行）"
    );

    fresh
        .execute("DELETE FROM sessions WHERE id = 's1'", [])
        .expect("删除会话应级联删除 session_attachments");
    let remaining: i64 = fresh
        .query_row("SELECT COUNT(*) FROM session_attachments", [], |r| r.get(0))
        .expect("统计剩余子行失败");
    assert_eq!(remaining, 0, "删除会话后 session_attachments 应级联清空");
    fresh
        .execute("DELETE FROM attachment_blobs WHERE sha256 = 'sha'", [])
        .expect("子行清空后应允许删除零引用 blob");
}

#[tokio::test]
async fn sqlite_storage_open_applies_5000ms_busy_timeout_and_rejects_out_of_range_timeout() {
    let dir = tempfile::tempdir().expect("创建临时目录失败");
    let db_path = dir.path().join("default-timeout.sqlite");
    let storage = crate::SqliteStorage::open(&db_path).expect("默认打开文件库失败");
    let applied: u32 = storage
        .run_blocking("query_busy_timeout", |conn| {
            conn.pragma_query_value(None, "busy_timeout", |r| r.get(0))
                .map_err(|err| CoreError::Storage {
                    message: format!("读取 busy_timeout 失败: {err}"),
                })
        })
        .await
        .expect("查询默认 busy_timeout 失败");
    assert_eq!(
        applied, 5_000,
        "SqliteStorage::open 必须实际应用 5000ms busy_timeout"
    );

    for bad_ms in [0u32, u32::MAX, (i32::MAX as u32) + 1] {
        let err = crate::SqliteStorage::open_with_busy_timeout(&db_path, bad_ms)
            .expect_err("越界 busy_timeout 必须返回 CoreError::InvalidInput");
        assert!(
            matches!(err, CoreError::InvalidInput { .. }),
            "busy_timeout={bad_ms} 应返回 CoreError::InvalidInput，实际：{err:?}"
        );
    }
}
