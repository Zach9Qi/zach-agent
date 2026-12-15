---
status: todo
updated: 2026-12-15
task: T-167
---

# T-167：运行时 RunControl、通用检查点续跑 `resume_session` 与 IPC 契约

依据 [ADR-0034](../architecture/adr/0034-resilience-resumable-turns-and-run-control.md) 第 1、3、4、6 节与 [exec-plan](../exec-plans/active/resilience-and-run-control.md) Phase 1。依赖 [T-166](T-166-error-taxonomy-phased-timeouts-attempts-and-retry-engine.md) 合并。

## 目标

1. 在 `agent-runtime` 用统一 `RunControl` 取代 `RunRegistry` 内零散 `CancelSource`，实装 `cancel` 与 `skip_retry_wait`。
2. 拆分 `send_message` 与 `resume_session`，覆盖四类中断状态与切换模型后接力，并保证 `turn_seq` / `step_index` 投影不产生重复用户气泡或重复失败存根步。
3. 完成 `runtime-dto`、`src-tauri` 命令/ACL、`bun run ipc:sync` 与最小 TS 服务/reducer 消费闭环，使跨端契约与前端卫生守卫在本 PR 内独立过检。

## 非目标

- 不制作桌面端倒计时横幅、尝试折叠明细与恢复引导 UI（留待 `T-168`）。
- 不实现 Phase 2 `Steer` / `Follow-up` 队列与命令（留待 Phase 1 人类实测后拆 Spec）。

## 详细设计

### 1. `RunRegistry` 与 `RunControl` 接入
- `crates/agent-runtime/src/runtime/registry.rs`：`SessionSlot::Running` 将 `cancel: CancelSource` 替换为 `control: Arc<RunControl>`，对外提供槽位 `cancel` 与 `skip_retry_wait` 操作；同步注入 `TokioRetrySleeper` 到 `agent-core` 执行上下文。
- `crates/agent-runtime/src/runtime/progress.rs`：将 `AgentEvent::{StepAttemptFailed, StepRetryScheduled, StepRetryResolved}` 透传为对应的 `ChatStreamEvent`（事件字段严格对齐 ADR-0034 第 3 节）。

### 2. 检查点续跑 `resume_session` 与投影连续性
- `crates/agent-runtime/src/runtime/turn_runner.rs` 与 `prep.rs`、`crates/agent-core/src/runtime/init.rs`：
  - 保留 `send_message` 写入新 `Role::User` 消息的语义；新增 `resume_session(session_id)` 从 SQLite 最新已落盘历史启动检查点，不追加新 `Role::User` 消息。
  - 校验可续跑条件（无活跃槽位、末条消息为 `Role::User | Role::Tool` 且末条 `turn_outcome` 非 `Completed`），覆盖 LLM 异常失败、用户取消、达到 `max_steps` 与进程崩溃重启未竟四类状态；每次均按最新会话配置重建 provider，支持切换模型/供应商后接力。
  - `TurnRequest` 新增 `resume_turn: bool` 与 `initial_step_index: u32`：复用末条 `Role::User` 的 `turn_seq`（置 `pre_persisted_user_seq = Some(turn_seq)` 且不触发 `UserMessagePersisted`，历史图片直接走常规水化），`initial_step_index` 取该回合已配对 `Assistant` 消息的步数（首步即失败为 `0`），同时本轮 `steps_completed` 从 `0` 重新起算以给 `MaxStepsExceeded` 续跑提供新一轮步数预算。
- `crates/agent-runtime/src/session_projection.rs`：
  - `SessionDetailDto` 新增 `resumable: bool`（无活跃运行且满足上述检查点条件时为 `true`）。
  - 投影同一 `turn_seq` 的多条 trace 时，若较早 `run_id` 的非 `Completed` trace 未配对任何 `Assistant` 消息且同回合存在更新 `run_id` trace，则忽略该旧存根步，防止首步重跑后出现空白步或重复失败步。

### 3. `runtime-dto`、`src-tauri` IPC 与最小 TS 消费闭环
- `crates/runtime-dto/src/{common,stream,trace,session}.rs`：
  - `IpcError` 新增 `category: Option<ErrorCategoryDto>`（`Transient | RateLimited | Auth | Billing | ContextOverflow | Fatal`）与 `retry_after_ms: Option<u64>`（`insufficient_quota` 等计费码归 `Billing`，`401/403` 归 `Auth`）。
  - `ChatStreamEvent` 新增 `StepAttemptFailed`、`StepRetryScheduled`、`StepRetryResolved`；`TraceStepDto` 新增 `attempts: Vec<TraceAttemptDto>`；`SessionDetailDto` 新增 `resumable: bool`；新增 `ResumeSessionInput`、`SkipRetryWaitInput`、`SkipRetryWaitAck`。
- `src-tauri/src/{commands/chat.rs, lib.rs}`、`capabilities/default.json`、`tests/config_contract.rs`、`tests/ipc_contract/acl.rs`：暴露 `resume_session` 与 `skip_retry_wait` 命令并同步权限清单、ACL 与命令合约。
- 运行 `bun run ipc:sync` 同步 `src/types/ipc-*.generated.ts`，并在 `src/services/chat.ts`、`src/services/ipc-error.ts`、`src/features/chat/timeline/step-reducer.ts`、`src/features/chat/state/use-chat-stream-runner.ts` 与 `src/test/{frontend-hygiene.test.ts, tauri-mock/router.ts}` 完成最小消费与命令同步（确保无死导出）。新测例并入既有测试文件，总变更文件控制在 25 个以内。

## 验收标准（含单一归属层验证）

- [ ] `agent-runtime` 单测验证：`RunControl` 能在重试退避期间唤醒并执行 `skip_retry_wait` 与 `cancel`；`resume_session` 覆盖失败、取消、`max_steps` 与崩溃重启未竟 4 类状态（且不写入多余 `Role::User` 消息）；切换模型后调用 `resume_session` 使用新模型接力；首步重跑与多步中途续跑的 `session_projection` 输出连续 `step_index` 且无重复用户气泡或存根失败步，`resumable` 判定准确。
  - check: `cargo test -p runtime-dto -p agent-runtime`
- [ ] `src-tauri` 合约与权限测试验证：新增命令在 `lib.rs`、capabilities、ACL 与自动生成权限文件中一致登记；`bun run ipc:check` 与 `bun run test`（含 `frontend-hygiene` 零死导出及命令清单校验）全绿。
  - check: `cargo test -p zach-agent --test integration; if ($LASTEXITCODE -eq 0) { bun run ipc:check }; if ($LASTEXITCODE -eq 0) { bun run test }`
- [ ] 全仓门禁全绿。
  - check: `python harness/bin/hx.py gate`

## 待澄清

无（8 项架构与交互决策已全部确认）。
