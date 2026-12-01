//! 单文件 SQLite 存储插件：实现 `agent_core::Storage`，持久化会话列表、协议无关 IR 消息
//! 与经密钥脱敏的结构化 Trace。
//!
//! Schema、迁移、事务边界与脱敏口径以 ADR-0008 为准：
//! - 连接启用外键与 5 秒 `busy_timeout`，文件库使用 WAL + `synchronous = NORMAL`；
//! - `PRAGMA user_version` 记录 Schema 版本，拒绝打开高于 [`CURRENT_SCHEMA_VERSION`] 的数据库；
//! - 批量追加在单个 `BEGIN IMMEDIATE` 事务内完成并推进 `sessions.updated_at_ms`，任一条失败整批回滚；
//! - Trace 的工具入参与输出落盘前强制脱敏，消息表 IR 原样无损保存。
//!
//! 同步的 SQLite 调用通过 `tokio::task::spawn_blocking` 卸载；调用方不在 tokio 运行时内时
//! 退化为在当前线程直接执行，保持内核对具体异步运行时无依赖的约定。

mod error;
mod redact;
mod schema;
mod store;

pub use schema::CURRENT_SCHEMA_VERSION;
pub use store::SqliteStorage;
