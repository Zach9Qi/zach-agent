---
status: done
updated: 2026-12-10
task: T-076
---

# T-076：SQLite Schema v6 显式回合终态记录与移除 `StepTrace::boundary` 哨兵

## 目标

按 [ADR-0024](../architecture/adr/0024-headless-agent-runtime-and-turn-outcomes.md) 第 2 节，在 `agent-core` 与 `storage-sqlite` 引入显式回合终态记录 `TurnOutcomeRecord`（Schema v6 `turn_outcomes` 表），彻底删除内核在步间取消点写入的 `StepTrace::boundary` 伪步骤哨兵行与 `session_projection.rs` 中的 `is_step_boundary_marker` 启发式过滤补丁，实现实时 `RunFinished` 与历史投影终态及时间戳的天然同源。

## 范围

- **含**：
  - **`crates/agent-core`**：
    - `ir.rs` 新增 `TurnOutcomeRecord { pub session_id: String, pub turn_seq: u64, pub run_id: String, pub outcome: RunOutcome, pub finished_at_ms: i64 }`。
    - `spi.rs` 在 `Storage` 新增 `record_turn_outcome` 与 `load_turn_outcomes` 两个异步方法；更新 `rewind_session_to` 契约注释覆盖 `turn_outcomes` 截断。
    - `runtime/trace.rs` 与 `runtime/mod.rs`：删除 `StepTrace::boundary` 及步间取消点伪写 `TraceEntry` 逻辑。
    - `runtime/state.rs`、`runtime/step.rs` 与 `runtime/tool_dispatch.rs`：将 `TurnState` 建立后的**全部**终态收口路径（含 `TurnState::finish_completed`/`finish_cancelled`/`finish_max_steps`/`finish_failed` 以及 4 处持有 `&mut TurnState` 却直调自由函数取消的步内分支：`step.rs:430` `abort_step_and_finish`、`tool_dispatch.rs:426` `finalize_cancelled_tool_step`、`tool_dispatch.rs:466,496` `commit_tool_step` 写库取消，统一经 `&mut self` 或公共终态辅助收口）统一先解析 `finished_at_ms`，单次尽力调用 `storage.record_turn_outcome` 落盘 `TurnOutcomeRecord`，再发出携带同一 `finished_at_ms` 的 `AgentEvent::RunFinished`。保持自由函数 `state::finish_cancelled` / `state::finish_failed` 仅由 `init_turn_state`（`step.rs:47,60,77,91,137,151`，用户消息尚未落盘、未建立 `TurnState`）调用且不写 `turn_outcomes`，防止以旧 `turn_seq` 误覆上一轮终态。
    - `runtime/defaults.rs`：`NoopStorage` 实现两个新方法。
  - **`crates/storage-sqlite`**：
    - `schema.rs` 升至 `CURRENT_SCHEMA_VERSION = 6`，按 `ADR-0024` 第 2 节冻结 DDL 新增 `turn_outcomes` 表与 `idx_turn_outcomes_session_turn` 索引；拒绝打开 v5 及其他非 6 版本数据库。
    - 实现 `record_turn_outcome`（`Failed { error }` 经 `security_redact::redact_text` 脱敏，`ON CONFLICT(session_id, turn_seq) DO UPDATE` 覆盖，并推进 `sessions.updated_at_ms`）与 `load_turn_outcomes`（按 `turn_seq ASC` 返回）。
    - `snapshots.rs` 的 `rewind_session_to_sync` 单事务同步 `DELETE FROM turn_outcomes WHERE session_id = ?1 AND turn_seq >= ?2`，并将 `COALESCE((SELECT MAX(finished_at_ms) FROM turn_outcomes WHERE session_id = ?1), created_at_ms)` 纳入 `sessions.updated_at_ms` 重算。
  - **`crates/agent-runtime`（及 `src-tauri` 相关投影/存储）**：
    - `session_projection.rs` 彻底删除 `is_step_boundary_marker`，读取 `turn_outcomes` 判定各回合 `status` 与 `created_at_ms`（缺记录时回退末条 `TraceEntry.status`）；`get_session_detail` 与 `rewind_ops.rs:150`（`rewind_session` 返回回退后 `SessionDetailDto`）均须加载并传入 `turn_outcomes`。
    - `InMemoryStorage` 实现 `record_turn_outcome`（同步推进 `sessions.updated_at_ms`）、`load_turn_outcomes` 及 `rewind_session_to`（同步删除 `turn_outcomes` 尾部记录并将剩余 `finished_at_ms` 纳入 `sessions.updated_at_ms` 重算，与 `SqliteStorage` 语义一致）。
  - **全仓 12 个 `impl Storage` 与测试全量同步**（响应 `H-048` 核查）：
    - 生产实现：`crates/agent-core/src/runtime/defaults.rs`（`NoopStorage`）、`crates/storage-sqlite/src/lib.rs`（`SqliteStorage`）、`crates/agent-runtime` 中 `InMemoryStorage`。
    - 测试实现：`crates/agent-core/tests/ir_capability.rs`（`MemoryStorage`）、`crates/agent-core/tests/react_loop.rs`（`RecordingStorage`）、`crates/context-budget/tests/runtime_integration.rs`（`MemoryStorage`）、以及迁移后的运行时/桌面壳测试桩（原 `src-tauri/src/runtime/tests.rs` `InterceptCreateStorage`/`ToggleFailStorage`、`approval_workspace.rs` `GatedWorkspaceStorage`、`chat_bridge.rs` `PanickingLoadStorage`/`GatedDeleteStorage`/`FailSnapshotStorage`）。
    - 更新 `crates/agent-core/tests/react_loop.rs`（原 `run-boundary` 用例改为断言不产生 `model == None` 的伪 `TraceEntry` 而记录 `TurnOutcomeRecord(Cancelled)`）与历史投影测试（删除伪 `boundary` trace 夹具，改测真实 `turn_outcomes` 投影）。
- **不含**：
  - 不做 SQLite v5 → v6 旧库迁移或兼容层（遵循首个正式版本前删库重建约定）。
  - 不修改前端类型、IPC DTO 形状或 UI 展示（`ChatMessageDto.status` 与 `createdAtMs` 对外契约保持 100% 不变）。

## 行为规格

1. **步间取消零伪步骤、终态权威一致**：
   - 给定第 0 步已完成（含工具执行）、第 1 步尚未 `StepStarted` 时触发取消：
     - `traces` 表中**仅存在**第 0 步的 1 条 `Completed` `TraceEntry`（不再写入 `step_index = 1, model = None` 的伪 `Cancelled` 行）；
     - `turn_outcomes` 表写入 `turn_seq` 对应的 `RunOutcome::Cancelled` 与 `finished_at_ms`；
     - 重启后 `project_session_detail` 投影该助手消息时：`steps.len() == 1`、`status == Some(RunFinishedOutcomeDto::Cancelled)`、`created_at_ms == finished_at_ms`。
2. **首步开始前取消不捏造空助手消息**：
   - 给定 `step_index == 0` 步间取消（0 条助手消息、0 条真实 `TraceEntry`，但已写入 `TurnOutcomeRecord(Cancelled)`）：
     - `project_session_detail` 对该空轮仍返回 `None`，不渲染空助手气泡。
3. **错误脱敏与回退原子性**：
   - 给定 `RunOutcome::Failed { error }` 含 API 密钥/Bearer 令牌/PEM 片段：`SqliteStorage::record_turn_outcome` 落盘前强制脱敏，裸 SQL 查 `turn_outcomes.error` 不含任何明文凭据。
   - 给定多轮会话执行 `rewind_session_to(session_id, from_seq, from_turn_seq)`：单 `BEGIN IMMEDIATE` 事务原子删除四表（`messages`、`traces`、`file_snapshots`、`turn_outcomes`）中对应尾部记录，首轮全清后 `sessions.updated_at_ms` 安全回落至 `sessions.created_at_ms`。
   - 若 `record_turn_outcome` 落盘失败，单次尽力记录不覆盖原始取消状态或上游错误，保持既有故障降级语义。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core` 删除 `StepTrace::boundary`，步间取消与步内全部取消分支（含 `step.rs:430`、`tool_dispatch.rs:426,466,496`）均落盘同源 `TurnOutcomeRecord` 与 `RunFinished.finished_at_ms`，`init_turn_state` 失败/取消绝不写 `turn_outcomes`，无违禁依赖 | `cargo test -p agent-core` |
| A2 | `storage-sqlite` 升至 `CURRENT_SCHEMA_VERSION == 6`（拒绝 v5）、`turn_outcomes` 支持同轮覆盖与错误脱敏、`rewind_session_to` 四表原子截断并正确重算 `updated_at_ms` | `cargo test -p storage-sqlite` |
| A3 | `session_projection` 删除 `is_step_boundary_marker`，步间取消/失败/超步数/空首步取消的历史投影与实时流完全一致，全仓 12 个 `impl Storage` 编译且测试全绿 | `cargo test --workspace` |
| A4 | 源码静态核查确认全仓无 `StepTrace::boundary` 与 `is_step_boundary_marker` 残留，且双端 IPC 黄金契约零变化 | `bun run test -- src/test/ipc-golden-contract.test.ts` |
| A5 | 全量本地门禁通过 | `python harness/bin/hx.py gate` |

## 设计要点

- 完整 DDL 与 SPI 契约见 [ADR-0024](../architecture/adr/0024-headless-agent-runtime-and-turn-outcomes.md) 第 2 节。
- **与 `AgentEvent` 兼容性**：本次不改变 `AgentEvent` 变体集合（仅内部消费 `Storage::record_turn_outcome`），下游 `crates/approval-policy/tests/runtime_integration.rs` 的事件序列保持不变，仍须在验收时验证全仓测试通过。
- **同轮续跑覆盖**：空入参续跑复用同一 `turn_seq` 时，`record_turn_outcome` 的 `ON CONFLICT(session_id, turn_seq) DO UPDATE` 自动以最新运行终态覆盖旧终态，避免产生重复行。

## 待澄清

- 无。
