//! SQLite 连接 PRAGMA 初始化与单版本 Schema 建表（见 ADR-0008、ADR-0011）。
//!
//! 首个正式版本前不做迁移（AGENTS.md“发布前不做兼容”）：`PRAGMA user_version` 只作 Schema 指纹，
//! 空库直接建当前表结构，其余版本一律拒绝，由用户删除本地库后重建。

use agent_core::CoreError;
use rusqlite::{Connection, TransactionBehavior};

/// 当前单文件 SQLite Schema 版本（写入 `PRAGMA user_version`）；改 Schema 时直接改 DDL 并递增。
pub const CURRENT_SCHEMA_VERSION: u32 = 12;

/// 连接锁等待超时（毫秒），防止 WAL 并发写时瞬时触发 `SQLITE_BUSY`。
pub(crate) const BUSY_TIMEOUT_MS: u32 = 5000;

const SCHEMA_SQL: &str = r#"
CREATE TABLE sessions (
    id TEXT PRIMARY KEY NOT NULL,
    title TEXT NOT NULL,
    model TEXT NULL,
    workspace_root TEXT NULL,
    approval_mode TEXT NOT NULL DEFAULT 'auto_edit' CHECK (approval_mode IN ('read_only', 'auto_edit', 'full_auto')),
    attachment_seq_counter INTEGER NOT NULL DEFAULT 0,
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
    request_model TEXT NULL,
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
    model_duration_ms INTEGER NULL,
    context_through_seq INTEGER NULL,
    context_hard_truncated INTEGER NOT NULL DEFAULT 0,
    context_compaction_id TEXT NULL,
    context_fingerprint TEXT NULL,
    cost_micro_usd INTEGER NULL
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

CREATE TABLE turn_outcomes (
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    turn_seq INTEGER NOT NULL,
    run_id TEXT NOT NULL,
    outcome_kind TEXT NOT NULL,
    error TEXT NULL,
    finished_at_ms INTEGER NOT NULL,
    PRIMARY KEY (session_id, turn_seq)
);
CREATE INDEX idx_turn_outcomes_session_turn
    ON turn_outcomes (session_id, turn_seq ASC);

CREATE TABLE session_compactions (
    id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    anchor_turn_seq INTEGER NOT NULL,
    source_max_seq INTEGER NOT NULL,
    first_kept_seq INTEGER NOT NULL,
    summary_text TEXT NOT NULL,
    details_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);
CREATE INDEX idx_session_compactions_session_order
    ON session_compactions (session_id, first_kept_seq ASC, created_at_ms ASC, id ASC);

CREATE TABLE attachment_blobs (
    sha256 TEXT PRIMARY KEY NOT NULL,
    media_type TEXT NOT NULL,
    byte_size INTEGER NOT NULL,
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE session_attachments (
    id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    origin TEXT NOT NULL CHECK (origin IN ('user', 'tool')),
    seq_no INTEGER NULL,
    message_seq INTEGER NOT NULL,
    sha256 TEXT NOT NULL,
    filename TEXT NOT NULL,
    media_type TEXT NOT NULL,
    byte_size INTEGER NOT NULL,
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    created_at_ms INTEGER NOT NULL,
    CHECK ((origin = 'user' AND seq_no IS NOT NULL AND seq_no > 0) OR (origin = 'tool' AND seq_no IS NULL)),
    UNIQUE (session_id, seq_no)
);
CREATE INDEX idx_session_attachments_session_msg
    ON session_attachments (session_id, message_seq ASC, seq_no ASC);
CREATE INDEX idx_session_attachments_sha256
    ON session_attachments (sha256);
"#;

/// 配置连接 PRAGMA，并在 `BEGIN IMMEDIATE` 事务内为空库建表。
///
/// 顺序约定：先设置 `busy_timeout` 与 `foreign_keys`，再预检查 `user_version` 以便对非当前版本库
/// 零侵入直接拒绝（不改动既有文件的 `journal_mode`），之后才为文件库启用 WAL 并在事务内建表。
pub(crate) fn configure_and_init_schema(
    conn: &mut Connection,
    is_file_db: bool,
) -> Result<(), CoreError> {
    configure_and_init_schema_with_busy_timeout(conn, is_file_db, BUSY_TIMEOUT_MS)
}

pub(crate) fn configure_and_init_schema_with_busy_timeout(
    conn: &mut Connection,
    is_file_db: bool,
    busy_timeout_ms: u32,
) -> Result<(), CoreError> {
    // 必须先设 busy_timeout，避免并发打开同一文件库切 WAL 时立刻返回 SQLITE_BUSY。
    conn.pragma_update(None, "busy_timeout", busy_timeout_ms)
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
        enable_wal_mode(conn, busy_timeout_ms)?;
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

fn enable_wal_mode(conn: &Connection, busy_timeout_ms: u32) -> Result<(), CoreError> {
    if let Ok(mode) = conn.pragma_query_value(None, "journal_mode", |row| row.get::<_, String>(0))
        && mode.eq_ignore_ascii_case("wal")
    {
        return Ok(());
    }
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_millis(u64::from(busy_timeout_ms));
    let mut backoff = std::time::Duration::from_millis(2);
    loop {
        match conn
            .pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get::<_, String>(0))
        {
            Ok(mode) if mode.eq_ignore_ascii_case("wal") => return Ok(()),
            Ok(mode) => {
                return Err(CoreError::Storage {
                    message: format!("文件型数据库启用 WAL 失败，当前模式为 `{mode}`"),
                });
            }
            // 并发冷启动切 WAL 时，SQLite 在 SHARED->EXCLUSIVE 升级阶段会跳过 busy_timeout 直接报 BUSY。
            Err(rusqlite::Error::SqliteFailure(sqlite_err, _))
                if matches!(
                    sqlite_err.code,
                    rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
                ) && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(backoff);
                backoff = (backoff * 2).min(std::time::Duration::from_millis(50));
            }
            Err(err) => {
                return Err(CoreError::Storage {
                    message: format!("设置 PRAGMA journal_mode = WAL 失败: {err}"),
                });
            }
        }
    }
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
#[path = "tests/schema.rs"]
mod tests;
