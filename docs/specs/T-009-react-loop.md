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
  - 实现 `ResponseAccumulator`：消费 `ModelStreamEvent` 流并按块 `index` 拼装文本、思考、`ThinkingOpaque` 与 `ToolUse` JSON 入参，在流结束时输出完整 `ModelResponse`；遇到畸形工具入参 JSON 返回明确的 `CoreError::Provider`。
  - 实现 `AgentRuntime` / `run_turn` 调度循环：串联 `Context::prepare` → `Hook::before_model` → `ModelProvider::stream` → `ResponseAccumulator` → 工具路由与按序执行 → `Hook::after_tool` → `Storage` 持久化 → `Hook::on_event` 与外部事件接收端。
  - 实现 `ApprovalBroker`（基于 `Mutex` + `Waker` 的 `ApprovalHandler` 实现）：支持 `Hook::before_tool` 返回 `RequireApproval` 时在循环内挂起，外部解析批准或拒绝后原地恢复，并响应 `CancelToken` 中断；未配置 `ApprovalHandler` 时默认失败关闭。
  - 新增 `crates/agent-core/tests/react_loop.rs`，使用内存 mock `ModelProvider`、`Tool`、`Storage`、`Context` 与 `Hook` 覆盖所有分支与异常路径。
- **不做**：
  - 不接入真实网络、SQLite 或钥匙串；
  - 不实现同一轮内多工具并发执行（M1 按模型返回顺序串行执行，避免流内多张审批卡竞态）；
  - 不编写具体安全策略规则或上下文裁剪算法（留给 `T-020` 与 `T-025`）。

## 行为规格
- 给定 mock `ModelProvider` 分片流式返回文本块并以 `StopReason::EndTurn` 结束，当运行循环，那么实时发出 `ModelStream` 增量，随后发出文本完整拼装的 `ModelCompleted` 与 `RunFinished(Completed)`，用量正确且不触发工具。
- 给定第 1 步模型返回 `StopReason::ToolUse` 含 2 个工具调用（第 1 个成功，第 2 个返回 `ToolOutput { is_error: true }`），第 2 步返回 `EndTurn`，当运行循环，那么按顺序执行 2 个工具，第 2 次模型请求包含 `Assistant(ToolUse×2)` 与 `Tool(ToolResult×2)`，两步 `TokenUsage` 正确累加。
- 给定循环处于流式接收、工具执行或审批等待任意阶段，当触发 `CancelSource::cancel()`，那么循环及时中止，发出 `RunFinished(Cancelled)` 并保留已累计的 `TokenUsage`；若在模型发出 `ToolUse` 后取消，写回会话历史前必须为未完成工具补齐 `is_error: true` 取消结果（或整体回滚未完成工具轮），不得留下未配对的 `ToolUse`。
- 给定 `Hook::before_tool` 返回 `RequireApproval`，当已配置 `ApprovalBroker` 时，循环发出 `ApprovalRequested` 并挂起（不提前执行工具）；收到批准后发出 `ApprovalResolved(approved: true)`、执行工具并继续循环；收到拒绝后发出 `ApprovalResolved(approved: false)`、跳过 `Tool::execute` 并把拒绝原因作为错误工具结果喂回模型。
- 给定 `Hook::before_tool` 返回 `RequireApproval` 但未提供 `ApprovalHandler`，当调度该工具，那么默认拒绝执行并返回错误工具结果。
- 给定一次含 1 个需审批工具调用的 2 步运行，当记录全部 `AgentEvent`，那么事件顺序严格为：`RunStarted` → `StepStarted(0)` → `ModelStream*` → `ModelCompleted` → `ToolCallStarted` → `ApprovalRequested` → `ApprovalResolved` → `ToolCallFinished` → `StepFinished(0)` → `StepStarted(1)` → `ModelStream*` → `ModelCompleted` → `StepFinished(1)` → `RunFinished`。
- 给定多个 `Hook` 对同一工具分别返回 `Allow`、`RequireApproval`、`Deny`，当执行前判定，那么按 `Deny > RequireApproval > Allow` 生效；`after_tool` 可拦截或修改工具输出；`before_model` 可中止本次请求。
- 给定模型持续返回 `ToolUse` 达到 `max_steps`，或 provider/tool 返回错误，当运行循环，那么在 `max_steps` 处以 `MaxStepsReached` 终止，错误场景向上返回 `CoreError` 并发出终态事件，不吞错。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | ReAct 循环单测覆盖纯文本、多轮工具、3 处取消时机、审批挂起恢复与失败关闭、事件顺序、Hook 优先级、步数上限与错误分支 | `cargo test -p agent-core --test react_loop` |
| A2 | 微内核依赖边界（严禁引入 `tokio`）与全工作区门禁通过 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && python harness/bin/hx.py check slop && python harness/bin/hx.py check docs` |

## 设计要点
- 依赖前置任务 [T-008](T-008-ir-and-spi.md) 的 IR 与 SPI，结构决策见 [ADR-0007](../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md)。
- 异步测试驱动只允许使用纯 `std::task::Wake` 小助手或 `[dev-dependencies]` 中的 `futures-executor`（不得引入 `tokio`），确保 [layering.rs](../../crates/agent-core/tests/layering.rs) 通过。
- 审批挂起时同时监听 `CancelToken` 与审批回调，避免用户点“停止”后循环卡死在等待人工确认处。

## 待澄清
（无）
