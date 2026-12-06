---
status: todo
updated: 2026-12-06
task: T-039
---

# T-039 实时模型进度流事件契约与双端最小接入

## 目标
在不改动 `agent-core` 与 SQLite Schema v4 的前提下，新增纯瞬态脱敏流事件 `model_progress`（承载实时模型快照、首字 TTFT 与部分真实用量），并在前端状态层接入流中非破坏性合并与审批等待计时暂停/恢复状态，保证全量现有 UI 与 E2E 测试保持通过。

## 背景与现状
- `crates/agent-core/src/runtime.rs:455-556, 1413-1426, 1520-1535` 在全部 `before_model` Hooks 执行后立即启动 `model_started` 计时，并在流消费循环经 `acc.push` 校验后把所有 `ModelStreamEvent` 广播至 `event_sink`。
- `src-tauri/src/dto.rs:1260` 的 `project_agent_event` 当前整体丢弃 `AgentEvent::ModelStream` 中的 `MessageStart` 与 `MessageDelta`。
- `crates/provider-anthropic/src/sse.rs:285-294, 601-618` 在流首 `MessageStart` 即携带真实 `model`、`input_tokens`、`cache_read_tokens`、`cache_creation_tokens`，同时上游会填入占位的 `output_tokens`（如 `1` 或 `2`）。
- `src-tauri/src/runtime.rs:1645-1780` 当前仅挂载可选 `SessionApprovalHook`，尚未挂载步内 `LiveModelProgressTracker`；`src/app/App.tsx:1052-1091` 处理 `approval_requested` 与 `approval_resolved` 时未同步刷新转录步骤。
- 契约见 [ADR-0019](../architecture/adr/0019-live-model-progress-and-structured-step-metrics-ui.md) 第 1 节（`proposed`，随下游 [T-040](T-040-live-timers-and-structured-step-ui.md) 合并后转为 `accepted`）。

## 范围
- 做：
  - **IPC 事件与静态投影（`src-tauri/src/dto.rs`）**：
    - 新增 `PartialUsageDto`（6 个字段：`input_tokens`、`output_tokens`、`cache_read_tokens`、`cache_creation_tokens`、`reasoning_tokens`、`total_tokens`，全部为 `Option<u64>` 且带 `#[serde(default, skip_serializing_if = "Option::is_none")]`）。
    - `ChatStreamEvent` 新增 `ModelProgress { step_index: u32, #[serde(default, skip_serializing_if = "Option::is_none")] model: Option<String>, #[serde(default, skip_serializing_if = "Option::is_none")] first_token_ms: Option<u64>, #[serde(default, skip_serializing_if = "Option::is_none")] usage: Option<PartialUsageDto> }`（序列化 `type: "model_progress"` 与 `camelCase` 字段），递归序列化绝对不含 `Value::Null`，严禁透传 `response_id`/`content`/`ReasoningOpaque`/`signature`/`payload`/`item_id`/`data`。
    - `project_agent_event` 静态投影 `ModelStreamEvent::MessageStart`（非空白 `model` + 仅提取 `input_tokens`/`cache_read_tokens`/`cache_creation_tokens`，显式忽略占位的 `output_tokens` 及 `reasoning_tokens`/`total_tokens`；过滤后 6 项全为 `None` 时必须折叠为 `usage: None`，严禁序列化出 `"usage": {}`；若 `model` 与 `usage` 均为空则返回 `None`）与 `ModelStreamEvent::MessageDelta`（提取非空 `PartialUsageDto`，6 项均为空折叠为 `None` 并返回 `None`）。
  - **宿主运行时 Tracker 与末位 Hook（`src-tauri/src/runtime.rs`）**：
    - 在 `run_hooks` 末尾固定挂载轻量 `LiveModelProgressHook`（实现 `Hook::before_model`）并关联 `LiveModelProgressTracker`；`before_model` 记录步内 `model_started = Instant::now()` 与改模后的非空白 `model_request.model`。
    - 在 `run_turn_with_sink` 中，`LiveModelProgressTracker` 复用与 `agent-core::runtime::is_first_token_event` 一致的首字判据（非空 `Text`/`Thinking`/`ToolInputJson` 增量，或 `BlockStart(ToolUse | RedactedThinking)`）：每步首次命中时立即发出 `ModelProgress { step_index, first_token_ms: Some(ms), .. }`（排序严格先于同事件投影的 `text_delta`/`thinking_delta`/`redacted_thinking`，且对无前端增量事件的 `BlockStart(ToolUse)` 与 `ToolInputJson` 同样实时锁定）；若前序 `before_model` 改写了 `model_request.model`（与 `StepStarted.model` 不同且非空白），在未被 `MessageStart` 刷新前随首个 `ModelProgress` 透传该非空白 `model`；`ModelFinished` 到达时仍以 `agent-core` 权威值覆盖。
  - **前端类型、纯函数归并与黄金契约（`src/types/chat.ts`、`src/features/chat/{trace-steps.ts,trace-steps.test.ts}`、`src/app/{App.tsx,App.test.tsx}`、`src/test/fixtures/session-ipc-golden.json`、`src/test/ipc-golden-contract.test.ts`、`src-tauri/tests/{ipc_contract.rs,chat_bridge.rs}`）**：
    - `src/types/chat.ts` 新增 `PartialTokenUsageDto` 与 `ChatStreamEvent` 的 `model_progress` 分支。
    - `TimelineStep` 增纯视图层字段 `liveUsage?: PartialTokenUsageDto`、`startedAtMs?: number`、`pausedAtMs?: number`、`excludedWaitMs?: number`；`TimelineToolCall` 增 `startedAtMs?: number`、`pausedAtMs?: number`、`excludedWaitMs?: number`；`stripLiveOutput` 剥离上述全部视图层字段（连同 `textBlocks` 与 `call.liveOutput`），不污染 `TraceStepDto`。
    - `applyStepEvent(steps, runId, event, nowMs = Date.now())`：`step_started`/隐式建步初始化步计时，`tool_call_started` 初始化工具计时，`tool_output_delta` 更新 `liveOutput` 时保留工具的 `startedAtMs`/`pausedAtMs`/`excludedWaitMs`，`tool_call_finished` 清理工具瞬态计时；`model_progress` 非破坏性合并 `liveUsage`、刷新非空白 `model`、首次锁定 `firstTokenMs`；`approval_requested` 为运行中所属步与匹配工具置 `pausedAtMs: nowMs`（已暂停不覆盖），`approval_resolved` 累加等待时长至 `excludedWaitMs` 并清除 `pausedAtMs`；`model_finished`/`step_finished` 收敛时清空 `liveUsage`（`step_finished` 同步清理步瞬态计时字段）；`closeRunningSteps` 在终态闭合运行态并同步清空 `liveUsage` 与步/工具全部瞬态计时字段（`startedAtMs`/`pausedAtMs`/`excludedWaitMs`），保持当屏终态、回退快照与 SQLite 重载口径一致。
    - `App.tsx` `handleStreamEvent` 保持穷尽分支并在 `model_progress`、`approval_requested`、`approval_resolved` 同步调用 `syncSteps()` 刷新步骤。
    - 更新黄金夹具与双端契约/桥接/单元测试（断言数量只增不减）。
- 不做：
  - 修改 `crates/agent-core/`、`crates/storage-sqlite/` 或 SQLite Schema v4。
  - 修改 `T-038` 既有 `formatStepSummary`/`formatStepMetrics`/`formatStepHeader` 文案、`StepTimeline.tsx` 或 `ChatWorkspace.tsx` 布局（留待 [T-040](T-040-live-timers-and-structured-step-ui.md)）。

## 行为规格
- 给定 `ModelStreamEvent::MessageStart` 携带 `response_id: Some("msg_1")`、`model: Some("claude-sonnet-4-5-20250929")` 与 `usage: Some({ input_tokens: Some(1500), output_tokens: Some(2), cache_read_tokens: Some(1000), cache_creation_tokens: Some(180) })`，当执行 `project_agent_event` 时，那么产出 `ChatStreamEvent::ModelProgress` 仅含 `model` 与 `usage: { inputTokens: 1500, cacheReadTokens: 1000, cacheCreationTokens: 180 }`（`outputTokens` 必被忽略并省略键），JSON 序列化不含 `responseId`/`response_id` 或任何 `Value::Null`；给定 `MessageStart` 仅含非空白 `model` 与占位 `output_tokens: Some(1)`，那么 `usage` 折叠为 `None`（绝不序列化 `"usage": {}`）；给定 `MessageStart` 与 `MessageDelta` 的模型与有效用量字段均为空，那么 `project_agent_event` 返回 `None`。
- 给定 `Hook::before_model` 将模型从 `"router-auto"` 改写为 `"gpt-4o-mini"` 且上游仅发出 `MessageStart { model: None, usage: None }` 并在 30ms 后触发 `BlockStart(ToolUse)`，当流经 `LiveModelProgressTracker` 时，那么在 `MessageStart` 或首个命中时透传 `model: "gpt-4o-mini"`，并在 `BlockStart(ToolUse)` 命中时立即发出带 `first_token_ms: Some(...)` 的 `model_progress`；对 `Text`/`Thinking` 首字增量，该 `model_progress` 严格先于对应的 `text_delta`/`thinking_delta` 发出。
- 给定同一运行步依次收到 `model_progress({ model: "claude-sonnet-4-5-20250929", usage: { inputTokens: 1500, cacheReadTokens: 1000 } })` → `model_progress({ firstTokenMs: 320 })` → `model_progress({ usage: { outputTokens: 80 } })`，当经 `applyStepEvent` 归并时，那么 `step.liveUsage` 非破坏性保留 `inputTokens: 1500` 与 `cacheReadTokens: 1000` 并合入 `outputTokens: 80`，`step.firstTokenMs` 锁定 `320`；随后 `model_finished` 到达时覆盖权威字段并清空 `step.liveUsage`。
- 给定运行步在 `t = 1000` 开始、工具在 `t = 1200` 开始、在 `t = 1300` 收到 `tool_output_delta`、在 `t = 1500` 收到 `approval_requested`、在 `t = 6500` 收到 `approval_resolved`，那么 `tool_output_delta` 不得丢失工具的 `startedAtMs: 1200`，步与匹配工具分别记录 `pausedAtMs: 1500`，并在恢复后清除 `pausedAtMs` 且累加 `excludedWaitMs: 5000`；当流中途取消或失败调用 `closeRunningSteps` 时，同步清空步的 `liveUsage` 与步/工具全部瞬态计时字段；随后经 `stripLiveOutput` 剥离后，产出对象不含 `liveUsage`/`textBlocks`/`startedAtMs`/`pausedAtMs`/`excludedWaitMs` 与工具 `liveOutput`/`startedAtMs`/`pausedAtMs`/`excludedWaitMs`。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `src-tauri` 契约与桥接测试覆盖 `PartialUsageDto`/`ModelProgress` 序列化递归零 `Value::Null` 与禁空 `"usage": {}`、`MessageStart` 过滤占位 `output_tokens`、空事件跳过、零密文/零正文/零 `response_id` 泄露、`BlockStart(ToolUse)`/`ToolInputJson` 与 `Text`/`Thinking` 首字时序、`before_model` 改模透传、`ModelFinished` 权威覆盖及黄金夹具对齐 | `cargo test -p zach-agent` |
| A2 | 前端类型检查与契约/纯函数/应用测试覆盖 `model_progress` 穷尽分支、`liveUsage` 非破坏性合并与收敛/取消清理、`tool_output_delta` 保留工具计时、审批暂停/恢复等待累计、`stripLiveOutput` 完整剥离、`App.tsx` 同步刷新步骤及黄金流事件往返 | `bun run typecheck && bun run test -- src/test/ipc-golden-contract.test.ts src/features/chat/trace-steps.test.ts src/app/App.test.tsx` |
| A3 | 既有 `T-038` UI 与 E2E 测试在不改组件布局下保持全绿 | `bun run test:e2e -- e2e/step-timeline.spec.ts` |
| A4 | 全工作区门禁通过 | `python harness/bin/hx.py gate` |

## 设计要点
- 完整契约见 [ADR-0019](../architecture/adr/0019-live-model-progress-and-structured-step-metrics-ui.md) 第 1 节。涉及 IPC 流事件契约与双端黄金夹具，风险等级为 `high`，实现 PR 须调用 `reviewer` 审查。
- 涉及文件：`src-tauri/src/{dto.rs,runtime.rs}`、`src-tauri/tests/{ipc_contract.rs,chat_bridge.rs}`、`src/test/fixtures/session-ipc-golden.json`、`src/test/ipc-golden-contract.test.ts`、`src/types/chat.ts`、`src/features/chat/{trace-steps.ts,trace-steps.test.ts}`、`src/app/{App.tsx,App.test.tsx}`。预计生产代码 diff 约 220–320 行，含测试总 diff 控制在 1,100 行内（≤ 15 个文件）。

## 待澄清
（无；人类已于 2026-12-06 确认所有产品与边界取舍。）
