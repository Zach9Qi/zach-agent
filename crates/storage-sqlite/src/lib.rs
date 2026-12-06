//! 单文件 SQLite 会话与 Trace 存储插件（见 ADR-0008、ADR-0011、ADR-0012）。
//!
//! 实现 `agent_core::Storage` 全部 10 个异步方法：通过 `tokio::task::spawn_blocking`
//! 将同步 `rusqlite` I/O 卸载至阻塞线程池，使用 `BEGIN IMMEDIATE` 事务保证批量写入与
//! `sessions.updated_at_ms` 同步更新的原子性，并在 `append_traces` 落盘前强制脱敏敏感信息。

mod redact;
mod schema;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use agent_core::{
    BoxFuture, CoreError, Message, Role, SessionRecord, StopReason, Storage, StoredMessage,
    TokenUsage, ToolOutput, TraceEntry, TraceStepStatus, TraceToolRecord,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::Value;
use tokio::sync::Mutex;

pub use crate::redact::SecretQuote;
pub use crate::schema::CURRENT_SCHEMA_VERSION;

/// 脱敏占位符；前端据此识别被清洗的凭据位置。
pub const REDACTED_PLACEHOLDER: &str = redact::REDACTED;

/// PEM 私钥块抑制上限：BEGIN 行之后最多吞并 400 行（与实时行缓冲共享，ADR-0015 第 5 节）。
pub const PEM_MAX_SUPPRESS_LINES: usize = redact::PEM_MAX_SUPPRESS_LINES;

/// PEM 私钥块抑制上限：BEGIN 行之后最多吞并 32 KiB（与实时行缓冲共享，ADR-0015 第 5 节）。
pub const PEM_MAX_SUPPRESS_BYTES: usize = redact::PEM_MAX_SUPPRESS_BYTES;

/// 查找单行中首个 PEM 结束标记 `-----END ...-----` 结束后的字节偏移。
#[must_use]
pub fn pem_end_marker_end_offset(line: &str) -> Option<usize> {
    redact::pem_end_marker_end_offset(line)
}

/// 扫描单行中全部完整的内联 PEM 私钥片段并替换为 `[REDACTED]`；
/// 若行尾还开启了无同行 END 的跨行 PEM 私钥块，返回 `(前缀替换结果, Some(未闭合 BEGIN 字节偏移))`。
#[must_use]
pub fn scan_pem_line_inline(line: &str) -> (String, Option<usize>) {
    redact::scan_pem_line_inline(line)
}

/// 判断单行中是否存在“敏感键（或 `Bearer`）后紧跟的未闭合引号值”，返回等待闭合的引号形态。
///
/// 作为全仓唯一敏感键判断来源，供 `src-tauri` 实时行缓冲脱敏直接复用，避免复制敏感键表（ADR-0015 第 5 节）。
#[must_use]
pub fn unclosed_secret_quote(line: &str) -> Option<SecretQuote> {
    redact::unclosed_secret_quote(line)
}

/// 对工具入参 JSON 深拷贝脱敏（敏感键整体替换、字符串值内联凭据清洗）。
///
/// 与 `append_traces` 落盘前使用同一规则，供 `src-tauri` 在流式推送与历史投影时复用。
#[must_use]
pub fn redact_tool_arguments(arguments: &Value) -> Value {
    let mut redacted = arguments.clone();
    redact::redact_json_value(&mut redacted, 0);
    redacted
}

/// 对工具输出深拷贝脱敏：文本项清洗内联凭据，URL 图片清洗 userinfo 与敏感查询参数，Base64 原样保留。
#[must_use]
pub fn redact_tool_output(output: &ToolOutput) -> ToolOutput {
    redact::redact_tool_output(output)
}

/// 对任意自由文本（推理摘要、错误信息等）执行与 Trace 落盘一致的凭据脱敏。
#[must_use]
pub fn redact_text(input: &str) -> String {
    redact::redact_text(input, 0)
}

/// 基于单文件 SQLite 的 `agent_core::Storage` 实现。
///
/// 实例可安全克隆并在多线程异步运行时中并发共享；文件型数据库启用 WAL 与 5000ms 忙等待，
/// 允许多个独立 `SqliteStorage::open` 实例并发读写同一数据库文件。
#[derive(Clone)]
pub struct SqliteStorage {
    conn: Arc<Mutex<Connection>>,
    path: Option<PathBuf>,
}

impl fmt::Debug for SqliteStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SqliteStorage")
            .field(
                "path",
                &self.path.as_deref().unwrap_or(Path::new(":memory:")),
            )
            .finish()
    }
}

impl SqliteStorage {
    /// 打开或创建单文件 SQLite 数据库，启用 WAL/外键并为空库建当前 Schema。
    ///
    /// - 路径为空、纯空白或 `":memory:"` 返回 `CoreError::InvalidInput`；
    /// - 遇到无法打开的文件路径或非当前版本的 Schema（不迁移，须删库重建）返回 `CoreError::Storage`。
    pub fn open(path: impl AsRef<Path>) -> Result<Self, CoreError> {
        let path_ref = path.as_ref();
        if path_ref.as_os_str().is_empty() || path_ref.to_str().is_some_and(|s| s.trim().is_empty())
        {
            return Err(CoreError::InvalidInput {
                message: "SQLite 数据库路径不能为空或纯空白".into(),
            });
        }
        if path_ref.as_os_str() == ":memory:" {
            return Err(CoreError::InvalidInput {
                message: "打开内存 SQLite 数据库请使用 SqliteStorage::open_in_memory()".into(),
            });
        }
        if let Some(parent) = path_ref.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|err| CoreError::Storage {
                message: format!("创建 SQLite 数据目录 `{}` 失败: {err}", parent.display()),
            })?;
        }

        let mut conn = Connection::open(path_ref).map_err(|err| CoreError::Storage {
            message: format!("打开 SQLite 数据库失败: {err}"),
        })?;
        // 附上库文件路径：版本被拒时用户需据此找到并删除本地库。
        schema::configure_and_init_schema(&mut conn, true).map_err(|err| match err {
            CoreError::Storage { message } => CoreError::Storage {
                message: format!("{message}（数据库文件：`{}`）", path_ref.display()),
            },
            other => other,
        })?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            path: Some(path_ref.to_path_buf()),
        })
    }

    /// 打开内存 SQLite 数据库（启用外键并建当前 Schema），适用于单元测试与临时场景。
    pub fn open_in_memory() -> Result<Self, CoreError> {
        let mut conn = Connection::open_in_memory().map_err(|err| CoreError::Storage {
            message: format!("打开内存 SQLite 数据库失败: {err}"),
        })?;
        schema::configure_and_init_schema(&mut conn, false)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            path: None,
        })
    }

    /// 先在异步上下文获取连接所有权锁，再将同步 SQLite 操作卸载到阻塞线程池。
    async fn run_blocking<T, F>(&self, op: &'static str, f: F) -> Result<T, CoreError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T, CoreError> + Send + 'static,
    {
        let mut guard = Arc::clone(&self.conn).lock_owned().await;
        tokio::task::spawn_blocking(move || f(&mut guard))
            .await
            .map_err(|err| CoreError::Storage {
                message: format!("{op} 后台存储任务异常终止: {err}"),
            })?
    }
}

impl Storage for SqliteStorage {
    fn create_session(&self, session: SessionRecord) -> BoxFuture<'_, Result<(), CoreError>> {
        Box::pin(async move {
            validate_non_empty("session.id", &session.id)?;
            validate_optional_workspace_root(session.workspace_root.as_deref())?;
            self.run_blocking("create_session", move |conn| {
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
            })
            .await
        })
    }

    fn get_session<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(async move {
            validate_non_empty("session_id", session_id)?;
            let sid = session_id.to_owned();
            self.run_blocking("get_session", move |conn| {
                conn.query_row(
                    "SELECT id, title, model, workspace_root, created_at_ms, updated_at_ms
                     FROM sessions
                     WHERE id = ?1",
                    params![sid],
                    map_session_row,
                )
                .optional()
                .map_err(|err| CoreError::Storage {
                    message: format!("查询会话失败: {err}"),
                })
            })
            .await
        })
    }

    fn list_sessions(&self) -> BoxFuture<'_, Result<Vec<SessionRecord>, CoreError>> {
        Box::pin(async move {
            self.run_blocking("list_sessions", move |conn| {
                let mut stmt = conn
                    .prepare(
                        "SELECT id, title, model, workspace_root, created_at_ms, updated_at_ms
                         FROM sessions
                         ORDER BY updated_at_ms DESC, created_at_ms DESC, id ASC",
                    )
                    .map_err(|err| CoreError::Storage {
                        message: format!("准备列出会话查询失败: {err}"),
                    })?;
                let rows =
                    stmt.query_map([], map_session_row)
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
            })
            .await
        })
    }

    fn append_messages<'a>(
        &'a self,
        session_id: &'a str,
        messages: &'a [StoredMessage],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            validate_non_empty("session_id", session_id)?;
            if messages.is_empty() {
                return Ok(());
            }

            let prepared = prepare_messages_batch(session_id, messages)?;
            let sid = session_id.to_owned();
            let batch_max_ts = prepared
                .iter()
                .map(|m| m.created_at_ms)
                .max()
                .ok_or_else(|| CoreError::Internal {
                    message: "非空消息批缺少时间戳".into(),
                })?;

            self.run_blocking("append_messages", move |conn| {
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

                    for item in &prepared {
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
                        params![batch_max_ts, sid],
                    )
                    .map_err(|err| CoreError::Storage {
                        message: format!("更新会话 `{sid}` updated_at_ms 失败: {err}"),
                    })?;
                if affected != 1 {
                    return Err(CoreError::Storage {
                        message: format!("更新会话 `{sid}` updated_at_ms 异常：预期影响 1 行，实际 {affected} 行"),
                    });
                }

                tx.commit().map_err(|err| CoreError::Storage {
                    message: format!("提交消息写入事务失败: {err}"),
                })?;
                Ok(())
            })
            .await
        })
    }

    fn load_messages<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<StoredMessage>, CoreError>> {
        Box::pin(async move {
            validate_non_empty("session_id", session_id)?;
            let sid = session_id.to_owned();
            self.run_blocking("load_messages", move |conn| {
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
                    .query_map(params![sid], |row| {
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
            })
            .await
        })
    }

    fn append_traces<'a>(
        &'a self,
        session_id: &'a str,
        entries: &'a [TraceEntry],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            validate_non_empty("session_id", session_id)?;
            if entries.is_empty() {
                return Ok(());
            }

            // 入参校验先于抢锁与线程调度，确保非法参数立即返回 CoreError::InvalidInput。
            validate_traces_batch(session_id, entries)?;
            let owned_entries = entries.to_vec();
            let sid = session_id.to_owned();

            self.run_blocking("append_traces", move |conn| {
                let prepared = prepare_traces_batch(&owned_entries)?;
                let batch_max_ts = prepared
                    .iter()
                    .map(|t| t.created_at_ms)
                    .max()
                    .ok_or_else(|| CoreError::Internal {
                        message: "非空 Trace 批缺少时间戳".into(),
                    })?;

                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(|err| CoreError::Storage {
                        message: format!("开启 Trace 写入事务失败: {err}"),
                    })?;

                {
                    let mut insert_stmt = tx
                        .prepare(
                            "INSERT INTO traces (
                                id, session_id, step_index, model, duration_ms, stop_reason_json,
                                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                                reasoning_tokens, total_tokens, tool_calls_json, created_at_ms,
                                turn_seq, run_id, status, error, first_token_ms, model_duration_ms
                             ) VALUES (
                                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                                ?15, ?16, ?17, ?18, ?19, ?20
                             )",
                        )
                        .map_err(|err| CoreError::Storage {
                            message: format!("准备 Trace 插入语句失败: {err}"),
                        })?;

                    for item in &prepared {
                        insert_stmt
                            .execute(params![
                                item.id,
                                item.session_id,
                                item.step_index,
                                item.model,
                                item.duration_ms,
                                item.stop_reason_json,
                                item.input_tokens,
                                item.output_tokens,
                                item.cache_read_tokens,
                                item.cache_creation_tokens,
                                item.reasoning_tokens,
                                item.total_tokens,
                                item.tool_calls_json,
                                item.created_at_ms,
                                item.turn_seq,
                                item.run_id,
                                item.status,
                                item.error,
                                item.first_token_ms,
                                item.model_duration_ms,
                            ])
                            .map_err(|err| CoreError::Storage {
                                message: format!("写入 Trace `{}` 失败: {err}", item.id),
                            })?;
                    }
                }

                let affected = tx
                    .execute(
                        "UPDATE sessions
                         SET updated_at_ms = MAX(updated_at_ms, ?1)
                         WHERE id = ?2",
                        params![batch_max_ts, sid],
                    )
                    .map_err(|err| CoreError::Storage {
                        message: format!("更新会话 `{sid}` updated_at_ms 失败: {err}"),
                    })?;
                if affected != 1 {
                    return Err(CoreError::Storage {
                        message: format!("更新会话 `{sid}` updated_at_ms 异常：预期影响 1 行，实际 {affected} 行"),
                    });
                }

                tx.commit().map_err(|err| CoreError::Storage {
                    message: format!("提交 Trace 写入事务失败: {err}"),
                })?;
                Ok(())
            })
            .await
        })
    }

    fn load_traces<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TraceEntry>, CoreError>> {
        Box::pin(async move {
            validate_non_empty("session_id", session_id)?;
            let sid = session_id.to_owned();
            self.run_blocking("load_traces", move |conn| {
                let mut stmt = conn
                    .prepare(
                        "SELECT
                            id, session_id, step_index, model, duration_ms, stop_reason_json,
                            input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                            reasoning_tokens, total_tokens, tool_calls_json, created_at_ms,
                            turn_seq, run_id, status, error, first_token_ms, model_duration_ms
                         FROM traces
                         WHERE session_id = ?1
                         ORDER BY turn_seq ASC, step_index ASC, created_at_ms ASC, id ASC",
                    )
                    .map_err(|err| CoreError::Storage {
                        message: format!("准备 Trace 查询失败: {err}"),
                    })?;
                let rows = stmt
                    .query_map(params![sid], |row| {
                        Ok(RawTraceRow {
                            id: row.get(0)?,
                            session_id: row.get(1)?,
                            step_index: row.get(2)?,
                            model: row.get(3)?,
                            duration_ms: row.get(4)?,
                            stop_reason_json: row.get(5)?,
                            input_tokens: row.get(6)?,
                            output_tokens: row.get(7)?,
                            cache_read_tokens: row.get(8)?,
                            cache_creation_tokens: row.get(9)?,
                            reasoning_tokens: row.get(10)?,
                            total_tokens: row.get(11)?,
                            tool_calls_json: row.get(12)?,
                            created_at_ms: row.get(13)?,
                            turn_seq: row.get(14)?,
                            run_id: row.get(15)?,
                            status: row.get(16)?,
                            error: row.get(17)?,
                            first_token_ms: row.get(18)?,
                            model_duration_ms: row.get(19)?,
                        })
                    })
                    .map_err(|err| CoreError::Storage {
                        message: format!("执行 Trace 查询失败: {err}"),
                    })?;

                let mut entries = Vec::new();
                for row in rows {
                    let raw = row.map_err(|err| CoreError::Storage {
                        message: format!("读取 Trace 行失败: {err}"),
                    })?;
                    entries.push(decode_trace_row(raw)?);
                }
                Ok(entries)
            })
            .await
        })
    }

    fn rename_session<'a>(
        &'a self,
        session_id: &'a str,
        title: &'a str,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(async move {
            validate_non_empty("session_id", session_id)?;
            validate_non_empty("title", title)?;
            let sid = session_id.to_owned();
            let new_title = title.to_owned();
            self.run_blocking("rename_session", move |conn| {
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(|err| CoreError::Storage {
                        message: format!("开启重命名会话事务失败: {err}"),
                    })?;
                let affected = tx
                    .execute(
                        "UPDATE sessions SET title = ?1 WHERE id = ?2",
                        params![new_title, sid],
                    )
                    .map_err(|err| CoreError::Storage {
                        message: format!("重命名会话 `{sid}` 失败: {err}"),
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
                        params![sid],
                        map_session_row,
                    )
                    .optional()
                    .map_err(|err| CoreError::Storage {
                        message: format!("查询重命名后的会话 `{sid}` 失败: {err}"),
                    })?;
                tx.commit().map_err(|err| CoreError::Storage {
                    message: format!("提交重命名会话事务失败: {err}"),
                })?;
                Ok(updated)
            })
            .await
        })
    }

    fn update_session_workspace<'a>(
        &'a self,
        session_id: &'a str,
        workspace_root: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(async move {
            validate_non_empty("session_id", session_id)?;
            validate_optional_workspace_root(workspace_root)?;
            let sid = session_id.to_owned();
            let ws = workspace_root.map(str::to_owned);
            self.run_blocking("update_session_workspace", move |conn| {
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(|err| CoreError::Storage {
                        message: format!("开启更新会话工作区事务失败: {err}"),
                    })?;
                let affected = tx
                    .execute(
                        "UPDATE sessions SET workspace_root = ?1 WHERE id = ?2",
                        params![ws, sid],
                    )
                    .map_err(|err| CoreError::Storage {
                        message: format!("更新会话 `{sid}` 工作区失败: {err}"),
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
                        params![sid],
                        map_session_row,
                    )
                    .optional()
                    .map_err(|err| CoreError::Storage {
                        message: format!("查询更新工作区后的会话 `{sid}` 失败: {err}"),
                    })?;
                tx.commit().map_err(|err| CoreError::Storage {
                    message: format!("提交更新会话工作区事务失败: {err}"),
                })?;
                Ok(updated)
            })
            .await
        })
    }

    fn delete_session<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Result<bool, CoreError>> {
        Box::pin(async move {
            validate_non_empty("session_id", session_id)?;
            let sid = session_id.to_owned();
            self.run_blocking("delete_session", move |conn| {
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(|err| CoreError::Storage {
                        message: format!("开启删除会话事务失败: {err}"),
                    })?;
                let affected = tx
                    .execute("DELETE FROM sessions WHERE id = ?1", params![sid])
                    .map_err(|err| CoreError::Storage {
                        message: format!("删除会话 `{sid}` 失败: {err}"),
                    })?;
                tx.commit().map_err(|err| CoreError::Storage {
                    message: format!("提交删除会话事务失败: {err}"),
                })?;
                Ok(affected > 0)
            })
            .await
        })
    }
}

struct PreparedMessageRow {
    id: String,
    session_id: String,
    seq: i64,
    role: &'static str,
    message_json: String,
    created_at_ms: i64,
}

struct PreparedTraceRow {
    id: String,
    session_id: String,
    step_index: i64,
    model: Option<String>,
    duration_ms: i64,
    stop_reason_json: Option<String>,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: Option<i64>,
    cache_creation_tokens: Option<i64>,
    reasoning_tokens: Option<i64>,
    total_tokens: Option<i64>,
    tool_calls_json: String,
    created_at_ms: i64,
    turn_seq: i64,
    run_id: String,
    status: &'static str,
    error: Option<String>,
    first_token_ms: Option<i64>,
    model_duration_ms: Option<i64>,
}

struct RawTraceRow {
    id: String,
    session_id: String,
    step_index: i64,
    model: Option<String>,
    duration_ms: i64,
    stop_reason_json: Option<String>,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: Option<i64>,
    cache_creation_tokens: Option<i64>,
    reasoning_tokens: Option<i64>,
    total_tokens: Option<i64>,
    tool_calls_json: String,
    created_at_ms: i64,
    turn_seq: i64,
    run_id: String,
    status: String,
    error: Option<String>,
    first_token_ms: Option<i64>,
    model_duration_ms: Option<i64>,
}

fn map_session_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionRecord> {
    Ok(SessionRecord {
        id: row.get(0)?,
        title: row.get(1)?,
        model: row.get(2)?,
        workspace_root: row.get(3)?,
        created_at_ms: row.get(4)?,
        updated_at_ms: row.get(5)?,
    })
}

fn prepare_messages_batch(
    session_id: &str,
    messages: &[StoredMessage],
) -> Result<Vec<PreparedMessageRow>, CoreError> {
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

fn validate_traces_batch(session_id: &str, entries: &[TraceEntry]) -> Result<(), CoreError> {
    for entry in entries {
        validate_non_empty("trace.id", &entry.id)?;
        if entry.session_id != session_id {
            return Err(CoreError::InvalidInput {
                message: format!(
                    "Trace `{}` 的 session_id (`{}`) 与目标会话 `{session_id}` 不一致",
                    entry.id, entry.session_id
                ),
            });
        }
        let _ = u64_to_i64("trace.duration_ms", entry.duration_ms)?;
        let _ = opt_u64_to_i64("trace.first_token_ms", entry.first_token_ms)?;
        let _ = opt_u64_to_i64("trace.model_duration_ms", entry.model_duration_ms)?;
        let _ = u64_to_i64("trace.turn_seq", entry.turn_seq)?;
        let _ = u64_to_i64("trace.usage.input_tokens", entry.usage.input_tokens)?;
        let _ = u64_to_i64("trace.usage.output_tokens", entry.usage.output_tokens)?;
        let _ = opt_u64_to_i64(
            "trace.usage.cache_read_tokens",
            entry.usage.cache_read_tokens,
        )?;
        let _ = opt_u64_to_i64(
            "trace.usage.cache_creation_tokens",
            entry.usage.cache_creation_tokens,
        )?;
        let _ = opt_u64_to_i64("trace.usage.reasoning_tokens", entry.usage.reasoning_tokens)?;
        let _ = opt_u64_to_i64("trace.usage.total_tokens", entry.usage.total_tokens)?;
        for call in &entry.tool_calls {
            let _ = u64_to_i64("trace.tool_calls.duration_ms", call.duration_ms)?;
        }
    }
    Ok(())
}

fn prepare_traces_batch(entries: &[TraceEntry]) -> Result<Vec<PreparedTraceRow>, CoreError> {
    let mut prepared = Vec::with_capacity(entries.len());
    for entry in entries {
        let stop_reason_json = entry
            .stop_reason
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|err| CoreError::Storage {
                message: format!("序列化 Trace `{}` stop_reason 失败: {err}", entry.id),
            })?;

        // 强制落盘前脱敏，确保任何敏感密钥不会进入 tool_calls_json。
        let redacted_calls = redact::redact_tool_records(&entry.tool_calls);
        let tool_calls_json =
            serde_json::to_string(&redacted_calls).map_err(|err| CoreError::Storage {
                message: format!("序列化 Trace `{}` tool_calls 失败: {err}", entry.id),
            })?;

        prepared.push(PreparedTraceRow {
            id: entry.id.clone(),
            session_id: entry.session_id.clone(),
            step_index: i64::from(entry.step_index),
            model: entry.model.clone(),
            duration_ms: u64_to_i64("trace.duration_ms", entry.duration_ms)?,
            stop_reason_json,
            input_tokens: u64_to_i64("trace.usage.input_tokens", entry.usage.input_tokens)?,
            output_tokens: u64_to_i64("trace.usage.output_tokens", entry.usage.output_tokens)?,
            cache_read_tokens: opt_u64_to_i64(
                "trace.usage.cache_read_tokens",
                entry.usage.cache_read_tokens,
            )?,
            cache_creation_tokens: opt_u64_to_i64(
                "trace.usage.cache_creation_tokens",
                entry.usage.cache_creation_tokens,
            )?,
            reasoning_tokens: opt_u64_to_i64(
                "trace.usage.reasoning_tokens",
                entry.usage.reasoning_tokens,
            )?,
            total_tokens: opt_u64_to_i64("trace.usage.total_tokens", entry.usage.total_tokens)?,
            tool_calls_json,
            created_at_ms: entry.created_at_ms,
            turn_seq: u64_to_i64("trace.turn_seq", entry.turn_seq)?,
            run_id: entry.run_id.clone(),
            status: entry.status.as_str(),
            // 错误文本可能内联上游返回的凭据或带签名 URL，落盘前同规则脱敏。
            error: entry
                .error
                .as_deref()
                .map(|text| redact::redact_text(text, 0)),
            first_token_ms: opt_u64_to_i64("trace.first_token_ms", entry.first_token_ms)?,
            model_duration_ms: opt_u64_to_i64("trace.model_duration_ms", entry.model_duration_ms)?,
        });
    }
    Ok(prepared)
}

fn decode_trace_row(raw: RawTraceRow) -> Result<TraceEntry, CoreError> {
    let step_index = i64_to_u32("traces.step_index", raw.step_index)?;
    let duration_ms = i64_to_u64("traces.duration_ms", raw.duration_ms)?;
    let stop_reason: Option<StopReason> = raw
        .stop_reason_json
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|err| CoreError::Storage {
            message: format!("反序列化 Trace `{}` stop_reason 失败: {err}", raw.id),
        })?;
    let tool_calls: Vec<TraceToolRecord> =
        serde_json::from_str(&raw.tool_calls_json).map_err(|err| CoreError::Storage {
            message: format!("反序列化 Trace `{}` tool_calls 失败: {err}", raw.id),
        })?;
    let usage = TokenUsage {
        input_tokens: i64_to_u64("traces.input_tokens", raw.input_tokens)?,
        output_tokens: i64_to_u64("traces.output_tokens", raw.output_tokens)?,
        cache_read_tokens: raw
            .cache_read_tokens
            .map(|v| i64_to_u64("traces.cache_read_tokens", v))
            .transpose()?,
        cache_creation_tokens: raw
            .cache_creation_tokens
            .map(|v| i64_to_u64("traces.cache_creation_tokens", v))
            .transpose()?,
        reasoning_tokens: raw
            .reasoning_tokens
            .map(|v| i64_to_u64("traces.reasoning_tokens", v))
            .transpose()?,
        total_tokens: raw
            .total_tokens
            .map(|v| i64_to_u64("traces.total_tokens", v))
            .transpose()?,
    };
    let status = TraceStepStatus::parse(&raw.status).ok_or_else(|| CoreError::Storage {
        message: format!(
            "Trace `{}` 的 status 取值 `{}` 无法识别",
            raw.id, raw.status
        ),
    })?;
    let turn_seq = i64_to_u64("traces.turn_seq", raw.turn_seq)?;
    let first_token_ms = raw
        .first_token_ms
        .map(|v| i64_to_u64("traces.first_token_ms", v))
        .transpose()?;
    let model_duration_ms = raw
        .model_duration_ms
        .map(|v| i64_to_u64("traces.model_duration_ms", v))
        .transpose()?;
    Ok(TraceEntry {
        id: raw.id,
        session_id: raw.session_id,
        run_id: raw.run_id,
        turn_seq,
        step_index,
        status,
        error: raw.error,
        model: raw.model,
        duration_ms,
        first_token_ms,
        model_duration_ms,
        stop_reason,
        usage,
        tool_calls,
        created_at_ms: raw.created_at_ms,
    })
}

fn validate_non_empty(field: &str, value: &str) -> Result<(), CoreError> {
    if value.trim().is_empty() {
        return Err(CoreError::InvalidInput {
            message: format!("{field} 不能为空或纯空白"),
        });
    }
    Ok(())
}

fn validate_optional_workspace_root(workspace_root: Option<&str>) -> Result<(), CoreError> {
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

fn u64_to_i64(field: &str, value: u64) -> Result<i64, CoreError> {
    i64::try_from(value).map_err(|_| CoreError::InvalidInput {
        message: format!("{field} ({value}) 超出 SQLite INTEGER 最大值 i64::MAX"),
    })
}

fn opt_u64_to_i64(field: &str, value: Option<u64>) -> Result<Option<i64>, CoreError> {
    value.map(|v| u64_to_i64(field, v)).transpose()
}

fn i64_to_u64(field: &str, value: i64) -> Result<u64, CoreError> {
    u64::try_from(value).map_err(|_| CoreError::Storage {
        message: format!("数据库字段 {field} 包含非法负值 {value}"),
    })
}

fn i64_to_u32(field: &str, value: i64) -> Result<u32, CoreError> {
    u32::try_from(value).map_err(|_| CoreError::Storage {
        message: format!("数据库字段 {field} 超出 u32 范围: {value}"),
    })
}

fn role_to_str(role: Role) -> &'static str {
    match role {
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    }
}

#[cfg(test)]
mod tests {
    use agent_core::{
        ContentBlock, CoreError, Message, Role, SessionRecord, Storage, StoredMessage, TokenUsage,
        ToolOutput, ToolResultContent, TraceEntry, TraceStepStatus, TraceToolRecord,
        TraceToolStatus,
    };
    use serde_json::json;

    use super::{SqliteStorage, i64_to_u32, i64_to_u64, role_to_str, u64_to_i64};

    #[test]
    fn open_rejects_empty_blank_and_memory_paths_and_debug_works() {
        assert!(matches!(
            SqliteStorage::open(""),
            Err(CoreError::InvalidInput { .. })
        ));
        assert!(matches!(
            SqliteStorage::open("   "),
            Err(CoreError::InvalidInput { .. })
        ));
        assert!(matches!(
            SqliteStorage::open(":memory:"),
            Err(CoreError::InvalidInput { .. })
        ));

        let mem = SqliteStorage::open_in_memory().expect("打开内存库失败");
        let dbg = format!("{mem:?}");
        assert!(dbg.contains("SqliteStorage"));
        assert!(dbg.contains(":memory:"));
    }

    #[test]
    fn integer_bounds_and_role_mapping_helpers() {
        assert_eq!(u64_to_i64("seq", 0).expect("0 合法"), 0);
        assert_eq!(
            u64_to_i64("seq", i64::MAX as u64).expect("i64::MAX 合法"),
            i64::MAX
        );
        assert!(matches!(
            u64_to_i64("seq", (i64::MAX as u64) + 1),
            Err(CoreError::InvalidInput { .. })
        ));

        assert_eq!(i64_to_u64("col", 42).expect("正数合法"), 42);
        assert!(matches!(
            i64_to_u64("col", -1),
            Err(CoreError::Storage { .. })
        ));

        assert_eq!(
            i64_to_u32("step", u32::MAX as i64).expect("u32::MAX 合法"),
            u32::MAX
        );
        assert!(matches!(
            i64_to_u32("step", -1),
            Err(CoreError::Storage { .. })
        ));
        assert!(matches!(
            i64_to_u32("step", i64::from(u32::MAX) + 1),
            Err(CoreError::Storage { .. })
        ));

        assert_eq!(role_to_str(Role::User), "user");
        assert_eq!(role_to_str(Role::Assistant), "assistant");
        assert_eq!(role_to_str(Role::Tool), "tool");
    }

    #[tokio::test]
    async fn in_memory_storage_roundtrip_and_validation_errors() {
        let storage = SqliteStorage::open_in_memory().expect("打开内存库失败");
        storage
            .create_session(SessionRecord {
                id: "s-mem".into(),
                title: "内存会话".into(),
                model: Some("gpt-5".into()),
                workspace_root: None,
                created_at_ms: 10,
                updated_at_ms: 10,
            })
            .await
            .expect("创建内存会话失败");

        storage
            .append_messages(
                "s-mem",
                &[StoredMessage {
                    id: "m1".into(),
                    session_id: "s-mem".into(),
                    seq: 0,
                    message: Message {
                        role: Role::User,
                        content: vec![ContentBlock::Text {
                            text: "ping".into(),
                        }],
                    },
                    created_at_ms: 20,
                }],
            )
            .await
            .expect("写入内存消息失败");

        // 空 message.id 与空 trace.id 以及工具耗时越界都应返回 InvalidInput。
        assert!(matches!(
            storage
                .append_messages(
                    "s-mem",
                    &[StoredMessage {
                        id: "  ".into(),
                        session_id: "s-mem".into(),
                        seq: 1,
                        message: Message {
                            role: Role::User,
                            content: vec![],
                        },
                        created_at_ms: 21,
                    }]
                )
                .await,
            Err(CoreError::InvalidInput { .. })
        ));

        assert!(matches!(
            storage
                .append_traces(
                    "s-mem",
                    &[TraceEntry {
                        run_id: String::new(),
                        turn_seq: 0,
                        status: TraceStepStatus::Completed,
                        error: None,
                        id: "".into(),
                        session_id: "s-mem".into(),
                        step_index: 0,
                        model: None,
                        duration_ms: 1,
                        first_token_ms: None,
                        model_duration_ms: None,
                        stop_reason: None,
                        usage: TokenUsage::default(),
                        tool_calls: Vec::new(),
                        created_at_ms: 22,
                    }]
                )
                .await,
            Err(CoreError::InvalidInput { .. })
        ));

        assert!(matches!(
            storage
                .append_traces(
                    "s-mem",
                    &[TraceEntry {
                        run_id: String::new(),
                        turn_seq: 0,
                        status: TraceStepStatus::Completed,
                        error: None,
                        id: "tr-bad-call-dur".into(),
                        session_id: "s-mem".into(),
                        step_index: 0,
                        model: None,
                        duration_ms: 1,
                        first_token_ms: None,
                        model_duration_ms: None,
                        stop_reason: None,
                        usage: TokenUsage::default(),
                        tool_calls: vec![TraceToolRecord {
                            tool_use_id: "tu1".into(),
                            tool_name: "t".into(),
                            arguments: json!({}),
                            output: ToolOutput {
                                content: vec![ToolResultContent::Text("x".into())],
                                is_error: false,
                            },
                            duration_ms: u64::MAX,
                            status: TraceToolStatus::Completed,
                        }],
                        created_at_ms: 22,
                    }]
                )
                .await,
            Err(CoreError::InvalidInput { .. })
        ));

        let loaded = storage.load_messages("s-mem").await.expect("读消息失败");
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, "m1");

        // rename_session 与 delete_session 入参校验及内存库闭环。
        assert!(matches!(
            storage.rename_session("  ", "合法标题").await,
            Err(CoreError::InvalidInput { .. })
        ));
        assert!(matches!(
            storage.rename_session("s-mem", "   ").await,
            Err(CoreError::InvalidInput { .. })
        ));
        assert!(matches!(
            storage.delete_session("").await,
            Err(CoreError::InvalidInput { .. })
        ));
        assert_eq!(
            storage
                .rename_session("missing", "标题")
                .await
                .expect("重命名不存在会话不应报错"),
            None
        );

        let before = storage
            .get_session("s-mem")
            .await
            .expect("读取 s-mem 失败")
            .expect("s-mem 应存在");
        let renamed = storage
            .rename_session("s-mem", "改名后的内存会话")
            .await
            .expect("重命名 s-mem 失败")
            .expect("应返回更新记录");
        assert_eq!(renamed.title, "改名后的内存会话");
        assert_eq!(
            renamed.updated_at_ms, before.updated_at_ms,
            "重命名不得改变 updated_at_ms"
        );

        // update_session_workspace 入参校验与不改 updated_at_ms 语义。
        assert!(matches!(
            storage
                .update_session_workspace("  ", Some("/work/repo"))
                .await,
            Err(CoreError::InvalidInput { .. })
        ));
        assert!(matches!(
            storage.update_session_workspace("s-mem", Some("   ")).await,
            Err(CoreError::InvalidInput { .. })
        ));
        assert!(matches!(
            storage
                .update_session_workspace("s-mem", Some("/bad\0ws"))
                .await,
            Err(CoreError::InvalidInput { .. })
        ));
        assert_eq!(
            storage
                .update_session_workspace("missing", Some("/work/repo"))
                .await
                .expect("更新不存在会话不应报错"),
            None
        );
        let bound = storage
            .update_session_workspace("s-mem", Some("/work/repo"))
            .await
            .expect("绑定工作区失败")
            .expect("应返回更新记录");
        assert_eq!(bound.workspace_root.as_deref(), Some("/work/repo"));
        assert_eq!(
            bound.updated_at_ms, before.updated_at_ms,
            "绑定工作区不得改变 updated_at_ms"
        );
        let unbound = storage
            .update_session_workspace("s-mem", None)
            .await
            .expect("解除工作区绑定失败")
            .expect("应返回更新记录");
        assert_eq!(unbound.workspace_root, None);
        assert_eq!(unbound.updated_at_ms, before.updated_at_ms);

        assert!(
            storage
                .delete_session("s-mem")
                .await
                .expect("首次删除 s-mem 应成功")
        );
        assert!(
            !storage
                .delete_session("s-mem")
                .await
                .expect("重复删除 s-mem 应幂等返回 false")
        );
        assert!(
            storage
                .load_messages("s-mem")
                .await
                .expect("删除后查消息应为空")
                .is_empty()
        );
    }

    #[tokio::test]
    async fn corrupted_db_rows_return_storage_error_without_panicking() {
        let storage = SqliteStorage::open_in_memory().expect("打开内存库失败");
        storage
            .create_session(SessionRecord {
                id: "corrupt".into(),
                title: "损坏行测试".into(),
                model: None,
                workspace_root: None,
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .expect("创建会话失败");

        // 直接注入非法 message_json 与非法 trace stop_reason_json。
        {
            let guard = storage.conn.lock().await;
            guard
                .execute(
                    "INSERT INTO messages (id, session_id, seq, role, message_json, created_at_ms)
                     VALUES ('bad-m', 'corrupt', 0, 'user', '{not-json', 2)",
                    [],
                )
                .expect("注入损坏消息失败");
            guard
                .execute(
                    "INSERT INTO traces (
                        id, session_id, step_index, model, duration_ms, stop_reason_json,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        reasoning_tokens, total_tokens, tool_calls_json, created_at_ms,
                        turn_seq, run_id, status
                     ) VALUES ('bad-t', 'corrupt', -1, NULL, 10, NULL, 1, 1, NULL, NULL, NULL, NULL, '[]', 3,
                               0, 'r', 'completed')",
                    [],
                )
                .expect("注入损坏 Trace 失败");
        }

        assert!(matches!(
            storage.load_messages("corrupt").await,
            Err(CoreError::Storage { .. })
        ));
        assert!(matches!(
            storage.load_traces("corrupt").await,
            Err(CoreError::Storage { .. })
        ));
    }
}
