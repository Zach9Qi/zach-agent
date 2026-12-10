---
status: done
updated: 2026-12-10
task: T-082
---

# T-082 模型窗口元数据下沉、`agent-core` 上下文压缩 SPI 与 SQLite Schema v7

## 目标

按 [ADR-0025](../architecture/adr/0025-context-management-and-compaction.md) 第 1、2、4 节，将模型上下文窗口与预算公式下沉至 `agent-core`，冻结 `Context` / `Storage` / `Hook` SPI、`TurnRequest` / `TraceEntry` / `CompactionRecord` IR 与 `AgentEvent` 契约，落地 `storage-sqlite` Schema v7（`traces` 跨轮记账列、`session_compactions` 表及与 `rewind_session_to` 原子联动），并完成全仓既有 Trait 实现与匹配点的最小编译适配。

## 范围

- 做：
  - **`crates/agent-core/`**：
    - 新增零外部依赖模型窗口与预算模块（迁入原 `context-budget/{window,budget}.rs` 的族表、常量与预算公式，并新增按“显式覆写 > 静态族表 > `32_768`”解析的 `resolve_effective_context_window`），经 `lib.rs` 导出。
    - `ir.rs` 新增 `CompactionTriggerKind`、`CompactionDetails`、`CompactionRecord`（冻结不变量 `anchor_turn_seq <= source_max_seq < first_kept_seq` 与非空白 `summary_text`）、`ContextUsageSource`、`LastStepUsage`、`ContextTelemetry`；`TraceEntry` 新增 `context_through_seq: Option<u64>`、`context_hard_truncated: bool`（默认 `false`）与 `context_compaction_id: Option<String>`；`AgentEvent` 新增 `ContextStatusUpdated`、`ContextCompactionStarted`、`ContextCompacted`、`ContextCompactionFailed` 4 变体。
    - `spi.rs` 冻结 `ContextInput`（携带 `protocol`、`model`、`history: Vec<StoredMessage>`、`latest_compaction`、`last_usage`、`auto_compact_enabled: Option<bool>` [None 默 `false`]、`auto_compact_threshold_percent: Option<u8>` [None 默 `85`]）、`PreparedContext`（附 `telemetry`）、`CompactionRequest`、`CompactionHookContext`、`CompactionHookDecision`；`Context` 新增显式生命周期签名 `fn compact<'a>(&'a self, req: CompactionRequest, provider: &'a dyn ModelProvider, cancel: CancelToken) -> BoxFuture<'a, Result<Option<CompactionRecord>, CoreError>>`（默认返回 `Err(CoreError::Context { .. })`）；`Hook` 新增默认放行 `before_compact` / `after_compact`；`Storage` 新增 `append_compaction` 与 `load_compactions` 并更新 `rewind_session_to` 契约。
    - `error.rs` 新增 `CoreError::is_context_window_exceeded(&self) -> bool`；`runtime/mod.rs` 为 `TurnRequest` 新增 `auto_compact_enabled`、`auto_compact_threshold_percent`、`initial_last_usage` 3 个默认 `None` 字段；同步适配 `runtime/{defaults,state,step,tool_dispatch}.rs`（`TurnState` 保留 `StoredMessage` 序号、构造新 `ContextInput` 与 `TraceEntry` 字段，本任务暂不触发压缩调用）。
  - **`crates/storage-sqlite/`**：
    - `schema.rs` 将 `CURRENT_SCHEMA_VERSION` 升至 `7`（拒绝 v6 及其他非 0/7 版本），在 `traces` 表增 `context_through_seq INTEGER NULL`、`context_hard_truncated INTEGER NOT NULL DEFAULT 0` 与 `context_compaction_id TEXT NULL`，新建 `session_compactions` 表与 `idx_session_compactions_session_order` 索引，同步 `traces` 读写 SQL。
    - 实现 `append_compaction`（校验 `id`/`session_id`/`summary_text` 非空与 `anchor_turn_seq <= source_max_seq < first_kept_seq`，经 `security_redact::redact_text` 脱敏 `summary_text` 与 `focus_prompt`，同事务推进 `sessions.updated_at_ms`）与 `load_compactions`（按 `first_kept_seq ASC, created_at_ms ASC, id ASC` 返回）。
    - `snapshots.rs` 的 `rewind_session_to_sync` 同事务原子执行 `DELETE FROM session_compactions WHERE session_id = ?1 AND (source_max_seq >= ?2 OR first_kept_seq > ?2 OR anchor_turn_seq >= ?3)`，并将剩余 `session_compactions.created_at_ms` 纳入 `sessions.updated_at_ms` 的 `COALESCE` 重算。
  - **全仓 Trait、字面量与事件匹配最小编译适配**：
    - `crates/context-budget/`：改为薄重导出 `agent-core` 的窗口/预算符号（保持 T-082 阶段 `agent-runtime` 零改导入即可编译），适配 `ContextInput`/`PreparedContext` 新字段。
    - `crates/agent-runtime/`：`InMemoryStorage`（`memory_storage.rs`）实现 `append_compaction`/`load_compactions`（含校验与脱敏）及 `rewind_session_to` 五表同语义截断；`dto/stream.rs`、`runtime/turn_runner.rs` 与 `runtime/state.rs` 对新 `AgentEvent`（暂投影 `None`）做最小适配。
    - 更新全仓其余 `impl Storage`（12 处全覆盖）、其余 `impl Context`（7 处全覆盖）、`ContextInput`/`TraceEntry` 测试字面量构造点与 `crates/approval-policy/tests/runtime_integration.rs` 的 `AgentEvent` 匹配。
- 不做：
  - 不将 `crates/context-budget` 更名为 `crates/context-manager`、不实现四层压缩管线与 `AgentRuntime` 自动/应急压缩循环（归 [T-083](T-083-context-manager-and-runtime-compaction.md)）。
  - 不新增 `Compacting` 槽位/IPC 命令、不修改配置文件 Schema 或前端代码（归 [T-084](T-084-headless-compaction-orchestration-and-ipc.md)）。
  - 不做 SQLite v6 至 v7 旧库迁移。

## 行为规格

1. **窗口元数据与零依赖约束**：
   - 给定 `resolve_effective_context_window(protocol, model, custom_override)`，传入 `Some(override_val)` 时优先返回 `override_val`，`None` 时按规范化模型族查表，未知模型返回 `32_768`；`agent-core` 依赖闭包维持零 `tokio`/`reqwest`/`rusqlite`/`tauri`。
2. **检查点落盘校验、脱敏与时间戳同步**：
   - 给定空白 `summary_text`、或 `source_max_seq >= first_kept_seq`、或 `anchor_turn_seq > source_max_seq`，当调用 `append_compaction` 时，那么返回 `CoreError::InvalidInput` 且不写库。
   - 给定 `summary_text` 或 `focus_prompt` 含 API 密钥/Bearer 令牌，当经 `SqliteStorage` 或 `InMemoryStorage` 落盘时，那么落盘内容与加载结果均已脱敏且 `sessions.updated_at_ms` 推进至不小于 `created_at_ms`。
3. **Schema v7、`traces` 新列与回退事务精确性**：
   - 给定 SQLite v6 文件库，当调用 `SqliteStorage::open` 时，那么直接返回 `CoreError::Storage` 拒绝打开且不改写文件头；`traces` 正确往返 `context_through_seq`、`context_hard_truncated` 与 `context_compaction_id`。
   - 给定 Turn 1（`seq 0..=1, turn_seq=0`）、Turn 2（`seq 2..=5, turn_seq=2`）、Turn 3（`seq 6..=7, turn_seq=6`），且存在仅摘要 Turn 1 的检查点（`anchor_turn_seq=0, source_max_seq=1, first_kept_seq=2`）与摘要至 Turn 2 的检查点（`anchor_turn_seq=2, source_max_seq=5, first_kept_seq=6`）：当回退 Turn 3（`from_seq=6, from_turn_seq=6`）时，两枚早期有效检查点均保留；当回退 Turn 2（`from_seq=2, from_turn_seq=2`）时，仅保留 Turn 1 检查点并删除 Turn 2 检查点；并同步重算 `sessions.updated_at_ms`。
4. **Trait 生命周期与默认语义**：
   - 给定自定义 `impl Context` 在 `compact` 内跨 `.await` 借用 `provider: &'a dyn ModelProvider`，可正常通过编译；默认 `PassThroughContext::compact` 返回 `Err(CoreError::Context { .. })`，默认 `Hook::before_compact` 返回 `Ok(CompactionHookDecision::Continue)`。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core` 模型窗口覆写、预算公式、`Context::compact` 跨 `.await` 借用编译验证、`Hook` 默认实现、`is_context_window_exceeded` 与零运行时依赖守卫全绿 | `cargo test -p agent-core` |
| A2 | `storage-sqlite` `CURRENT_SCHEMA_VERSION == 7`、拒绝 v6、`traces` 记账列往返、`session_compactions` 不变量校验/脱敏/排序与 `rewind_session_to` 保留未触及早期检查点及 `updated_at_ms` 重算全绿 | `cargo test -p storage-sqlite` |
| A3 | 全仓 12 处 `impl Storage`、7 处 `impl Context`、全部字面量构造与 `AgentEvent` 匹配点编译且既有工作区测试全绿 | `cargo test --workspace` |
| A4 | 本地门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点

- 完整类型签名、字段清单、DDL 与不变量见 [ADR-0025](../architecture/adr/0025-context-management-and-compaction.md) 第 1、2、4 节。
- 本任务聚焦“契约 + 存储 + 最小编译适配”，不引入四层算法与压缩运行逻辑，预计净增生产代码约 480 行、含测试总 diff 约 1,150 行、变更文件约 22 个（符合 `<= 800 / <= 1,500 / <= 25`）。

## 待澄清

- 无（相关产品取舍已由人类于 2026-12-10 全部拍板定稿，见 [ADR-0025](../architecture/adr/0025-context-management-and-compaction.md)）。
