---
status: done
updated: 2026-12-02
task: T-016
---

# T-016 SQLite 会话与 Trace 存储插件（含原 T-017）

## 目标
新增独立持久化 crate `crates/storage-sqlite/` 实现 `agent_core::Storage`（合并原 T-016 与 T-017），使用单文件 SQLite 持久化会话列表、协议无关 IR 消息与经密钥脱敏的结构化 Trace，并支持版本迁移与重启恢复。

## 范围
- **做**：
  - 新建 `crates/storage-sqlite/`（由根 `Cargo.toml` 的 `members = ["crates/*", "src-tauri"]` 自动纳入，不改动根 `Cargo.toml`），包名 `storage-sqlite`，依赖 `agent-core`、`rusqlite`（启用 `bundled`）、`serde`、`serde_json`、`tokio`（用于 `spawn_blocking` 非阻塞 I/O 卸载）。
  - 严格按 [ADR-0008](../architecture/adr/0008-sqlite-storage-schema-and-trace-redaction.md) 实现 `SqliteStorage`（提供 `open(path)` 与 `open_in_memory()` 构造器）并实现 `agent_core::Storage` 全部 7 个方法：
    - **PRAGMA 与迁移**：打开连接启用 `foreign_keys = ON`、`busy_timeout = 5000`，文件库启用 `journal_mode = WAL` 与 `synchronous = NORMAL`；基于 `PRAGMA user_version` 在 `BEGIN IMMEDIATE` 事务中执行 v1 迁移，拒绝打开 `user_version > 1` 的未来版本数据库。
    - **会话管理**：`create_session`（重复 `id` 返回 `CoreError::Storage`）、`get_session`（未命中返回 `Ok(None)`）、`list_sessions`（按 `updated_at_ms DESC, created_at_ms DESC, id ASC` 排序）。
    - **IR 消息与 Trace 持久化**：`append_messages` / `load_messages`（按 `seq ASC` 排序，完整还原 `Thinking`/`RedactedThinking`/`ReasoningOpaque` 与多模态内容）与 `append_traces` / `load_traces`（按 `step_index ASC, created_at_ms ASC, id ASC` 排序，落盘耗时、Token 用量与工具调用详情）。
    - **事务与并发一致**：`append_messages` 与 `append_traces` 在单一 `BEGIN IMMEDIATE ... COMMIT` 事务内执行批量写入并同步更新 `sessions.updated_at_ms`；入参校验不通过返回 `CoreError::InvalidInput`，外键缺失/主键或 `(session_id, seq)` 唯一冲突整批回滚并返回 `CoreError::Storage`。
    - **Trace 强制脱敏**：`append_traces` 落盘前按 ADR-0008 第 5 节对 `TraceToolRecord` 的 `arguments` 与 `output` 执行深层 JSON 敏感键脱敏 + 内联 Token / URL 凭据脱敏，替换为 `"[REDACTED]"`，不破坏 Base64 图片与消息表 IR。
  - 测试：覆盖重启重开文件恢复、高版本拒绝与迁移幂等、批量失败全事务回滚、并发读写、Trace 敏感键/内联密钥/URL 凭据脱敏后原生 SQL 直查验证，以及挂载 `AgentRuntime::with_storage` 完成多步工具循环与取消部分写回恢复；验收通过后将 ADR-0008 状态改为 `accepted`。
- **不做**：
  - 不修改 `crates/agent-core/`（不改动 `Storage` trait 签名）；
  - 不实现会话删除/重命名 UI 命令（留给 `T-018`）、步骤时间轴 UI（留给 `T-019`）或 M3 FTS5/向量表；
  - 不修改 `src-tauri/` 与前端。

## 行为规格
- 给定新建的临时单文件数据库路径，当创建多个会话、追加多条含 `Text`/`Image`/`ToolUse`/`ToolResult`/`Thinking`（带 `ProtocolKind` 与 `item_id`）/`RedactedThinking` 的 `StoredMessage` 与含 `TraceToolRecord` 的 `TraceEntry` 后关闭 `SqliteStorage` 并以同一路径重新 `open`，那么 `list_sessions`、`get_session`、`load_messages`（`seq` 升序）与 `load_traces`（`step_index` 升序）完整恢复且 `sessions.updated_at_ms` 反映最新批记录时间戳。
- 给定 `append_messages` 或 `append_traces` 传入未在 `sessions` 创建的 `session_id`，或批量第 2 条消息与已有 `seq` 冲突，当执行写入，那么整批在事务内回滚（第 1 条也不会残留）并返回 `Err(CoreError::Storage { .. })`；传入空白 `session_id`、批量内 `item.session_id` 不一致或 `seq > i64::MAX` 时，返回 `Err(CoreError::InvalidInput { .. })`。
- 给定通过原生 SQLite 把文件 `PRAGMA user_version` 设为 `99`，当调用 `SqliteStorage::open`，那么立即失败返回 `Err(CoreError::Storage { .. })` 且不覆盖既有数据；对已升至 v1 的数据库再次 `open` 保持幂等并验证 WAL 与外键约束生效。
- 给定 `TraceToolRecord` 在 `arguments`（含嵌套 JSON 敏感键 `api_key`、`x-api-key`、`Authorization`、`password` 与 `command` 字符串里的 `sk-ant-...`、`Bearer ...`）与 `output`（含文本内嵌 JSON 密钥及带 `https://user:pass@host/?token=abc` 的 URL）中携带敏感信息，当调用 `append_traces` 后分别通过 `load_traces` 与原生 SQLite `SELECT tool_calls_json FROM traces` 读取，那么所有敏感值均已被替换为 `"[REDACTED]"`，数据库文件内无任何明文密钥残留；同时 `load_messages` 中的 `ReasoningOpaque.payload` 与 `ImageSource::Base64` 保持无损不变。
- 给定把 `SqliteStorage` 通过 `AgentRuntime::with_storage` 注入内核运行两步工具循环及一次工具期取消，当重启重新打开数据库文件并 `load_messages`，那么完整保留配对的 `Assistant(ToolUse)` + `Tool(ToolResult)` 与历史顺序。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | Schema 建表与迁移、PRAGMA 检查、入参/错误映射与 Trace 脱敏规则单测通过 | `cargo test -p storage-sqlite --lib` |
| A2 | 文件重开重启恢复、高版本拒绝、批量原子回滚、并发 WAL、原生 SQL 脱敏直查与 `AgentRuntime` 集成测试通过 | `cargo test -p storage-sqlite --tests` |
| A3 | 微内核分层与全工作区门禁（格式、clippy、全量单测、slop、测试完整性与文档）通过 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && python harness/bin/hx.py check slop && python harness/bin/hx.py check tests && python harness/bin/hx.py check docs` |

## 设计要点
- 完整 Schema、迁移与脱敏规则见 [ADR-0008](../architecture/adr/0008-sqlite-storage-schema-and-trace-redaction.md)，仅改动 `crates/storage-sqlite/`（及验收时升级 ADR-0008 状态），可与 `T-011`/`T-014`/`T-015`/`T-020` 并行开发。
- `crates/agent-core/tests/manifest.rs` 禁止 `agent-core` 引入 `rusqlite`/`libsqlite3-sys`，本 crate 仅单向依赖 `agent-core`，门禁不受影响。

## 待澄清
（无）
