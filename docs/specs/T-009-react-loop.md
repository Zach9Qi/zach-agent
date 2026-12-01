---
status: draft
updated: 2026-12-01
task: T-009
---

# T-009 可中断 ReAct 循环

## 目标
在 `agent-core` 中实现不依赖具体模型协议、存储引擎或桌面壳的可中断 ReAct 执行循环，统一流式块收敛、多轮工具调用、取消中断、审批挂起恢复与生命周期事件顺序。

## 范围
- **做**：
  - 实现 `ResponseAccumulator`：消费 `ModelStreamEvent` 流并按块 `index` 拼装 `Text`、`Thinking`、`ThinkingOpaque`、`RedactedThinking` 与 `ToolUse` JSON 入参，按 [ADR-0007](../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md) 字段级最新非 `None` 规则合并 `MessageStart` / `MessageDelta` 中的 `PartialUsage`；工具入参累积为空串 `""` 时按空对象 `{}` 解析，非空畸形 JSON 返回 `CoreError::Provider { retryable: false, .. }`；未收到 `MessageStop` 提前断流或块未闭合返回 `CoreError::Provider { retryable: true, .. }`。
  - 实现 `AgentRuntime` / `run_turn` 调度循环：每步串联 `Context::prepare` → `Hook::before_model` → `ModelProvider::stream` → `ResponseAccumulator` → 工具路由（未注册工具名转为 `ToolOutput { is_error: true }` 回喂模型）与按序执行 → `Hook::after_tool` → `Storage` 持久化 → `Hook::on_event` 与外部事件接收端；受控终态（`Completed` / `Cancelled` / `MaxStepsExceeded`）返回 `Ok(RunResult)`，未恢复错误发出 `RunFinished(Failed)` 并向上返回 `Err(CoreError)`。
  - 实现 `ApprovalBroker`（基于 `Mutex` + `Waker` 的 `ApprovalHandler` 实现）：支持 `Hook::before_tool` 返回 `RequireApproval` 时在循环内挂起，外部解析批准或拒绝后原地恢复，并响应 `CancelToken` 中断；未配置 `ApprovalHandler` 时默认失败关闭。
  - 新增 `crates/agent-core/tests/react_loop.rs`，使用内存 mock `ModelProvider`、`Tool`、`Storage`、`Context` 与 `Hook` 覆盖所有正常、边界与异常路径。
- **不做**：
  - 不接入真实网络、SQLite 或钥匙串；
  - 不实现同一轮内多工具并发执行（M1 按模型返回顺序串行执行，避免流内多张审批卡竞态）；
  - 不编写具体安全策略规则或上下文裁剪算法（留给 `T-020` 与 `T-025`）。

## 行为规格
- 给定 mock `ModelProvider` 分片流式返回文本块与 `Thinking` / `ThinkingOpaque` / `RedactedThinking`，且在 `MessageStart` 上报输入/缓存与初始 `output_tokens: 1`、在 `MessageDelta` 仅上报 `output_tokens: 42`（以及另一用例末两块拆分 `stop_reason` 与 `usage`），当运行循环，那么实时发出 `ModelStream` 增量，收敛后的 `ModelResponse` 完整保留全部块、输入/缓存 token 且 `output_tokens == 42`，返回 `Ok(RunResult { outcome: RunOutcome::Completed, .. })`。
- 给定 `ResponseAccumulator` 遇到无参工具空 `ToolInputJson("")`、非空畸形 JSON（如 `"{bad"`）、或未收到 `MessageStop` 提前断流，当收敛流，那么空串解析为 `{}`，畸形 JSON 返回 `Err(CoreError::Provider { retryable: false, .. })`，提前断流返回 `Err(CoreError::Provider { retryable: true, .. })`。
- 给定第 1 步模型返回 `StopReason::ToolUse` 含 2 个已注册工具（第 1 个成功，第 2 个返回 `ToolOutput { is_error: true }`）或调用未注册工具名，第 2 步返回 `EndTurn`，当运行循环，那么按顺序执行工具、未注册工具名生成 `is_error: true` 错误结果而不崩循环，第 2 步 `Context::prepare` 收到包含 `Assistant(ToolUse)` 与 `Tool(ToolResult)` 的最新历史且模型收到 `PreparedContext`，两步 `TokenUsage` 正确累加。
- 给定循环处于流式接收、工具执行或审批等待任意阶段，当触发 `CancelSource::cancel()`，那么循环及时中止，发出 `RunFinished(Cancelled)` 并返回 `Ok(RunResult { outcome: RunOutcome::Cancelled, .. })` 且保留已累计的 `TokenUsage`；若单步含多个 `ToolUse` 且前序工具已完成而在后序工具执行或审批处取消，必须保留已完成工具的真实 `ToolResult` 并为全部未完成工具补齐 `is_error: true` 取消结果，在步末将配对完整的 `Assistant(ToolUse×N)` + `Tool(ToolResult×N)` 原子写入 `Storage`，绝不回滚已执行工具记录也不留下未配对的 `ToolUse`。
- 给定 `Hook::before_tool` 返回 `RequireApproval`，当已配置 `ApprovalBroker` 时，循环发出 `ApprovalRequested` 并挂起（不提前执行工具）；收到批准后发出 `ApprovalResolved(approved: true)`、执行工具并继续循环；收到拒绝后发出 `ApprovalResolved(approved: false)`、跳过 `Tool::execute` 并把拒绝原因作为错误工具结果喂回模型。
- 给定 `Hook::before_tool` 返回 `RequireApproval` 但未提供 `ApprovalHandler`，当调度该工具，那么默认拒绝执行并返回错误工具结果。
- 给定一次含 1 个需审批工具调用的 2 步运行，当记录全部 `AgentEvent`，那么事件顺序严格为：`RunStarted` → `StepStarted(0)` → `ModelStream*` → `ModelCompleted` → `ToolCallStarted` → `ApprovalRequested` → `ApprovalResolved` → `ToolCallFinished` → `StepFinished(0)` → `StepStarted(1)` → `ModelStream*` → `ModelCompleted` → `StepFinished(1)` → `RunFinished`。
- 给定多个 `Hook` 对同一工具分别返回 `Allow`、`RequireApproval`、`Deny`，当执行前判定，那么按 `Deny > RequireApproval > Allow` 生效；`after_tool` 可拦截或修改工具输出；`before_model` 可中止本次请求。
- 给定模型持续返回 `ToolUse` 达到 `max_steps`，那么发出 `RunFinished(MaxStepsExceeded)` 并返回 `Ok(RunResult { outcome: RunOutcome::MaxStepsExceeded, .. })`；给定 `Context::prepare`、`Storage` 或 `ModelProvider` 返回非取消 `CoreError`，那么发出 `RunFinished(Failed)` 并向上返回 `Err(CoreError)`，不吞错。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | ReAct 循环单测覆盖纯文本与思考块累积、`PartialUsage` 跨事件合并、空/畸形工具 JSON 与缺 `MessageStop` 断流、多轮与未知工具、3 处取消时机与部分工具完成写回、审批挂起恢复与失败关闭、事件顺序、Hook 优先级、`Context`/`Storage` 透传、步数上限与错误分支 | `cargo test -p agent-core --test react_loop` |
| A2 | 微内核依赖边界（严禁引入 `tokio`）与全工作区门禁通过 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && python harness/bin/hx.py check slop && python harness/bin/hx.py check docs` |

## 设计要点
- 依赖前置任务 [T-008](T-008-ir-and-spi.md) 的 IR 与 SPI，结构决策见 [ADR-0007](../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md)。
- 异步测试驱动只允许使用纯 `std::task::Wake` 小助手或 `[dev-dependencies]` 中的 `futures-executor`（不得引入 `tokio`），确保 [layering.rs](../../crates/agent-core/tests/layering.rs) 通过。
- 审批挂起时同时监听 `CancelToken` 与审批回调，避免用户点“停止”后循环卡死在等待人工确认处。

## 待澄清
（无）
