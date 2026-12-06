---
status: done
updated: 2026-12-06
task: T-037
---

# T-037 单步模型名、首字/模型计时、Schema v4 与流事件/DTO 契约

## 目标
打通单步调用模型名、首字响应耗时（TTFT）与纯模型生成耗时从 `agent-core` 到 SQLite v4、`src-tauri` 流事件（新增脱敏 `model_finished`）与历史 DTO 及前端类型/归并层的全链路契约，并通过双端黄金夹具与集成测试锁定。

## 背景与现状
- `crates/agent-core/src/ir.rs:353-413, 505-526` 与 `runtime.rs:393-600, 1241-1453` 目前仅统计扣除了审批挂起的整步 `duration_ms`，未记录 `first_token_ms` 与 `model_duration_ms`；`AgentEvent::StepStarted` 不含 `model`；`StepTrace::observe_response` 未过滤空白 `response.model`。
- `crates/storage-sqlite/src/schema.rs:10, 39-58` 当前为 `CURRENT_SCHEMA_VERSION = 3`（`traces` 共 18 列）。
- `src-tauri/src/dto.rs:840-861, 1010-1220` 的 `project_agent_event` 整体丢弃 `AgentEvent::ModelCompleted`，工具执行或审批挂起期间前端无法提前获取模型名、TTFT 与 Token 用量。
- 契约见 [ADR-0018](../architecture/adr/0018-step-model-timing-and-directional-tokens.md) 第 1–3 节（`proposed`，随下游 [T-038](T-038-step-metrics-and-directional-tokens-ui.md) 合并后转为 `accepted`）。

## 范围
- 做：
  - **`crates/agent-core/`（`ir.rs`、`runtime.rs`）**：
    - `TraceEntry` 新增 `first_token_ms: Option<u64>`、`model_duration_ms: Option<u64>`（`#[serde(default, skip_serializing_if = "Option::is_none")]`）。
    - `AgentEvent::StepStarted` 新增 `#[serde(default, skip_serializing_if = "Option::is_none")] model: Option<String>`；`AgentEvent::ModelCompleted` 新增 `#[serde(default, skip_serializing_if = "Option::is_none")] model: Option<String>`（填入合并后的权威 `StepTrace.model`，保留 `response.model` 原始上游值）、`#[serde(default, skip_serializing_if = "Option::is_none")] first_token_ms: Option<u64>` 与 `#[serde(default)] model_duration_ms: u64`；`AgentEvent::StepFinished` 新增 `#[serde(default, skip_serializing_if = "Option::is_none")] first_token_ms: Option<u64>`、`#[serde(default, skip_serializing_if = "Option::is_none")] model_duration_ms: Option<u64>`。
    - `StepStarted` 保持在 `context.prepare` 之前发出并携带 `model: Some(request.model.clone())`；`before_model` hooks 循环后若 `model_request.model` 非空白，同步刷新 `StepTrace.model`；`model_started = Instant::now()` 设在 `before_model` 之后、`provider.stream(...)` 调用前；
    - TTFT（`first_token_ms`）仅在首次收到通过 `acc.push` 校验的有效内容事件时停表：`BlockDelta { delta: Text(s) | Thinking(s) | ToolInputJson(s), .. }` 且 `!s.is_empty()`，或 `BlockStart { kind: ToolUse { .. } | RedactedThinking { .. }, .. }`；`MessageStart` 与空 `BlockStart(Text | Thinking)` 不触发，空输出响应为 `None`；
    - 收到有效 `MessageStart { model: Some(m), .. }` 且 `!m.trim().is_empty()` 时立即刷新 `StepTrace.model`，`observe_response` 仅以非空白 `response.model` 覆盖；
    - `model_duration_ms` 在 `acc.finish()` 成功或模型阶段（`provider.stream` / 流消费 / `acc.finish()`）报错或取消时冻结为 `Some(duration_to_ms(model_started.elapsed()).max(first_token_ms.unwrap_or(0)))`；未进入模型阶段（步间取消边界、`context.prepare`/`before_model` 报错或取消）为 `None`；`StepTrace::to_entry` 保证已发起模型请求满足 `first_token_ms <= model_duration_ms <= duration_ms`。
  - **`crates/storage-sqlite/`（`schema.rs`、`lib.rs`）**：
    - `CURRENT_SCHEMA_VERSION` 递增为 `4`；`traces` 表新增 `first_token_ms INTEGER NULL`、`model_duration_ms INTEGER NULL`（共 20 列）；拒绝非 `0`/`4` 版本（含 `v1`/`v2`/`v3`）且零改写；
    - `validate_traces_batch`、`prepare_traces_batch`、`append_traces`、`load_traces` 与 `decode_trace_row` 同步校验并读写新列（负值报错 `CoreError::Storage`）。
  - **`src-tauri/`（`dto.rs`、`session_projection.rs`）与前端契约同步接入（`src/types/chat.ts`、`src/features/chat/trace-steps.ts`、`src/app/App.tsx`）**：
    - `TraceStepDto` 新增 `first_token_ms` / `model_duration_ms`（TS：`firstTokenMs?: number`、`modelDurationMs?: number`）。
    - `ChatStreamEvent::StepStarted` 增 `#[serde(default, skip_serializing_if = "Option::is_none")] model: Option<String>`（TS `model?: string`）；`StepFinished` 增 `#[serde(default, skip_serializing_if = "Option::is_none")] first_token_ms: Option<u64>`、`#[serde(default, skip_serializing_if = "Option::is_none")] model_duration_ms: Option<u64>`；新增 `ModelFinished`（TS `type: "model_finished"`）：由 `project_agent_event` 从 `AgentEvent::ModelCompleted` 投影，仅含标量字段（`step_index`、`#[serde(default, skip_serializing_if = "Option::is_none")] model` 优先取非空白 `AgentEvent::ModelCompleted.model` 否则回退非空白 `response.model`、`#[serde(default, skip_serializing_if = "Option::is_none")] first_token_ms`、`model_duration_ms`、`usage`、`#[serde(default, skip_serializing_if = "Option::is_none")] stop_reason`，其中 `StopReason::Other` 经 `redact_text_shared` 脱敏），**严禁泄露 `response.content` 及任何 `ReasoningOpaque`/`signature`/`payload`/`item_id`/`data`**。
    - `session_projection.rs`：`step_from_trace` 透传 `first_token_ms`/`model_duration_ms`，`fallback_step` 置 `None`。
    - `src/features/chat/trace-steps.ts`（`applyStepEvent`）与 `src/app/App.tsx`（`handleStreamEvent`）同步接入 `step_started.model`、`model_finished` 与 `step_finished` 新字段并保持穷尽分支；更新 `src/test/fixtures/session-ipc-golden.json`、`src-tauri/tests/{ipc_contract.rs,chat_bridge.rs}` 与 `src/test/ipc-golden-contract.test.ts`（在 `ipc_contract.rs` 新增对含 `None` 的 `ChatStreamEvent`/`TraceStepDto` 变体序列化递归零 `Value::Null` 的结构化契约检查，并增加含 `first_token_ms: None`/`model: None` 的省略断言；更新黄金样本断言时保证各文件断言总数只增不减）。
- 不做：
  - 修改既有 `formatStepSummary`、`formatStepHeader`、步头/详情区视觉组件渲染及 `mergeTerminalSteps`（留待 [T-038](T-038-step-metrics-and-directional-tokens-ui.md)）。
  - 编写 SQLite `v3 -> v4` 数据迁移或旧版 DTO 双字段兼容层。

## 行为规格
- 给定 `request.model = "router-auto"`、`before_model` 将 `model_request.model` 改为 `"gpt-4o-mini"` 且上游仅发出 `MessageStart { model: None }`（或空白模型），那么 `StepStarted` 携带 `"router-auto"`，而 `ModelCompleted`、`ModelFinished`、`StepFinished` 与落盘 `TraceEntry` 均记录 `"gpt-4o-mini"`，且工具期取消时前端快照与 SQLite 落盘模型名一致；给定上游 `MessageStart` 返回非空白快照模型 `"claude-sonnet-4-5-20250929"`，那么 `ModelCompleted`、`ModelFinished`、`StepFinished` 与落盘 `TraceEntry` 均刷新为 `"claude-sonnet-4-5-20250929"`，即便在 `MessageStart` 之后断流或取消，落盘 `TraceEntry.model` 仍保留该快照模型。
- 给定 `context.prepare` 耗时 50ms、`before_model` 耗时 40ms、`provider.stream` 在 30ms 后产生空 `BlockStart(Text)`、再过 25ms 产生首个非空 `BlockDelta::Text("你")`，之后 60ms 结束模型流并执行 80ms 工具与 500ms 人工审批等待，那么 `first_token_ms` 不包含 `context`/`before_model` 与空 `BlockStart` 耗时、`model_duration_ms` 不包含工具与审批等待，且严格满足 `first_token_ms <= model_duration_ms <= duration_ms`。
- 给定仅产生 `MessageStart` + 空 `BlockStart(Text)` + `MessageStop` 的空输出响应，那么 `first_token_ms` 为 `None`、`model_duration_ms` 为 `Some(...)`；给定模型阶段出错或取消，那么 `model_duration_ms` 为 `Some(...)`；给定步间取消边界或 `context.prepare` / `before_model` 失败/取消，那么 `first_token_ms` 与 `model_duration_ms` 均为 `None`。
- 给定 `v3`（或 `v1`/`v2`/未来/负版本）SQLite 文件库，当调用 `SqliteStorage::open` 时，那么返回 `CoreError::Storage` 提示删除本地库重建，且原文件 `user_version`、`journal_mode` 与既有数据零改写；空库直接创建 20 列 `traces` 表并写入 `user_version = 4`。
- 给定 `AgentEvent::ModelCompleted` 的 `response.content` 含 `Thinking` / `RedactedThinking`（带 `ReasoningOpaque` 密钥或 `signature`）且 `stop_reason` 为含 `sk-ant-...` 的 `StopReason::Other`，当执行 `project_agent_event` 时，那么产出 `ChatStreamEvent::ModelFinished` 仅含标量指标与脱敏后的 `stopReason`，JSON 序列化后绝对不含 `content`、`opaque`、`payload`、`item_id`、`signature`、`data` 或任何明文密钥。
- 给定流式事件序列 `step_started(model)` → `model_finished(model, firstTokenMs, modelDurationMs, usage, stopReason)` → `tool_call_started` → `step_finished`，那么 `applyStepEvent` 在 `model_finished` 到达时立即更新对应 `TimelineStep` 的上游模型、计时、用量与停止原因，无需等待工具或步末完成。
- 给定 `ChatStreamEvent`（含 `StepStarted`、`ModelFinished`、`StepFinished`）与 `TraceStepDto` 的全部 `Option` 字段置为 `None` 时序列化为 JSON，那么输出对象递归不含任何 `null` 值（`firstTokenMs`、`modelDurationMs`、`model`、`stopReason` 等键均被省略），避免破坏 TS `exactOptionalPropertyTypes` 与 `!== undefined` 判据。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core` 单测与集成测试覆盖 `TraceEntry`/`AgentEvent` 新字段往返、`before_model` 改模叠加“上游 `MessageStart { model: None }`”独立路径、`MessageStart` 刷新与空白保护、TTFT 触发与空输出 `None`、模型期报错/取消冻结与未入模型阶段 `None`、`first_token_ms <= model_duration_ms <= duration_ms` | `cargo test -p agent-core` |
| A2 | `storage-sqlite` 测试覆盖 `CURRENT_SCHEMA_VERSION == 4`、20 列 `traces` 直建、拒绝 `v1`/`v2`/`v3`/未来/负版本且零改写、新列往返与负值/溢出拦截 | `cargo test -p storage-sqlite` |
| A3 | `src-tauri` 测试覆盖 `ModelFinished` 投影（含优先使用 `ModelCompleted.model` 透传 `before_model` 改模）与严格零密文/零正文泄露、`StopReason::Other` 脱敏、`session_projection` 透传与 `fallback_step` 置 `None`、含 `None` 的 `ChatStreamEvent`/`TraceStepDto` 递归零 `Value::Null` 校验、黄金夹具 `sessionDetailWithSteps` 与 `streamEvents` 严格匹配 | `cargo test -p zach-agent` |
| A4 | 前端类型检查与契约/纯函数单测覆盖 `ChatStreamEvent` 穷尽分支、`applyStepEvent` 处理 `step_started.model`/`model_finished`/`step_finished` 及双端黄金夹具严格校验 | `bun run typecheck && bun run test -- src/test/ipc-golden-contract.test.ts src/features/chat/trace-steps.test.ts` |
| A5 | 全工作区门禁通过 | `python harness/bin/hx.py gate` |

## 设计要点
- 完整契约见 [ADR-0018](../architecture/adr/0018-step-model-timing-and-directional-tokens.md) 第 1–3 节。涉及内核 IR/事件、SQLite Schema v4、IPC 流事件与黄金夹具，风险等级为 `high`，实现 PR 须调用 `reviewer` 审查。
- 涉及文件：`crates/agent-core/src/{ir.rs,runtime.rs}`、`crates/agent-core/tests/{ir_capability.rs,react_loop.rs}`、`crates/storage-sqlite/src/{schema.rs,lib.rs}`、`crates/storage-sqlite/tests/storage_sqlite.rs`、`src-tauri/src/{dto.rs,session_projection.rs}`、`src-tauri/tests/{ipc_contract.rs,chat_bridge.rs}`、`src/types/chat.ts`、`src/features/chat/{trace-steps.ts,trace-steps.test.ts}`、`src/app/App.tsx`、`src/test/fixtures/session-ipc-golden.json`、`src/test/ipc-golden-contract.test.ts`。预计生产代码 diff 约 260–360 行，含测试总 diff 控制在 1,100 行内（≤ 25 个文件）。

## 待澄清
（无；人类已于 2026-12-06 确认所有产品与边界取舍。）
