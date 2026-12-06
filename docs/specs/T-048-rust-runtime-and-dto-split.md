---
status: done
updated: 2026-12-06
task: T-048
---

# T-048 拆分 Rust 运行时与 DTO、收口审批锁生命周期与 context-budget 去重

## 目标

在保持现有全部对外 API、IPC 黄金契约、SQLite Schema v4 与可中断 ReAct 执行/取消/落盘语义零回归的前提下，拆分 Rust 侧 4 处超限模块（`agent-core/src/runtime.rs`、`src-tauri/src/runtime.rs`、`src-tauri/src/dto.rs`、`context-budget/src/prune.rs`），消除配置写盘与 Token 估算重复，并将 `ChatRuntime` 审批串行锁生命周期绑定至活跃运行槽位以根除内存泄漏与并发竞态。

## 范围

- 做：
  - 拆分 `crates/agent-core/src/runtime.rs`（1934 行：生产 1908 行，内联单测 `:1909-1934`）为 `crates/agent-core/src/runtime/` 内聚子模块：
    - 拆解 988 行 `AgentRuntime::execute_turn` 与辅助逻辑为职责独立子模块（建议划分：`mod.rs`、`defaults.rs`、`step.rs`、`tool_dispatch.rs`、`trace.rs`、`futures.rs`），将启动校验/历史加载、步准备与流式消费、终步收敛、串行工具调度与审批/取消收口（含 `evaluate_before_tool`/`persist_partial_on_error`）、`StepTrace`/`TraceScope`、默认空实现 `PassThroughContext`/`NoopStorage` 与无运行时 Future 组合子（`RaceCancel`/`ToolDrive`/`NextStreamEvent`）分层组织；
    - 保持 `crates/agent-core/src/lib.rs` 的 `pub mod runtime;` 与 `pub use runtime::{AgentRuntime, NoopStorage, PassThroughContext, TurnRequest};` 完全兼容；拆分后所有生产子文件有效行数 ≤ 650 行，所有生产函数（含拆解后的 `execute_turn` 各阶段）≤ 150 行，以适配后续 `G-04`/`G-05`；
    - 严守 [ADR-0007](../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md) 零异步运行时/IO/Tauri 边界（由 `crates/agent-core/tests/layering.rs` 递归扫描 `crates/agent-core/src/**/*.rs` 机械检查），完整保留 `StepTrace::boundary` 哨兵、`RUN_ID_NONCE` / `RUN_ID_SEQ` 生成规则与既有一切事件序、落盘原子性、`exclude_wait` 耗时扣减及取消语义不变。
  - 拆分 `src-tauri/src/runtime.rs`（2345 行）为 `src-tauri/src/runtime/` 子模块并收敛写盘样板与审批串行锁：
    - 拆分为 `mod.rs`（`ChatRuntime` 定义、构建器与子模块重导出）、`progress.rs`（`LiveModelProgressTracker`/`LiveModelProgressHook`）、`memory_storage.rs`（`InMemoryStorage`）、`registry.rs`（`RunRegistry`、`SessionSlot`、`DeleteSlotGuard`、`WorkspaceSlotGuard`、`SlotAcquireGuard`、`RunTerminalGuard`、`StreamEmitter`）、`profile_ops.rs`（配置 profile 操作、`set_active_model`/`set_model_reasoning_effort`/`set_max_steps`/`sync_provider_models`/`get_security_policy`/`save_security_policy`）、`session_ops.rs`（`list_sessions`/`get_session_detail`/`rename_session`/`delete_session`/`set_session_workspace`）、`turn_runner.rs`（`send_message`/`spawn_message_run`/`cancel_run` 与后台运行任务，并将 327 行 `spawn_message_run` 拆分为前置校验、上下文/工具装配与后台执行循环等 ≤ 150 行函数）与 `approval_flow.rs`（`resolve_approval`）；拆分后各生产子文件有效行数 ≤ 650 行、全部生产函数 ≤ 150 行，维持 `src-tauri/src/lib.rs` 原有 `pub use runtime::{...};` 导出零变化，全部子模块继续受 `src-tauri/tests/layering.rs` 递归扫描的 `storage_sqlite::` 禁令与 `#[tauri::command]` 仅限 `commands` 约束；
    - 收敛 `profile_ops.rs` 中 5 处 `connection.json` 写盘样板（`save_provider_profile`、`delete_provider_profile`、`set_active_model`、`set_model_reasoning_effort`、`set_max_steps`）为统一私有辅助方法（如 `persist_connection_store`，在持有 `config_write_lock` 且完成钥匙串前序操作后统一执行 `spawn_blocking(save_connection_store_atomic)` -> 更新内存 `self.config` 写锁 -> `build_runtime_status_dto`），保持钥匙串失败不改盘语义及 `save_security_policy` 独立 `policy_write_lock` 写盘语义不变；
    - 移除 `ChatRuntime::approval_resolve_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>`、`session_resolve_lock` 与 `delete_session` 中的手动锁清理，改为将每次运行专属的 `resolve_lock: Arc<Mutex<()>>` 托管在 `SessionSlot::Running` 内（随 `RunRegistry::try_acquire` 创建、随 `RunRegistry::release` 回收）；`resolve_approval` 须先查 `running_approval_slot(&session_id, &run_id)`，未命中直接返回 `Ok(ResolveApprovalAck { resolved: false })`（零分配、零插入、零泄漏），命中后克隆并锁定该槽位 `resolve_lock` 串行化同运行并发审批，**持锁后再次复查** `running_approval_slot(&session_id, &run_id)` 以消除等锁期间运行结束释放或 `approval_context` 刚写入的竞态，若槽位已释放则返回 `Ok(ResolveApprovalAck { resolved: false })`；补充以下回归测试：1）未知 `session_id`/过期 `run_id` 零分配零残留；2）正常/取消/失败/`abort`/panic 退出的槽位与锁回收（断言 `Weak::strong_count() == 0`）；3）`spawn_message_run` 在 `try_acquire` 后、`disarm` 前失败/取消时 `SlotAcquireGuard` 回收 `SessionSlot::Running` 与 `resolve_lock`（断言槽位清空且 `Weak::strong_count() == 0`）；4）线程 A 持 `resolve_lock` 期间运行释放槽位（或刚写入 `approval_context`），等待同一锁的线程 B 获锁后通过二次复查返回 `Ok(ResolveApprovalAck { resolved: false })` 且不污染 `SessionApprovalStore`（后者正确读取新写入上下文）；5）活跃运行期同运行并发 `resolve_approval` 串行性与失败回滚。
  - 拆分 `src-tauri/src/dto.rs`（1416 行，59 个 `pub` 项与 3 个 `pub(crate)` 函数）为 `src-tauri/src/dto/{mod,common,provider,policy,approval,session,stream}.rs`：
    - 在 `dto/mod.rs` 全量 `pub use` / `pub(crate) use` 对外透明重导出全部 59 个 `pub` 项（21 个 `pub enum`、35 个 `pub struct`、2 个 `pub fn`、1 个 `pub use`）与 3 个 `pub(crate)` 辅助函数（`project_message_start_usage`、`project_partial_usage`、`non_blank_model`），保持 `src-tauri/src/lib.rs` 导出与 serde 线协议 100% 不变；
    - 在 `dto/stream.rs` 将 164 行 `project_agent_event` 拆分为 ≤ 150 行的子投影函数，确保 `dto/` 各生产子文件有效行数 ≤ 650 行、全部生产函数 ≤ 150 行。
  - 收敛 `crates/context-budget/src/prune.rs`（1274 行：生产 615 行，测试 658 行）与 `estimate.rs`（361 行）：
    - 将按 Token 预算沿 UTF-8 字符边界截取前缀的原语（如 `pub(crate) fn take_utf8_prefix_within_tokens`）下沉至 `estimate.rs` 与 `estimate_text_tokens` 共用同一字符计数公式（`ascii.div_ceil(4) + non_ascii * 2`），删除 `prune.rs` 内联复制的步进公式；
    - 删除 `prune.rs` 中重复手写的 `compute_fixed_tokens`，改用 `estimate_request_tokens(system, tools, &[])` 计算请求固定 Token 开销（数学与常量 100% 等价）；按职责整理 `prune` 子模块（所有生产文件有效行数 ≤ 650 行、生产函数 ≤ 150 行），保证 `crates/context-budget/src/lib.rs` 公开 API 与 `TRUNCATION_NOTICE`/`COMPACT_TRUNCATION_NOTICE` 不变。
  - 在对应 crate 测试中为本次 4 处拆分目标补充定向体量核验测试（带超 650 行文件与超 150 行函数负向样例自检，仅作用于本任务目标目录/文件，不改动 `harness/`）。
- 不做：
  - 不改动前端代码（属 `T-049` / `T-050`）。
  - 不改动 SQLite Schema v4、`Storage`/`Tool` 等对外 SPI 签名、`StepTrace::boundary` 哨兵或前后端黄金契约 `src/test/fixtures/session-ipc-golden.json`。
  - 不改动 `harness/` 脚本或门禁配置（`G-04`/`G-05`/`G-12` 按 [mechanical-guards.md](../quality/mechanical-guards.md) 第五节走独立 harness PR）。
  - 不削弱或删减任何既有单测、集成测试或黄金契约测试断言。

## 行为规格

- 给定 `agent_core::AgentRuntime` 在流式输出、审批挂起（扣除 `exclude_wait`）、步间/工具期取消、部分工具成功后后续失败（`persist_partial_on_error` 补齐配对消息）与超最大步数场景运行，当经拆分后的 `agent_core::runtime` 执行单轮时，全部事件序、消息落盘、Trace 状态/耗时/用量与 `RunResult` 与重构前完全一致，且工作区依赖与源码扫描零运行时/IO/Tauri 引入。
- 给定大量未知 `session_id` 或过期 `run_id` 重复调用 `ChatRuntime::resolve_approval`，或目标运行在 `SlotAcquireGuard` 预抢占阶段失败/取消，或正常结束、取消、失败、`abort`、panic 后释放槽位：对应 `SessionSlot::Running` 与 `resolve_lock` 立即回收（`Weak::strong_count() == 0`）；当线程 A 持 `resolve_lock` 期间槽位被释放（或 `approval_context` 刚写入）时，等待同一锁的线程 B 获锁后经二次复查返回 `Ok(ResolveApprovalAck { resolved: false })` 且不污染 `SessionApprovalStore`（后者正确读取最新上下文）；活跃运行期间同一次运行的并发 `resolve_approval` 仍严格串行并保持失败回滚语义。
- 给定并发或顺序调用 `save_provider_profile`、`delete_provider_profile`、`set_active_model`、`set_model_reasoning_effort`、`set_max_steps` 与 `save_security_policy`，当经由统一 `persist_connection_store` 与独立 `policy_write_lock` 执行时，钥匙串失败原子性、磁盘配置更新、内存快照同步与返回值与重构前完全一致。
- 给定拆分后的 `src-tauri/src/dto/` 与 `lib.rs` 全量重导出，当执行 `src-tauri/tests/ipc_contract.rs` 与前端 `src/test/ipc-golden-contract.test.ts` 时，全部输入/输出/流事件投影与凭据脱敏字段 100% 兼容且全绿。
- 给定多字节中文、Emoji、极小预算、空消息与工具组截断输入，当 `ContextBudgetPlugin` 经收敛后的 `estimate` 与 `prune` 执行预算裁剪时，Token 计算与截断输出与重构前精确边界测试完全一致。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core`、`context-budget`、`src-tauri` 全部既有单测/集成测试（含 `layering` 边界、`ipc_contract`、`approval_workspace`、`context_budget` 精确边界，以及新增 `resolve_approval` 零残留、终态/`SlotAcquireGuard` 锁回收、持锁二次复查槽位释放与 `approval_context` 写入竞态回归测试）通过且零断言删减 | `cargo fmt --all -- --check; cargo clippy --workspace --all-targets -- -D warnings; cargo test --workspace` |
| A2 | 前后端黄金 IPC 契约测试通过 | `bun run test src/test/ipc-golden-contract.test.ts` |
| A3 | 目标 4 处拆分模块（`crates/agent-core/src/runtime`、`src-tauri/src/runtime`、`src-tauri/src/dto`、`crates/context-budget/src/{estimate,prune}*`）所有生产文件有效行数 ≤ 650 行且所有生产函数 ≤ 150 行（含负向超限样例自检） | `cargo test -p agent-core --test layering runtime_split_size_budget; cargo test -p zach-agent --test layering runtime_and_dto_split_size_budget; cargo test -p context-budget prune_and_estimate_size_budget` |
| A4 | 全量门禁（含格式化、lint、前后端测试、slop、文档与测试完整性）通过 | `python harness/bin/hx.py gate` |

## 设计要点

- 架构依据：[ADR-0020](../architecture/adr/0020-architecture-boundaries-and-primitives-extraction.md) 第 4、5 节与 [ADR-0007](../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md)。
- **槽位托管锁的死锁与 ABA 免疫**：`SessionSlot::Running` 内嵌 `resolve_lock: Arc<Mutex<()>>`。锁顺序严格保持单向 `resolve_lock -> RunRegistry::active`（`RunRegistry` 持有 `active` 互斥锁期间绝不获取 `resolve_lock`），杜绝死锁；`resolve_lock` 仅随 `RunRegistry::release` 移除 `SessionSlot::Running` 时自动退出作用域，避免提前从全局表 `remove` 导致的 ABA 双锁并发竞态。
- **函数与文件体量基线**：拆分 `AgentRuntime::execute_turn` 与 `src-tauri` 模块时控制每个生产文件 ≤ 650 行、单个函数 ≤ 150 行，为后续独立 harness PR 接入 [mechanical-guards.md](../quality/mechanical-guards.md) `G-04`/`G-05` 棘轮铺平基线；同时控制拆分粒度以免单 PR 变更文件数无谓膨胀。
- **透明重导出**：`agent_core::runtime`、`src_tauri::runtime` 与 `src_tauri::dto` 各子模块仅在各自 `mod.rs` 内按原可见性重导出，不改动下游 crate 与 `commands.rs` 的对外契约。

## 待澄清

无。
