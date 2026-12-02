//! `SqliteStorage`：`agent_core::Storage` 的单文件 SQLite 实现。

use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use agent_core::{
    BoxFuture, CoreError, Message, Role, SessionRecord, StopReason, Storage, StoredMessage,
    TokenUsage, TraceEntry, TraceToolRecord,
};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

use crate::error::{invalid_input, json_err, sqlite_err, storage};
use crate::redact::redact_tool_record;
use crate::schema;

/// 单文件 SQLite 存储。
///
/// 每个实例持有一条连接，由互斥锁串行化同一实例内的访问；同一文件可被多个实例
/// （或多个进程）同时打开，跨连接并发依赖 WAL 与 `busy_timeout` 协调。
pub struct SqliteStorage {
    conn: Arc<Mutex<Connection>>,
    location: String,
}

impl fmt::Debug for SqliteStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SqliteStorage")
            .field("location", &self.location)
            .finish_non_exhaustive()
    }
}

impl SqliteStorage {
    /// 打开（不存在则创建）单文件数据库，执行 PRAGMA 初始化与 Schema 迁移。
    ///
    /// 数据库 `user_version` 高于 [`crate::CURRENT_SCHEMA_VERSION`] 时返回 `CoreError::Storage`，且不改动文件。
    pub fn open(path: impl AsRef<Path>) -> Result<Self, CoreError> {
        let path = path.as_ref();
        let mut conn = Connection::open(path).map_err(sqlite_err("打开数据库文件失败"))?;
        schema::initialize(&mut conn, true)?;
        Ok(Self::from_conn(conn, path.display().to_string()))
    }

    /// 打开进程内的内存数据库（不启用 WAL，实例释放即丢弃），用于测试与临时会话。
    pub fn open_in_memory() -> Result<Self, CoreError> {
        let mut conn = Connection::open_in_memory().map_err(sqlite_err("打开内存数据库失败"))?;
        schema::initialize(&mut conn, false)?;
        Ok(Self::from_conn(conn, ":memory:".to_owned()))
    }

    fn from_conn(conn: Connection, location: String) -> Self {
        Self {
            conn: Arc::new(Mutex::new(conn)),
            location,
        }
    }

    /// 在阻塞线程池上持锁执行一次数据库操作。
    ///
    /// `job` 第二个参数是“调用方已放弃”标志：调用方 Future 在任务完成前被丢弃（内核对首批写入
    /// 做取消竞速）时置位，写方法据此在 COMMIT 前回滚，与内核“取消即未落盘”的处理保持一致。
    /// 若丢弃恰好发生在 COMMIT 之后、Future 观察到完成之前，这批写入仍会保留；该窗口只有
    /// 一次线程切换的长度，而锁等待（最长 `busy_timeout` 5 秒）期间的取消都会回滚。
    async fn run<T, F>(&self, job: F) -> Result<T, CoreError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection, &AtomicBool) -> Result<T, CoreError> + Send + 'static,
    {
        self.run_prepared(|| Ok(()), move |conn, (), flag| job(conn, flag))
            .await
    }

    /// 同 [`Self::run`]，但先在阻塞线程上、拿连接锁之前执行 `prepare`。
    ///
    /// 用于脱敏与序列化这类只占 CPU 的预处理：大段工具输出不会在持锁期间挡住同一实例的其他操作。
    async fn run_prepared<P, T, G, F>(&self, prepare: G, job: F) -> Result<T, CoreError>
    where
        P: Send + 'static,
        T: Send + 'static,
        G: FnOnce() -> Result<P, CoreError> + Send + 'static,
        F: FnOnce(&mut Connection, P, &AtomicBool) -> Result<T, CoreError> + Send + 'static,
    {
        let conn = Arc::clone(&self.conn);
        let abandoned = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&abandoned);
        let task = move || {
            let prepared = prepare()?;
            // 持锁线程 panic 时未提交的事务已随 `Transaction` 析构回滚，连接仍可安全复用。
            let mut guard = conn.lock().unwrap_or_else(PoisonError::into_inner);
            job(&mut guard, prepared, &flag)
        };
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                let mut marker = AbandonOnDrop {
                    flag: abandoned,
                    armed: true,
                };
                let joined = handle.spawn_blocking(task).await;
                marker.armed = false;
                joined.map_err(|err| storage(format!("后台存储任务异常终止: {err}")))?
            }
            // 同步执行在同一次 poll 内完成，不存在被丢弃的中间态。
            Err(_) => task(),
        }
    }
}

/// 调用方 Future 在后台任务完成前被丢弃时置位“已放弃”标志。
struct AbandonOnDrop {
    flag: Arc<AtomicBool>,
    armed: bool,
}

impl Drop for AbandonOnDrop {
    fn drop(&mut self) {
        if self.armed {
            self.flag.store(true, Ordering::SeqCst);
        }
    }
}

/// 调用方已放弃时不提交：返回的 `Cancelled` 无人接收，事务随 `tx` 析构回滚。
fn commit_unless_abandoned(
    tx: rusqlite::Transaction<'_>,
    abandoned: &AtomicBool,
    context: &'static str,
) -> Result<(), CoreError> {
    if abandoned.load(Ordering::SeqCst) {
        return Err(CoreError::Cancelled);
    }
    tx.commit().map_err(sqlite_err(context))
}

fn require_session_id(session_id: &str) -> Result<(), CoreError> {
    if session_id.trim().is_empty() {
        return Err(invalid_input("session_id 不能为空白"));
    }
    Ok(())
}

fn to_i64(value: u64, field: &str) -> Result<i64, CoreError> {
    i64::try_from(value).map_err(|_| invalid_input(format!("{field} = {value} 超出 i64::MAX")))
}

fn opt_to_i64(value: Option<u64>, field: &str) -> Result<Option<i64>, CoreError> {
    value.map(|v| to_i64(v, field)).transpose()
}

fn from_i64(value: i64, field: &str) -> Result<u64, CoreError> {
    u64::try_from(value).map_err(|_| storage(format!("数据损坏：{field} = {value} 为负数")))
}

fn opt_from_i64(value: Option<i64>, field: &str) -> Result<Option<u64>, CoreError> {
    value.map(|v| from_i64(v, field)).transpose()
}

fn check_batch_owner(
    session_id: &str,
    item_session_id: &str,
    item_id: &str,
) -> Result<(), CoreError> {
    if item_session_id != session_id {
        return Err(invalid_input(format!(
            "记录 {item_id} 的 session_id 与批次 session_id 不一致"
        )));
    }
    Ok(())
}

fn role_name(role: Role) -> &'static str {
    match role {
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    }
}

struct MessageRow {
    id: String,
    seq: i64,
    role: &'static str,
    message: Message,
    created_at_ms: i64,
}

struct TraceRow {
    id: String,
    step_index: u32,
    model: Option<String>,
    duration_ms: i64,
    stop_reason: Option<StopReason>,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: Option<i64>,
    cache_creation_tokens: Option<i64>,
    reasoning_tokens: Option<i64>,
    total_tokens: Option<i64>,
    tool_calls: Vec<TraceToolRecord>,
    created_at_ms: i64,
}

impl TraceRow {
    fn validate(entry: &TraceEntry) -> Result<Self, CoreError> {
        Ok(Self {
            id: entry.id.clone(),
            step_index: entry.step_index,
            model: entry.model.clone(),
            duration_ms: to_i64(entry.duration_ms, "duration_ms")?,
            stop_reason: entry.stop_reason.clone(),
            input_tokens: to_i64(entry.usage.input_tokens, "input_tokens")?,
            output_tokens: to_i64(entry.usage.output_tokens, "output_tokens")?,
            cache_read_tokens: opt_to_i64(entry.usage.cache_read_tokens, "cache_read_tokens")?,
            cache_creation_tokens: opt_to_i64(
                entry.usage.cache_creation_tokens,
                "cache_creation_tokens",
            )?,
            reasoning_tokens: opt_to_i64(entry.usage.reasoning_tokens, "reasoning_tokens")?,
            total_tokens: opt_to_i64(entry.usage.total_tokens, "total_tokens")?,
            tool_calls: entry.tool_calls.clone(),
            created_at_ms: entry.created_at_ms,
        })
    }
}

fn session_from_row(row: &Row<'_>) -> rusqlite::Result<SessionRecord> {
    Ok(SessionRecord {
        id: row.get(0)?,
        title: row.get(1)?,
        model: row.get(2)?,
        created_at_ms: row.get(3)?,
        updated_at_ms: row.get(4)?,
    })
}

/// 在同一事务内把会话 `updated_at_ms` 推进到批内最新时间戳（只增不减）。
fn touch_session(
    tx: &rusqlite::Transaction<'_>,
    session_id: &str,
    batch_max_created_at_ms: i64,
) -> Result<(), CoreError> {
    tx.execute(
        "UPDATE sessions SET updated_at_ms = MAX(updated_at_ms, ?2) WHERE id = ?1",
        params![session_id, batch_max_created_at_ms],
    )
    .map_err(sqlite_err("更新会话 updated_at_ms 失败"))?;
    Ok(())
}

impl Storage for SqliteStorage {
    fn create_session(&self, session: SessionRecord) -> BoxFuture<'_, Result<(), CoreError>> {
        Box::pin(async move {
            require_session_id(&session.id)?;
            self.run(move |conn, _| {
                conn.execute(
                    "INSERT INTO sessions (id, title, model, created_at_ms, updated_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        session.id,
                        session.title,
                        session.model,
                        session.created_at_ms,
                        session.updated_at_ms
                    ],
                )
                .map_err(sqlite_err("创建会话失败"))?;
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
            require_session_id(session_id)?;
            let session_id = session_id.to_owned();
            self.run(move |conn, _| {
                conn.query_row(
                    "SELECT id, title, model, created_at_ms, updated_at_ms
                     FROM sessions WHERE id = ?1",
                    params![session_id],
                    session_from_row,
                )
                .optional()
                .map_err(sqlite_err("读取会话失败"))
            })
            .await
        })
    }

    fn list_sessions(&self) -> BoxFuture<'_, Result<Vec<SessionRecord>, CoreError>> {
        Box::pin(self.run(|conn, _| {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT id, title, model, created_at_ms, updated_at_ms FROM sessions
                     ORDER BY updated_at_ms DESC, created_at_ms DESC, id ASC",
                )
                .map_err(sqlite_err("准备会话列表查询失败"))?;
            let rows = stmt
                .query_map([], session_from_row)
                .map_err(sqlite_err("查询会话列表失败"))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .map_err(sqlite_err("读取会话列表失败"))
        }))
    }

    fn append_messages<'a>(
        &'a self,
        session_id: &'a str,
        messages: &'a [StoredMessage],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            require_session_id(session_id)?;
            let rows = messages
                .iter()
                .map(|m| {
                    check_batch_owner(session_id, &m.session_id, &m.id)?;
                    Ok(MessageRow {
                        id: m.id.clone(),
                        seq: to_i64(m.seq, "seq")?,
                        role: role_name(m.message.role),
                        message: m.message.clone(),
                        created_at_ms: m.created_at_ms,
                    })
                })
                .collect::<Result<Vec<_>, CoreError>>()?;
            let Some(batch_max) = rows.iter().map(|r| r.created_at_ms).max() else {
                return Ok(());
            };
            let session_id = session_id.to_owned();
            self.run(move |conn, abandoned| {
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(sqlite_err("开启消息写入事务失败"))?;
                {
                    let mut stmt = tx
                        .prepare_cached(
                            "INSERT INTO messages (id, session_id, seq, role, message_json, created_at_ms)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        )
                        .map_err(sqlite_err("准备消息写入语句失败"))?;
                    for row in &rows {
                        let json = serde_json::to_string(&row.message)
                            .map_err(json_err("序列化消息失败"))?;
                        stmt.execute(params![
                            row.id,
                            session_id,
                            row.seq,
                            row.role,
                            json,
                            row.created_at_ms
                        ])
                        .map_err(sqlite_err("写入消息失败（会话不存在或 id/seq 冲突）"))?;
                    }
                }
                touch_session(&tx, &session_id, batch_max)?;
                commit_unless_abandoned(tx, abandoned, "提交消息写入事务失败")
            })
            .await
        })
    }

    fn load_messages<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<StoredMessage>, CoreError>> {
        Box::pin(async move {
            require_session_id(session_id)?;
            let session_id = session_id.to_owned();
            self.run(move |conn, _| {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT id, session_id, seq, message_json, created_at_ms FROM messages
                         WHERE session_id = ?1 ORDER BY seq ASC",
                    )
                    .map_err(sqlite_err("准备消息查询失败"))?;
                let raw = stmt
                    .query_map(params![session_id], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, i64>(2)?,
                            row.get::<_, String>(3)?,
                            row.get::<_, i64>(4)?,
                        ))
                    })
                    .map_err(sqlite_err("查询消息失败"))?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(sqlite_err("读取消息失败"))?;
                raw.into_iter()
                    .map(|(id, session_id, seq, json, created_at_ms)| {
                        Ok(StoredMessage {
                            id,
                            session_id,
                            seq: from_i64(seq, "seq")?,
                            message: serde_json::from_str(&json)
                                .map_err(json_err("反序列化消息失败"))?,
                            created_at_ms,
                        })
                    })
                    .collect()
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
            require_session_id(session_id)?;
            let rows = entries
                .iter()
                .map(|entry| {
                    check_batch_owner(session_id, &entry.session_id, &entry.id)?;
                    TraceRow::validate(entry)
                })
                .collect::<Result<Vec<_>, CoreError>>()?;
            let Some(batch_max) = rows.iter().map(|r| r.created_at_ms).max() else {
                return Ok(());
            };
            let session_id = session_id.to_owned();
            // 脱敏与序列化放在阻塞线程上、拿连接锁之前，既不占异步工作线程也不延长持锁时间。
            let prepare = move || {
                let prepared = rows
                    .iter()
                    .map(|row| {
                        let redacted: Vec<TraceToolRecord> =
                            row.tool_calls.iter().map(redact_tool_record).collect();
                        let tool_calls_json = serde_json::to_string(&redacted)
                            .map_err(json_err("序列化 Trace 工具调用失败"))?;
                        let stop_reason_json = row
                            .stop_reason
                            .as_ref()
                            .map(serde_json::to_string)
                            .transpose()
                            .map_err(json_err("序列化 stop_reason 失败"))?;
                        Ok((tool_calls_json, stop_reason_json))
                    })
                    .collect::<Result<Vec<_>, CoreError>>()?;
                Ok((rows, prepared))
            };
            self.run_prepared(prepare, move |conn, (rows, prepared), abandoned| {
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(sqlite_err("开启 Trace 写入事务失败"))?;
                {
                    let mut stmt = tx
                        .prepare_cached(
                            "INSERT INTO traces (
                                id, session_id, step_index, model, duration_ms, stop_reason_json,
                                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                                reasoning_tokens, total_tokens, tool_calls_json, created_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                        )
                        .map_err(sqlite_err("准备 Trace 写入语句失败"))?;
                    for (row, (tool_calls_json, stop_reason_json)) in rows.iter().zip(&prepared) {
                        stmt.execute(params![
                            row.id,
                            session_id,
                            row.step_index,
                            row.model,
                            row.duration_ms,
                            stop_reason_json,
                            row.input_tokens,
                            row.output_tokens,
                            row.cache_read_tokens,
                            row.cache_creation_tokens,
                            row.reasoning_tokens,
                            row.total_tokens,
                            tool_calls_json,
                            row.created_at_ms
                        ])
                        .map_err(sqlite_err("写入 Trace 失败（会话不存在或 id 冲突）"))?;
                    }
                }
                touch_session(&tx, &session_id, batch_max)?;
                commit_unless_abandoned(tx, abandoned, "提交 Trace 写入事务失败")
            })
            .await
        })
    }

    fn load_traces<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TraceEntry>, CoreError>> {
        Box::pin(async move {
            require_session_id(session_id)?;
            let session_id = session_id.to_owned();
            self.run(move |conn, _| {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT id, session_id, step_index, model, duration_ms, stop_reason_json,
                                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                                reasoning_tokens, total_tokens, tool_calls_json, created_at_ms
                         FROM traces WHERE session_id = ?1
                         ORDER BY step_index ASC, created_at_ms ASC, id ASC",
                    )
                    .map_err(sqlite_err("准备 Trace 查询失败"))?;
                let raw = stmt
                    .query_map(params![session_id], |row| {
                        Ok(RawTrace {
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
                        })
                    })
                    .map_err(sqlite_err("查询 Trace 失败"))?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(sqlite_err("读取 Trace 失败"))?;
                raw.into_iter().map(RawTrace::into_entry).collect()
            })
            .await
        })
    }
}

struct RawTrace {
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
}

impl RawTrace {
    fn into_entry(self) -> Result<TraceEntry, CoreError> {
        let step_index = u32::try_from(self.step_index)
            .map_err(|_| storage(format!("数据损坏：step_index = {} 越界", self.step_index)))?;
        let stop_reason = self
            .stop_reason_json
            .as_deref()
            .map(serde_json::from_str::<StopReason>)
            .transpose()
            .map_err(json_err("反序列化 stop_reason 失败"))?;
        Ok(TraceEntry {
            id: self.id,
            session_id: self.session_id,
            step_index,
            model: self.model,
            duration_ms: from_i64(self.duration_ms, "duration_ms")?,
            stop_reason,
            usage: TokenUsage {
                input_tokens: from_i64(self.input_tokens, "input_tokens")?,
                output_tokens: from_i64(self.output_tokens, "output_tokens")?,
                cache_read_tokens: opt_from_i64(self.cache_read_tokens, "cache_read_tokens")?,
                cache_creation_tokens: opt_from_i64(
                    self.cache_creation_tokens,
                    "cache_creation_tokens",
                )?,
                reasoning_tokens: opt_from_i64(self.reasoning_tokens, "reasoning_tokens")?,
                total_tokens: opt_from_i64(self.total_tokens, "total_tokens")?,
            },
            tool_calls: serde_json::from_str(&self.tool_calls_json)
                .map_err(json_err("反序列化 Trace 工具调用失败"))?,
            created_at_ms: self.created_at_ms,
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use agent_core::{ContentBlock, ToolOutput, ToolResultContent};
    use serde_json::json;

    fn session(id: &str) -> SessionRecord {
        SessionRecord {
            id: id.to_owned(),
            title: "t".to_owned(),
            model: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        }
    }

    fn message(session_id: &str, seq: u64, role: Role) -> StoredMessage {
        StoredMessage {
            id: format!("{session_id}:{seq}"),
            session_id: session_id.to_owned(),
            seq,
            message: Message {
                role,
                content: vec![ContentBlock::Text {
                    text: "x".to_owned(),
                }],
            },
            created_at_ms: 10,
        }
    }

    /// 不在 tokio 运行时内时直接同步执行，`Storage` 仍可用。
    fn block_on<F: std::future::Future>(fut: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(fut)
    }

    #[test]
    fn works_without_a_tokio_runtime() {
        let storage = SqliteStorage::open_in_memory().unwrap();
        let mut fut = storage.create_session(session("s"));
        // 手动轮询：没有运行时上下文，`run` 走同步分支。
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);
        match fut.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(result) => result.unwrap(),
            std::task::Poll::Pending => panic!("无运行时时应同步完成"),
        }
        drop(fut);
        let mut list = storage.list_sessions();
        match list.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(result) => assert_eq!(result.unwrap().len(), 1),
            std::task::Poll::Pending => panic!("无运行时时应同步完成"),
        }
    }

    #[test]
    fn role_column_mirrors_serde_names() {
        for role in [Role::User, Role::Assistant, Role::Tool] {
            assert_eq!(
                serde_json::to_value(role).unwrap(),
                json!(role_name(role)),
                "role 列与 IR 序列化名一致"
            );
        }
        let storage = SqliteStorage::open_in_memory().unwrap();
        block_on(async {
            storage.create_session(session("s")).await.unwrap();
            storage
                .append_messages(
                    "s",
                    &[
                        message("s", 0, Role::Assistant),
                        message("s", 1, Role::Tool),
                    ],
                )
                .await
                .unwrap();
        });
        let conn = storage.conn.lock().unwrap();
        let roles: Vec<String> = conn
            .prepare("SELECT role FROM messages ORDER BY seq")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(roles, ["assistant", "tool"]);
    }

    #[test]
    fn trace_scalar_columns_are_split_out_and_redacted_json_is_stored() {
        let storage = SqliteStorage::open_in_memory().unwrap();
        let entry = TraceEntry {
            id: "tr".to_owned(),
            session_id: "s".to_owned(),
            step_index: 3,
            model: Some("m".to_owned()),
            duration_ms: 55,
            stop_reason: Some(StopReason::Other("custom".to_owned())),
            usage: TokenUsage {
                input_tokens: 7,
                output_tokens: 8,
                cache_read_tokens: None,
                cache_creation_tokens: Some(2),
                reasoning_tokens: None,
                total_tokens: Some(15),
            },
            tool_calls: vec![TraceToolRecord {
                tool_use_id: "tu".to_owned(),
                tool_name: "http".to_owned(),
                arguments: json!({ "api_key": "zzz", "url": "https://x/?q=1" }),
                output: ToolOutput {
                    content: vec![ToolResultContent::Text("done".to_owned())],
                    is_error: false,
                },
                duration_ms: 4,
            }],
            created_at_ms: 20,
        };
        block_on(async {
            storage.create_session(session("s")).await.unwrap();
            storage
                .append_traces("s", std::slice::from_ref(&entry))
                .await
                .unwrap();
        });
        {
            let conn = storage.conn.lock().unwrap();
            let scalars: (i64, i64, i64) = conn
                .query_row(
                    "SELECT step_index, duration_ms, input_tokens FROM traces",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap();
            assert_eq!(scalars, (3, 55, 7));
            let optional_tokens: (Option<i64>, Option<i64>, Option<i64>) = conn
                .query_row(
                    "SELECT cache_read_tokens, cache_creation_tokens, total_tokens FROM traces",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap();
            assert_eq!(optional_tokens, (None, Some(2), Some(15)));
            let (stop, tools): (Option<String>, String) = conn
                .query_row(
                    "SELECT stop_reason_json, tool_calls_json FROM traces",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            assert_eq!(
                stop.as_deref(),
                Some(r#"{"kind":"other","value":"custom"}"#)
            );
            assert!(!tools.contains("zzz"));
            assert!(tools.contains("[REDACTED]"));
        }
        let loaded = block_on(storage.load_traces("s")).unwrap();
        let mut expected = entry;
        expected.tool_calls[0].arguments =
            json!({ "api_key": "[REDACTED]", "url": "https://x/?q=1" });
        assert_eq!(loaded, vec![expected]);
    }

    #[test]
    fn corrupted_negative_columns_surface_as_storage_errors() {
        let storage = SqliteStorage::open_in_memory().unwrap();
        block_on(async {
            storage.create_session(session("s")).await.unwrap();
            storage
                .append_messages("s", &[message("s", 0, Role::User)])
                .await
                .unwrap();
        });
        storage
            .conn
            .lock()
            .unwrap()
            .execute("UPDATE messages SET seq = -5", [])
            .unwrap();
        let err = block_on(storage.load_messages("s")).unwrap_err();
        assert!(matches!(err, CoreError::Storage { .. }), "{err:?}");

        storage
            .conn
            .lock()
            .unwrap()
            .execute("UPDATE messages SET seq = 0, message_json = 'not json'", [])
            .unwrap();
        let err = block_on(storage.load_messages("s")).unwrap_err();
        assert!(matches!(err, CoreError::Storage { .. }), "{err:?}");
    }

    #[test]
    fn debug_output_shows_location_only() {
        let storage = SqliteStorage::open_in_memory().unwrap();
        assert_eq!(
            format!("{storage:?}"),
            "SqliteStorage { location: \":memory:\", .. }"
        );
    }
}
