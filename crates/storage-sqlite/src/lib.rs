#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]
//! 单文件 SQLite 会话与 Trace 存储插件（见 ADR-0008、ADR-0011、ADR-0012）。
//!
//! 实现 `agent_core::Storage` 全部异步方法：通过 `tokio::task::spawn_blocking`
//! 将同步 `rusqlite` I/O 卸载至阻塞线程池，使用 `BEGIN IMMEDIATE` 事务保证批量写入与
//! `sessions.updated_at_ms` 同步更新的原子性，并在 `append_traces` 与 `record_turn_outcome` 落盘前强制脱敏敏感信息。

mod attachment_cleanup;
mod attachments;
mod compactions;
mod costs;
mod messages;
mod redact;
mod schema;
mod sessions;
mod snapshots;
mod traces;
mod turn_outcomes;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use agent_core::{
    ApprovalMode, AttachmentCleanupReport, AttachmentContent, AttachmentMessageBuilder,
    AttachmentStatus, BoxFuture, CompactionRecord, CoreError, FileSnapshotRecord, NewAttachment,
    SessionAttachmentRecord, SessionRecord, Storage, StoredMessage, ToolOutput, TraceEntry,
    TurnOutcomeRecord, validate_new_attachments,
};
use rusqlite::Connection;
use serde_json::Value;
use tokio::sync::Mutex;

use crate::attachment_cleanup::cleanup_attachments_sync;
use crate::attachments::{
    BlobStorage, inspect_attachment_sync, list_session_attachments_sync, load_attachment_sync,
    persist_tool_attachment_sync, persist_user_message_with_attachments_sync,
};

use crate::compactions::{append_compaction_sync, load_compactions_sync, prepare_compaction};
use crate::costs::{load_all_session_costs_micro_usd_sync, load_session_cost_micro_usd_sync};
use crate::messages::{append_messages_sync, load_messages_sync, prepare_messages_batch};
use crate::sessions::{
    create_session_sync, delete_session_sync, get_session_sync, list_sessions_sync,
    rename_session_sync, update_session_approval_mode_sync, update_session_workspace_sync,
};
use crate::snapshots::{
    append_file_snapshots_sync, load_file_snapshots_from_sync, prepare_snapshots_batch,
    rewind_session_to_sync, u64_to_i64, validate_non_empty, validate_optional_workspace_root,
};
use crate::traces::{append_traces_sync, load_traces_sync, validate_traces_batch};
use crate::turn_outcomes::{
    load_turn_outcomes_sync, prepare_turn_outcome, record_turn_outcome_sync,
};

pub use crate::schema::CURRENT_SCHEMA_VERSION;

/// 对工具入参 JSON 深拷贝脱敏（敏感键整体替换、字符串值内联凭据清洗），委托给 `security-redact`。
#[must_use]
pub fn redact_tool_arguments(arguments: &Value) -> Value {
    security_redact::redact_json_value(arguments)
}

/// 对工具输出深拷贝脱敏：文本、`display_text` 与 `ToolImageRef` 字段清洗内联凭据，URL 图片清洗 userinfo 与敏感查询参数，残余 Base64 剥离为占位文本。
#[must_use]
pub fn redact_tool_output(output: &ToolOutput) -> ToolOutput {
    redact::redact_tool_output(output)
}

/// 基于单文件 SQLite 的 `agent_core::Storage` 实现。
///
/// 实例可安全克隆并在多线程异步运行时中并发共享；文件型数据库启用 WAL 与 5000ms 忙等待，
/// 允许多个独立 `SqliteStorage::open` 实例并发读写同一数据库文件。
#[derive(Clone)]
pub struct SqliteStorage {
    conn: Arc<Mutex<Connection>>,
    path: Option<PathBuf>,
    blobs: BlobStorage,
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
    /// 打开或创建单文件 SQLite 数据库，启用 WAL/外键并为空库建当前 Schema（默认 5000ms `busy_timeout`）。
    ///
    /// - 路径为空、纯空白或 `":memory:"` 返回 `CoreError::InvalidInput`；
    /// - 遇到无法打开的文件路径或非当前版本的 Schema（不迁移，须删库重建）返回 `CoreError::Storage`。
    pub fn open(path: impl AsRef<Path>) -> Result<Self, CoreError> {
        Self::open_with_busy_timeout(path, schema::BUSY_TIMEOUT_MS)
    }

    /// 打开或创建单文件 SQLite 数据库并显式指定 `busy_timeout`（毫秒，范围 `1..=i32::MAX`）；生产调用请使用 [`Self::open`]。
    pub fn open_with_busy_timeout(
        path: impl AsRef<Path>,
        busy_timeout_ms: u32,
    ) -> Result<Self, CoreError> {
        if busy_timeout_ms == 0 || i32::try_from(busy_timeout_ms).is_err() {
            return Err(CoreError::InvalidInput {
                message: format!(
                    "SQLite busy_timeout 必须在 1..={} 毫秒范围内，实际：{busy_timeout_ms}",
                    i32::MAX
                ),
            });
        }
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
        schema::configure_and_init_schema_with_busy_timeout(&mut conn, true, busy_timeout_ms)
            .map_err(|err| match err {
                CoreError::Storage { message } => CoreError::Storage {
                    message: format!("{message}（数据库文件：`{}`）", path_ref.display()),
                },
                other => other,
            })?;
        let blobs = BlobStorage::for_db_path(path_ref);
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            path: Some(path_ref.to_path_buf()),
            blobs,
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
            blobs: BlobStorage::in_memory(),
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
                create_session_sync(conn, &session)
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
            self.run_blocking("get_session", move |conn| get_session_sync(conn, &sid))
                .await
        })
    }

    fn list_sessions(&self) -> BoxFuture<'_, Result<Vec<SessionRecord>, CoreError>> {
        Box::pin(async move {
            self.run_blocking("list_sessions", |conn| list_sessions_sync(conn))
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
                append_messages_sync(conn, &sid, &prepared, batch_max_ts)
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
            self.run_blocking("load_messages", move |conn| load_messages_sync(conn, &sid))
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
                append_traces_sync(conn, &sid, &owned_entries)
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
            self.run_blocking("load_traces", move |conn| load_traces_sync(conn, &sid))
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
                rename_session_sync(conn, &sid, &new_title)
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
                update_session_workspace_sync(conn, &sid, ws.as_deref())
            })
            .await
        })
    }

    fn update_session_approval_mode<'a>(
        &'a self,
        session_id: &'a str,
        mode: ApprovalMode,
    ) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>> {
        Box::pin(async move {
            validate_non_empty("session_id", session_id)?;
            let sid = session_id.to_owned();
            self.run_blocking("update_session_approval_mode", move |conn| {
                update_session_approval_mode_sync(conn, &sid, mode)
            })
            .await
        })
    }

    fn delete_session<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Result<bool, CoreError>> {
        Box::pin(async move {
            validate_non_empty("session_id", session_id)?;
            let sid = session_id.to_owned();
            let blobs = self.blobs.clone();
            self.run_blocking("delete_session", move |conn| {
                delete_session_sync(conn, &blobs, &sid)
            })
            .await
        })
    }

    fn record_turn_outcome<'a>(
        &'a self,
        record: &'a TurnOutcomeRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            let prepared = prepare_turn_outcome(record)?;
            self.run_blocking("record_turn_outcome", move |conn| {
                record_turn_outcome_sync(conn, &prepared)
            })
            .await
        })
    }

    fn load_turn_outcomes<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TurnOutcomeRecord>, CoreError>> {
        Box::pin(async move {
            validate_non_empty("session_id", session_id)?;
            let sid = session_id.to_owned();
            self.run_blocking("load_turn_outcomes", move |conn| {
                load_turn_outcomes_sync(conn, &sid)
            })
            .await
        })
    }

    fn append_file_snapshots<'a>(
        &'a self,
        session_id: &'a str,
        snapshots: &'a [FileSnapshotRecord],
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            validate_non_empty("session_id", session_id)?;
            if snapshots.is_empty() {
                return Ok(());
            }
            let prepared = prepare_snapshots_batch(session_id, snapshots)?;
            let sid = session_id.to_owned();
            self.run_blocking("append_file_snapshots", move |conn| {
                append_file_snapshots_sync(conn, &sid, &prepared)
            })
            .await
        })
    }

    fn load_file_snapshots_from<'a>(
        &'a self,
        session_id: &'a str,
        from_turn_seq: u64,
    ) -> BoxFuture<'a, Result<Vec<FileSnapshotRecord>, CoreError>> {
        Box::pin(async move {
            validate_non_empty("session_id", session_id)?;
            let from_seq_i64 = u64_to_i64("from_turn_seq", from_turn_seq)?;
            let sid = session_id.to_owned();
            self.run_blocking("load_file_snapshots_from", move |conn| {
                load_file_snapshots_from_sync(conn, &sid, from_seq_i64)
            })
            .await
        })
    }

    fn append_compaction<'a>(
        &'a self,
        record: &'a CompactionRecord,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        Box::pin(async move {
            let prepared = prepare_compaction(record)?;
            self.run_blocking("append_compaction", move |conn| {
                append_compaction_sync(conn, &prepared)
            })
            .await
        })
    }

    fn load_compactions<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<CompactionRecord>, CoreError>> {
        Box::pin(async move {
            validate_non_empty("session_id", session_id)?;
            let sid = session_id.to_owned();
            self.run_blocking("load_compactions", move |conn| {
                load_compactions_sync(conn, &sid)
            })
            .await
        })
    }

    fn rewind_session_to<'a>(
        &'a self,
        session_id: &'a str,
        from_seq: u64,
        from_turn_seq: u64,
    ) -> BoxFuture<'a, Result<SessionRecord, CoreError>> {
        Box::pin(async move {
            validate_non_empty("session_id", session_id)?;
            let seq_i64 = u64_to_i64("from_seq", from_seq)?;
            let turn_seq_i64 = u64_to_i64("from_turn_seq", from_turn_seq)?;
            let sid = session_id.to_owned();
            let blobs = self.blobs.clone();
            self.run_blocking("rewind_session_to", move |conn| {
                rewind_session_to_sync(conn, &blobs, &sid, seq_i64, turn_seq_i64)
            })
            .await
        })
    }

    fn load_session_cost_micro_usd<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<u64>, CoreError>> {
        Box::pin(async move {
            validate_non_empty("session_id", session_id)?;
            let sid = session_id.to_owned();
            self.run_blocking("load_session_cost_micro_usd", move |conn| {
                load_session_cost_micro_usd_sync(conn, &sid)
            })
            .await
        })
    }

    fn load_all_session_costs_micro_usd(
        &self,
    ) -> BoxFuture<'_, Result<HashMap<String, u64>, CoreError>> {
        Box::pin(async move {
            self.run_blocking("load_all_session_costs_micro_usd", |conn| {
                load_all_session_costs_micro_usd_sync(conn)
            })
            .await
        })
    }

    fn persist_user_message_with_attachments<'a>(
        &'a self,
        session_id: &'a str,
        attachments: Vec<NewAttachment>,
        created_at_ms: i64,
        build_message: AttachmentMessageBuilder,
    ) -> BoxFuture<'a, Result<(StoredMessage, Vec<SessionAttachmentRecord>), CoreError>> {
        Box::pin(async move {
            validate_non_empty("session_id", session_id)?;
            let validated = validate_new_attachments(&attachments)?;
            let sid = session_id.to_owned();
            let blobs = self.blobs.clone();
            self.run_blocking("persist_user_message_with_attachments", move |conn| {
                persist_user_message_with_attachments_sync(
                    conn,
                    &blobs,
                    &sid,
                    attachments,
                    validated,
                    created_at_ms,
                    build_message,
                )
            })
            .await
        })
    }

    fn persist_tool_attachment<'a>(
        &'a self,
        session_id: &'a str,
        message_seq: u64,
        attachment: NewAttachment,
        created_at_ms: i64,
    ) -> BoxFuture<'a, Result<SessionAttachmentRecord, CoreError>> {
        Box::pin(async move {
            validate_non_empty("session_id", session_id)?;
            let sid = session_id.to_owned();
            let blobs = self.blobs.clone();
            self.run_blocking("persist_tool_attachment", move |conn| {
                persist_tool_attachment_sync(
                    conn,
                    &blobs,
                    &sid,
                    message_seq,
                    attachment,
                    created_at_ms,
                )
            })
            .await
        })
    }

    fn list_session_attachments<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<SessionAttachmentRecord>, CoreError>> {
        Box::pin(async move {
            validate_non_empty("session_id", session_id)?;
            let sid = session_id.to_owned();
            self.run_blocking("list_session_attachments", move |conn| {
                list_session_attachments_sync(conn, &sid)
            })
            .await
        })
    }

    fn inspect_attachment<'a>(
        &'a self,
        session_id: &'a str,
        attachment_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<AttachmentStatus>, CoreError>> {
        Box::pin(async move {
            validate_non_empty("session_id", session_id)?;
            validate_non_empty("attachment_id", attachment_id)?;
            let sid = session_id.to_owned();
            let aid = attachment_id.to_owned();
            let blobs = self.blobs.clone();
            self.run_blocking("inspect_attachment", move |conn| {
                inspect_attachment_sync(conn, &blobs, &sid, &aid)
            })
            .await
        })
    }

    fn load_attachment<'a>(
        &'a self,
        session_id: &'a str,
        attachment_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<AttachmentContent>, CoreError>> {
        Box::pin(async move {
            validate_non_empty("session_id", session_id)?;
            validate_non_empty("attachment_id", attachment_id)?;
            let sid = session_id.to_owned();
            let aid = attachment_id.to_owned();
            let blobs = self.blobs.clone();
            self.run_blocking("load_attachment", move |conn| {
                load_attachment_sync(conn, &blobs, &sid, &aid)
            })
            .await
        })
    }

    fn cleanup_attachments<'a>(
        &'a self,
        max_total_bytes: u64,
        running_session_ids: &'a [String],
    ) -> BoxFuture<'a, Result<AttachmentCleanupReport, CoreError>> {
        Box::pin(async move {
            let running = running_session_ids.to_vec();
            let blobs = self.blobs.clone();
            self.run_blocking("cleanup_attachments", move |conn| {
                cleanup_attachments_sync(conn, &blobs, max_total_bytes, &running)
            })
            .await
        })
    }
}
