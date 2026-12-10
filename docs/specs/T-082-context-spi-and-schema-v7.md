---
status: todo
updated: 2026-12-10
task: T-082
---

# T-082 模型窗口元数据下沉、`agent-core` 上下文压缩 SPI 与 SQLite Schema v7

## 目标

按 [ADR-0025](../architecture/adr/0025-context-management-and-compaction.md) 第 1、2、4 节，将模型上下文窗口与预算公式下沉至 `agent-core`，演进 `Context` / `Storage` / `Hook` SPI、IR 与 `AgentEvent` 契约，落地 `storage-sqlite` Schema v7（`session_compactions` 表及与 `rewind_session_to` 原子联动），并完成全仓既有 Trait 实现与匹配点的最小编译适配。

## 范围

- 做：
  - **`crates/agent-core/`**：
    - 新增零外部依赖模型窗口与预算模块（迁入原 `context-budget/{window,budget}.rs` 的族表、常量与预算公式，并新增按优先级“显式覆写 > 静态族表 > `32_768`”解析的 `resolve_effective_context_window`），通过 `lib.rs` 对外导出。
    - `ir.rs` 新增 `CompactionTriggerKind`、`CompactionDetails`、`CompactionRecord`、`ContextUsageSource`、`LastStepUsage`、`ContextTelemetry`；`AgentEvent` 新增 `ContextStatusUpdated`、`ContextCompactionStarted`、`ContextCompacted`、`ContextCompactionFailed` 4 变体。
    - `spi.rs` 升级 `ContextInput`（携带 `protocol`、`model`、`history: Vec<StoredMessage>`、`latest_compaction`、`last_usage`、`auto_compact_enabled`、`auto_compact_threshold_percent`）与 `PreparedContext`（附 `telemetry`），在 `Context` 新增带默认返回 `Err(CoreError::Context { .. })` 的 `compact(req, provider, cancel)`；在 `Hook` 新增默认放行的 `before_compact`（`CompactionHookContext`、`CompactionHookDecision`）与 `after_compact`；在 `Storage` 新增 `append_compaction` 与 `load_compactions`，更新 `rewind_session_to` 契约。
    - `error.rs` 新增 `CoreError::is_context_window_exceeded(&self) -> bool`；`runtime/defaults.rs` 同步更新 `PassThroughContext` 与 `NoopStorage`。
  - **`crates/storage-sqlite/`**：
    - `schema.rs` 将 `CURRENT_SCHEMA_VERSION` 升至 `7`（拒绝 v6 及其他非 0/7 版本），新建 `session_compactions` 表与 `idx_session_compactions_session_order` 索引。
    - 实现 `append_compaction`（校验 `id`/`session_id`/`summary_text` 非空与 `first_kept_seq <= source_max_seq + 1`，经 `security_redact::redact_text` 脱敏 `summary_text` 与 `focus_prompt`，同事务推进 `sessions.updated_at_ms`）与 `load_compactions`（按 `first_kept_seq ASC, created_at_ms ASC, id ASC` 返回）。
    - `snapshots.rs` 的 `rewind_session_to_sync` 同事务原子执行 `DELETE FROM session_compactions WHERE session_id = ?1 AND (source_max_seq >= ?2 OR anchor_turn_seq >= ?3)`，并将剩余 `session_compactions.created_at_ms` 纳入 `sessions.updated_at_ms` 的 `COALESCE` 重算。
  - **全仓 Trait 与事件匹配最小编译适配**：
    - `crates/context-budget/`：改为重导出 `agent-core` 的窗口/预算符号（保持既有公开 API 编译），适配 `ContextInput`/`PreparedContext` 新字段。
    - `crates/agent-runtime/`：`InMemoryStorage`（`memory_storage.rs`）实现 `append_compaction`/`load_compactions`（含脱敏）与 `rewind_session_to` 五表同语义截断；`dto/stream.rs`、`runtime/turn_runner.rs` 与 `runtime/state.rs` 对新 `AgentEvent`（暂投影 `None`）与 `ContextInput` 做最小适配。
    - 更新全仓其余 `impl Storage`（`agent-core/tests/{ir_capability,react_loop}.rs`、`agent-runtime/src/runtime/tests.rs`、`agent-runtime/tests/{approval_workspace/support.rs,chat_bridge/{cancel_and_panics,delete_races,rewind}.rs}`、`context-budget/tests/runtime_integration.rs`）、其余 `impl Context`（`agent-core/tests/{ir_capability,react_loop}.rs`、`agent-runtime/tests/{context_budget,chat_bridge/live_progress,providers_and_policy/support}.rs`）与 `crates/approval-policy/tests/runtime_integration.rs` 的 `AgentEvent` 匹配。
- 不做：
  - 不将 `crates/context-budget` 更名为 `crates/context-manager`、不实现四层压缩管线与 `AgentRuntime` 自动/应急压缩循环（归 [T-083](T-083-context-manager-and-runtime-compaction.md)）。
  - 不解除 `turn_runner.rs` 静态导入、不新增 `Compacting` 槽位/IPC 命令、不修改配置文件 Schema 或前端代码（归 [T-084](T-084-headless-compaction-orchestration-and-ipc.md)）。
  - 不做 SQLite v6 至 v7 旧库迁移。

## 行为规格

1. **窗口元数据与零依赖约束**：
   - 给定 `resolve_effective_context_window(protocol, model, custom_override)`，当传入 `Some(override_val)` 时优先返回 `override_val`，`None` 时按规范化模型族查表，未知模型返回 `32_768`；`agent-core` 依赖闭包维持零 `tokio`/`reqwest`/`rusqlite`/`tauri`。
2. **检查点落盘校验、脱敏与时间戳同步**：
   - 给定空白 `summary_text` 或 `first_kept_seq > source_max_seq + 1`，当调用 `append_compaction` 时，那么返回 `CoreError::InvalidInput` 且不写库。
   - 给定 `summary_text` 或 `focus_prompt` 含 API 密钥/Bearer 令牌，当经 `SqliteStorage` 或 `InMemoryStorage` 落盘时，那么落盘内容与加载结果均已脱敏且 `sessions.updated_at_ms` 推进至不小于 `created_at_ms`。
3. **Schema v7 与回退事务一致性**：
   - 给定 SQLite v6 文件库，当调用 `SqliteStorage::open` 时，那么直接返回 `CoreError::Storage` 拒绝打开且不改写文件头。
   - 给定存在轮次 1 前检查点与轮次 2 期间检查点的会话，当调用 `rewind_session_to(session_id, turn2_seq, turn2_turn_seq)` 时，那么单事务删除满足 `source_max_seq >= turn2_seq OR anchor_turn_seq >= turn2_turn_seq` 的检查点、保留更早检查点，并同步重算 `sessions.updated_at_ms`。
4. **Hook 默认放行与 `Context::compact` 默认实现**：
   - 给定默认 `PassThroughContext` 与默认 `Hook` 实现，当调用 `Context::compact` 返回 `Err(CoreError::Context { .. })`，调用 `before_compact` 返回 `Ok(CompactionHookDecision::Continue)`。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core` 模型窗口覆写优先级、预算公式、`Context`/`Hook` 默认实现、`is_context_window_exceeded` 与零运行时依赖守卫全绿 | `cargo test -p agent-core` |
| A2 | `storage-sqlite` `CURRENT_SCHEMA_VERSION == 7`、拒绝 v6、`session_compactions` 脱敏/校验/排序与 `rewind_session_to` 五表同事务截断及 `updated_at_ms` 重算全绿 | `cargo test -p storage-sqlite` |
| A3 | 全仓 12 处 `impl Storage`、7 处 `impl Context` 与全量 `AgentEvent` 匹配点编译且既有工作区测试全绿 | `cargo test --workspace` |
| A4 | 本地门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点

- 完整类型定义、DDL 与约束见 [ADR-0025](../architecture/adr/0025-context-management-and-compaction.md) 第 1、2、4 节。
- 本任务只做“契约 + 存储 + 最小编译适配”，不引入四层算法与运行期压缩分支，控制单 PR 生产改动约 420 行、含测试总 diff 约 1,050 行、变更文件约 20 个（符合 `<= 800 / <= 1,500 / <= 25`）。
- 为避免双份实现漂移，原 `crates/context-budget/src/{window,budget}.rs` 核心逻辑直接迁入 `crates/agent-core/`，旧模块仅保留薄重导出以待 [T-083](T-083-context-manager-and-runtime-compaction.md) 清理。

## 待澄清

- 无（相关产品取舍已由人类于 2026-12-10 全部拍板定稿，见 [ADR-0025](../architecture/adr/0025-context-management-and-compaction.md)）。
