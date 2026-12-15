---
status: done
updated: 2026-12-15
task: T-167
---

# T-167：无头运行时 RunControl、通用检查点续跑与流/投影 DTO 契约

依据 [ADR-0034](../architecture/adr/0034-resilience-resumable-turns-and-run-control.md) 第 1、3、4、6 节与 [exec-plan](../exec-plans/active/resilience-and-run-control.md) Phase 1。依赖 [T-166](T-166-error-taxonomy-phased-timeouts-attempts-and-retry-engine.md) 合并。

## 目标

1. 在 `agent-runtime` 用统一 `RunControl` 取代 `RunRegistry` 内零散 `CancelSource`，实装 `cancel` 与 `skip_retry_wait` 内部能力。
2. 拆分 `ChatRuntime::send_message` 与 `ChatRuntime::resume_session`，按末轮 `last_user_seq` 对齐覆盖四类中断状态与切换模型后接力，保持工作区文件快照钩子与历史失败步/费用口径完整，保证 `step_index` 严格单调无碰撞。
3. 扩充已被既有入口引用的 `runtime-dto` 流/错误/投影契约（`IpcError`、`ChatStreamEvent`、`TraceStepDto`、`SessionDetailDto`）并同步 `bun run ipc:sync` 与前端 3 处最小穷举编译对齐（含既有 TS 测试夹具与 `src/test/tauri-mock/sessions.ts` 的 `resumable: false` 静态默认值补齐），确保全仓零死导出。

## 非目标

- 不在 `runtime-dto` 新增尚未被前端消费的命令 DTO（`ResumeSessionInput` / `SkipRetryWaitInput` / `SkipRetryWaitAck`），不在 `src-tauri` 注册 `resume_session` / `skip_retry_wait` 命令与权限文件，也不改动 `src/services/chat.ts` 或 `src/test/frontend-hygiene.test.ts`；仅允许为 `SessionDetailDto.resumable` 必填字段在既有 TS 测试夹具与 `src/test/tauri-mock/sessions.ts` 补齐 `resumable: false` 静态默认值，严禁新增命令路由或 Mock 处理器（上述命令桥接与最小前端消费在 `T-168` 一次性闭合，避免 H-045 死导出与超大 PR）。
- 不实现 Phase 2 `Steer` / `Follow-up` 队列与命令（留待 Phase 1 人类实测后拆 Spec）。

## 详细设计

### 1. `RunRegistry` 与 `RunControl` 接入
- `crates/agent-runtime/src/runtime/registry.rs`：`SessionSlot::Running` 将 `cancel: CancelSource` 替换为 `control: Arc<RunControl>`，对外提供槽位 `cancel` 与 `skip_retry_wait` 操作；`background.rs` 改调 `AgentRuntime::run_turn_with_control`。
- `crates/agent-runtime/src/runtime/progress.rs`：将 `AgentEvent::{StepAttemptFailed, StepRetryScheduled, StepRetryResolved}` 透传为对应的 `ChatStreamEvent`（事件字段严格对齐 ADR-0034 第 3 节）。

### 2. 检查点续跑 `resume_session` 与投影连续性
- `crates/agent-runtime/src/runtime/turn_runner.rs`、`prep.rs`、`background.rs` 与 `crates/agent-core/src/runtime/{mod,init}.rs`：
  - 保留 `send_message` 写入新 `Role::User` 消息的语义；新增 `resume_session(session_id)` 从 SQLite 最新已落盘历史启动检查点，不追加新 `Role::User` 消息。
  - 与 `session_projection` 共享单一纯函数校验可续跑条件：无活跃独占槽位、存在末条 `Role::User`（记其序号 `last_user_seq`）、末条持久化消息角色为 `Role::User | Role::Tool`，且**按 `turn_seq == last_user_seq` 匹配的有效终态**（沿用 `effective_turn_outcome` 口径）不存在或为 `Failed | Cancelled | MaxStepsExceeded`（既覆盖前轮 `Completed` 后次轮落盘 `User` 即崩溃的场景，也正确拦截 `MaxTokens` 补写 `[Assistant, Tool]` 后已 `Completed` 的轮次）；每次均按最新会话配置重建 provider，支持切换模型/供应商后接力。
  - `TurnRequest` 新增 `resume_turn: bool` 与 `initial_step_index: u32`：复用末条 `Role::User` 的 `last_user_seq`（置 `pre_persisted_user_seq = Some(last_user_seq)`，历史图片直接走常规水化）。`init.rs` **维持向 `self.hooks` 派发 `AgentEvent::UserMessagePersisted`**（保证 `TurnFileSnapshotHook` 锁定 `turn_seq` 锚点，续跑写文件正常落盘 `file_snapshots`），仅在 `background.rs` 当 `resume_turn == true` 时过滤不向前端发送 `ChatStreamEvent::UserMessageCommitted`。`initial_step_index` 取当前 `turn_seq` 已落盘 `traces` 的 `max(step_index) + 1`（无 trace 时为 `0`），彻底避免 Path 2 超窗恢复无 `Assistant` 步后的步号碰撞；本轮 `steps_completed` 从 `0` 重新起算，保证 `MaxStepsExceeded` 续跑拥有新一轮步数预算。
- `crates/agent-runtime/src/session_projection.rs`：
  - `SessionDetailDto` 新增 `resumable: bool`（与 `resume_session` 复用上述唯一判定函数）。
  - **完整保留同 `turn_seq` 下较早 `run_id` 的失败/取消 trace**（守住 ADR-0017 与既有 `step_alignment.rs` 3 项契约测试，同时保留跨模型重跑前 `attempts` 审计与总费用/用量口径一致性；按 `Role::User` 分回合天然不产生重复用户气泡）。

### 3. `runtime-dto` 流/错误/投影契约与最小 TS 编译对齐
- `crates/runtime-dto/src/{common,stream,trace,session}.rs`：
  - `IpcError` 新增 `category: Option<ErrorCategoryDto>`（`#[serde(rename_all = "snake_case")]`：`Transient | RateLimited | Auth | Billing | ContextOverflow | Fatal`）与 `retry_after_ms: Option<u64>`；`Auth` 同时覆盖 HTTP `401/403` 及无 `status_code` 的 SSE 错误码（`authentication_error` / `invalid_api_key` / `permission_denied`），`Billing` 覆盖 `insufficient_quota` / `quota_exceeded` / `billing_hard_limit_reached`。
  - `ChatStreamEvent` 新增 `StepAttemptFailed`、`StepRetryScheduled`、`StepRetryResolved`（附带被同文件直接引用的 `ProviderRecoveryActionDto`、`RetryResolutionDto`）；`TraceStepDto` 新增 `attempts: Vec<TraceAttemptDto>`；`SessionDetailDto` 新增 `resumable: bool`。
- 运行 `bun run ipc:sync` 同步 `src/types/ipc-{common,chat}.generated.ts`（全部新增类型均在同文件内被既有已消费顶层类型直接引用，零孤立死导出），仅在 `src/services/ipc-error.ts`、`src/features/chat/timeline/step-reducer.ts` 与 `src/features/chat/state/use-chat-stream-runner.ts` 做新增 `ChatStreamEvent` 变体与 `IpcError` 字段的最小穷举编译对齐，并在既有 TS 测试夹具与 `src/test/tauri-mock/sessions.ts` 仅补齐 `SessionDetailDto.resumable: false` 静态默认值（严禁新增命令路由或 Mock 处理器）。新测例并入既有测试文件。

## 验收标准（含单一归属层验证）

- [x] `agent-runtime` 与 `runtime-dto` 单测验证：`RunControl` 能在重试退避期间唤醒并执行 `skip_retry_wait` 与 `cancel`；`ChatRuntime::resume_session` 覆盖失败、取消、`max_steps` 与崩溃重启未竟（含「Turn 0 Completed + Turn 1 落盘 User 后无 `turn_outcomes` 崩溃」边界及「`MaxTokens` 已 `Completed` 不可续跑」反例），且不写入多余 `Role::User` 消息；绑定工作区会话续跑修改文件可正常写入 `file_snapshots`；切换模型后调用 `resume_session` 使用新模型接力；首步重跑与 Path 2 超窗后续跑的 `session_projection` 保留历史失败步与 `attempts`/费用口径且 `step_index` 单调递增无碰撞，`resumable` 判定与 `ErrorCategoryDto`（含无 `status_code` SSE 鉴权/计费错误码）映射准确。
  - check: `cargo test -p runtime-dto -p agent-runtime`
- [x] TS 契约与前端卫生校验验证：`bun run ipc:check` 与 `bun run test`（含 `frontend-hygiene` 零死导出与穷举编译校验）全绿。
  - check: `bun run ipc:check; if ($LASTEXITCODE -eq 0) { bun run test }`
- [x] 全仓门禁全绿。
  - check: `python harness/bin/hx.py gate`

## 待澄清

无（8 项架构与交互决策已全部确认）。
