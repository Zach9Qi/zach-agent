---
status: proposed
updated: 2026-12-06
---

# ADR-0018 单步模型名、首字/模型计时、ModelFinished 流事件与上下行 Token 契约

## 背景

[ADR-0017](0017-step-aggregated-turn-timeline.md) 落地按步聚合时间轴后，步骤头仅展示 `第 K 步 · 耗时 · 总 tokens`，在日常模型观测与排障上仍有四处缺口：

1. **运行中看不到当前模型**：`StepStarted` 不带 `model`，步骤运行期间无法区分当前调用的模型；上游返回具体快照模型名后也只在整步结束的 `StepFinished` 才下发。
2. **缺少首字延迟与纯模型速率**：现有 `TraceEntry.duration_ms` 混入 `context.prepare`、`before_model` 与工具执行耗时，无法得到首字响应耗时（TTFT）与纯模型生成速率（`tok/s`）。
3. **长工具或审批挂起前指标不可见**：`AgentEvent::ModelCompleted` 在 `project_agent_event` 中被整体丢弃，工具执行或审批等待期间前端拿不到模型阶段结束时的真实模型、TTFT、速率与用量。
4. **上下行 Token 混算**：汇总条与步头将 `input_tokens` 与 `output_tokens` 合并为总数，无法直观核对上行上下文开销与下行生成量。

本决策演进 [ADR-0007](0007-protocol-agnostic-ir-and-plugin-spi.md)、[ADR-0008](0008-sqlite-storage-schema-and-trace-redaction.md)、[ADR-0010](0010-tauri-ipc-streaming-and-window-shell.md)、[ADR-0011](0011-sqlite-persistence-and-trace-timeline-contract.md) 与 [ADR-0017](0017-step-aggregated-turn-timeline.md)。按高风险契约拆分为 [T-037](../../specs/T-037-step-model-timing-metrics-contract.md)（内核、SQLite v4、IPC/DTO 与最小 TS 接入）与 [T-038](../../specs/T-038-step-metrics-and-directional-tokens-ui.md)（前端指标计算、布局与双模式视觉验收）；`T-038` 合并后本 ADR 转为 `accepted`。

## 决策

### 1. 内核计时与模型名不变量（`crates/agent-core/`，`T-037`）

- **IR 与事件字段扩展（`crates/agent-core/src/ir.rs`）**：
  - `TraceEntry` 新增 `first_token_ms: Option<u64>` 与 `model_duration_ms: Option<u64>`，均带 `#[serde(default, skip_serializing_if = "Option::is_none")]`。
  - `AgentEvent::StepStarted` 新增 `#[serde(default, skip_serializing_if = "Option::is_none")] model: Option<String>`。
  - `AgentEvent::ModelCompleted` 新增 `#[serde(default, skip_serializing_if = "Option::is_none")] model: Option<String>`（填入运行时已合并 `request.model` → `before_model` 改模 → 非空白上游 `response.model` 后的权威 `StepTrace.model`，同时保留 `response.model` 上游原始值）、`#[serde(default, skip_serializing_if = "Option::is_none")] first_token_ms: Option<u64>` 与 `#[serde(default)] model_duration_ms: u64`。
  - `AgentEvent::StepFinished` 新增 `#[serde(default, skip_serializing_if = "Option::is_none")] first_token_ms: Option<u64>` 与 `#[serde(default, skip_serializing_if = "Option::is_none")] model_duration_ms: Option<u64>`。
- **计时与模型名规则（`crates/agent-core/src/runtime.rs`）**：
  - `StepStarted` 保持在 `context.prepare` 之前发出，携带 `model: Some(request.model.clone())`。
  - `before_model` hooks 执行后若 `model_request.model` 被修改且非空白（`!model_request.model.trim().is_empty()`），同步更新 `StepTrace.model`。
  - `model_started = Instant::now()` 设在 `before_model` 循环之后、`provider.stream(...)` 调用前（扣除 `context.prepare`、`before_model`、工具执行与人工审批等待）。
  - TTFT（`first_token_ms`）仅在首次收到通过 `acc.push` 校验的有效内容事件时停表记录：
    - `ModelStreamEvent::BlockDelta { delta: StreamBlockDelta::Text(s) | StreamBlockDelta::Thinking(s) | StreamBlockDelta::ToolInputJson(s), .. }` 且 `!s.is_empty()`；
    - 或 `ModelStreamEvent::BlockStart { kind: StreamBlockKind::ToolUse { .. } | StreamBlockKind::RedactedThinking { .. }, .. }`。
    - `MessageStart`、空 `BlockStart(Text | Thinking)`、空增量、`ThinkingOpaque`、`BlockStop`、`MessageDelta`、`MessageStop` 不触发 TTFT；空输出响应的 `first_token_ms` 为 `None`。
  - 收到有效 `ModelStreamEvent::MessageStart { model: Some(m), .. }` 且 `!m.trim().is_empty()` 时，立即刷新 `StepTrace.model`（确保流中断或取消落盘亦保留上游实际快照模型名）；`StepTrace::observe_response` 同样仅在 `response.model` 非空白时覆盖。
  - `model_duration_ms` 在 `acc.finish()` 成功或模型阶段（`provider.stream` / 流消费 / `acc.finish()`）报错或取消时冻结为 `Some(duration_to_ms(model_started.elapsed()).max(first_token_ms.unwrap_or(0)))`；未进入模型请求阶段（步间取消边界 `StepTrace::boundary`、`context.prepare` / `before_model` 失败或取消）保持 `None`。
  - `StepTrace::to_entry` 计算整步 `duration_ms` 时以 `.max(self.model_duration_ms.unwrap_or(0))` 兜底，严格保证所有已发起模型请求的步骤满足 `first_token_ms <= model_duration_ms <= duration_ms`。

### 2. SQLite Schema v4（`crates/storage-sqlite/`，`T-037`）

- `CURRENT_SCHEMA_VERSION`（`crates/storage-sqlite/src/schema.rs:10`）从 `3` 递增为 `4`。
- 按首个正式版本前不做数据迁移与兼容层原则，不编写增量迁移；`configure_and_init_schema` 仅接受空库（`0`）与 `4`，旧版本（含 `v1`/`v2`/`v3`）、未来版本与负版本均在修改 `journal_mode` 前零改写拒绝，并提示删除本地库（连同 `-wal`、`-shm`）重建。
- `traces` 表在末尾新增 `first_token_ms INTEGER NULL`、`model_duration_ms INTEGER NULL`（共 20 列）。
- `crates/storage-sqlite/src/lib.rs` 同步更新 `validate_traces_batch`（`opt_u64_to_i64` 校验）、`prepare_traces_batch`、`append_traces`（20 列写入）、`load_traces`（20 列查询）与 `decode_trace_row`（负数返回 `CoreError::Storage`）。

### 3. IPC 流事件、步骤 DTO 与脱敏边界（`src-tauri/` 与 `src/`，`T-037`）

- **`TraceStepDto`**（`src-tauri/src/dto.rs:840-861`、`src/types/chat.ts:250-263`）：新增可选字段 `first_token_ms: Option<u64>`（TS `firstTokenMs?: number`）与 `model_duration_ms: Option<u64>`（TS `modelDurationMs?: number`），`None` 时省略序列化。
- **`ChatStreamEvent`**（`src-tauri/src/dto.rs:1010-1085`、`src/types/chat.ts:326-383`）：
  - `StepStarted` 新增 `#[serde(default, skip_serializing_if = "Option::is_none")] model: Option<String>`（TS `model?: string`）。
  - `StepFinished` 新增 `#[serde(default, skip_serializing_if = "Option::is_none")] first_token_ms: Option<u64>`、`#[serde(default, skip_serializing_if = "Option::is_none")] model_duration_ms: Option<u64>`（TS `firstTokenMs?: number`、`modelDurationMs?: number`）。
  - 新增 `ModelFinished { step_index: u32, #[serde(default, skip_serializing_if = "Option::is_none")] model: Option<String>, #[serde(default, skip_serializing_if = "Option::is_none")] first_token_ms: Option<u64>, model_duration_ms: u64, usage: TokenUsageDto, #[serde(default, skip_serializing_if = "Option::is_none")] stop_reason: Option<StopReasonDto> }`（TS `type: "model_finished"`）：由 `project_agent_event` 从 `AgentEvent::ModelCompleted` 安全投影，仅传标量观测字段（`model` 优先取非空白 `AgentEvent::ModelCompleted.model`，缺失时回退非空白 `response.model`，保证 `before_model` 改模且上游 `MessageStart { model: None }` 时仍输出有效模型；`StopReason::Other` 经 `redact_text_shared` 脱敏），**严禁包含 `response.content` 及任何 `ReasoningOpaque`/`signature`/`payload`/`item_id`/`data`**。所有可选字段均带 `skip_serializing_if = "Option::is_none"`，避免序列化出 `null` 破坏 TS `exactOptionalPropertyTypes` 与 `!== undefined` 判据。前端在模型阶段结束、工具执行或审批挂起前即可实时展示上游或改模后模型、TTFT、`tok/s` 与上下行 Token。
- **历史投影（`src-tauri/src/session_projection.rs:239-322`）**：`step_from_trace` 透传 `first_token_ms` 与 `model_duration_ms`；`fallback_step` 置 `None`；`is_step_boundary_marker` 维持原判据。
- **前端契约接入（`T-037` 同步完成）**：`src/features/chat/trace-steps.ts` 的 `applyStepEvent` 与 `src/app/App.tsx` 的 `handleStreamEvent` 同步接入 `step_started.model`、`model_finished`、`step_finished` 新字段并保持穷尽分支；同步演进 `src/test/fixtures/session-ipc-golden.json` 及双端黄金测试，确保 `T-037` 独立合并时前后端类型检查与测试全绿。

### 4. 前端指标计算、格式与步头/汇总条布局（`T-038`，对齐 [patterns.md](../../design/patterns.md) §4 与 [tokens.md](../../design/tokens.md)）

- **固定千分位与上下行 Token 格式（`src/features/chat/trace-steps.ts`）**：
  - `formatTokenCount(count)` 使用固定英文千分位逗号（不依赖宿主系统 locale，如 `1,240`）；
  - `formatTokenPair(usage)` 输出 `↑${formatTokenCount(inputTokens)} ↓${formatTokenCount(outputTokens)}`（如 `↑1,240 ↓340`）。
- **输出速率计算与格式化**：
  - `computeTokensPerSecond(step)` 仅当 `usage.outputTokens > 0` 且 `modelDurationMs > 0` 时计算：若 `firstTokenMs !== undefined && modelDurationMs > firstTokenMs`，以生成阶段耗时 `decodeMs = modelDurationMs - firstTokenMs` 计算 `(outputTokens * 1000) / decodeMs`，否则回落按 `modelDurationMs` 计算（防止单帧或瞬时 flush 除零）；其余情况返回 `null`。
  - `formatTokensPerSecond(rate)` 小于 `0.1` 返回 `"<0.1 tok/s"`，否则保留 1 位小数（如 `"64.5 tok/s"`）。
- **外层总汇总条（`formatStepSummary`）**：输出 `${前缀} N 步 · X.Xs · ↑上行 ↓下行`（如 `已完成 3 步 · 3.2s · ↑1,240 ↓340`），缺耗时或用量时省略对应段。
- **单步步头左右分栏（`formatStepMetrics`、`formatStepHeader` 与 `StepTimeline.tsx` `StepGroup`）**：
  - 抽取共享纯函数 `formatStepMetrics(step)` 输出单步指标串（`首字 420ms · 64.5 tok/s · ↑1,240 ↓340`，缺项省略；当 `firstTokenMs` 与 `tok/s` 均缺失但有 `durationMs` 时回落显示 `formatDuration(durationMs)`），由 `formatStepHeader` 与 `StepGroup` 右栏共同复用，防止文案漂移；
  - 左侧（`min-w-0 flex-1 flex items-center gap-1.5`）：`第 K 步`（`shrink-0 text-fg`）+ 独立空白文本节点 + 具体模型名（`min-w-0 truncate text-meta text-fg-secondary`，带 `title={step.model}`；超长模型 ID 仅截断模型名本身，不挤压右侧数值）；
  - 右侧（`shrink-0 text-meta text-fg-secondary tabular-nums`）：独立空白文本节点后渲染 `formatStepMetrics(step)` + 运行中右端显示 `6px` `animate-breathe` 圆点（确保按钮无障碍名称中序号、模型名与指标之间具备清晰空格分隔，不粘连）。
- **步内展开详情区与快照补齐**：
  - `UsageDetail` / `ModelRow` / `ReasoningRow` 展示模型名、首字耗时、模型耗时、整步耗时、输出速率与上下行/缓存读写/推理 Token 细分；
  - `mergeTerminalSteps` 对磁盘无 Trace 的 `fallback_step`（`id.endsWith(":step")`）从终态快照补齐缺失的 `model`、`durationMs`、`firstTokenMs`、`modelDurationMs`、`usage`、`stopReason`；`App.tsx` 的 `mergeDetailWithTerminal` 在合并补齐或追加带 `usage` 的步骤后同步按 `sumStepUsages(mergedSteps)` 重算消息级 `last.usage`，避免部分 Trace 落盘失败时外层汇总条少算。
- **视觉约束**：全部颜色与字号仅使用 [tokens.md](../../design/tokens.md) 语义类，严禁卡片套框、彩色徽章/胶囊、彩色左竖条、渐变与阴影。

## 备选方案与放弃原因

- **仅在 `StepFinished` 刷新模型指标而不新增 `ModelFinished`**：工具执行或人工审批挂起期间用户无法提前看到上游实际模型、TTFT 与速率。
- **新增 `model_started` 流事件转发 `MessageStart`**：多一条高频早期事件；`step_started.model` 已覆盖运行中显示，`model_finished` 覆盖模型收尾刷新，`StepTrace.model` 覆盖中断落盘后的历史查看。
- **透传 `AgentEvent::ModelCompleted` 原始响应至前端**：会暴露 `ThinkingOpaque`/`signature`/`encrypted_content` 破坏密钥与密文隔离边界，必须仅投影标量指标到 `ModelFinished`。
- **按系统 locale 格式化数字或做 SQLite `v3 -> v4` 迁移**：前者导致跨平台测试与展示口径漂移，后者违反“首个正式版本前不做数据迁移与兼容层”原则。

## 后果（好的和坏的）

- **好**：实时流中、审批挂起前、异常中断后与历史回看均有统一准确的模型名、TTFT、`tok/s` 与上下行 Token 展示；核心微内核保持零外部依赖且严守密文隔离。
- **坏**：SQLite Schema 升级至 `v4`，既有 `v3` 本地库须删除重建；黄金夹具、部分内核/存储测试及前端指标文案断言需随契约演进同步更新。

## 如何机械地守住这个决策

- `crates/agent-core/tests/{ir_capability.rs,react_loop.rs}`（`T-037`）：锁定新增字段序列化与 `None` 省略、`first_token_ms <= model_duration_ms <= duration_ms`、`before_model` 改模叠加“上游 `MessageStart { model: None }`”独立路径、`MessageStart` 刷新、模型期报错/取消 `model_duration_ms` 冻结与未入模型阶段 `None`、空输出 `first_token_ms: None`。
- `crates/storage-sqlite/tests/storage_sqlite.rs` 与 `schema.rs`（`T-037`）：锁定 `CURRENT_SCHEMA_VERSION == 4`、20 列 `traces` 表、拒绝 `v1/v2/v3`/未来/负版本且零改写、新增列读写及负值报错。
- `src-tauri/tests/{ipc_contract.rs,chat_bridge.rs}` 与 `src/test/ipc-golden-contract.test.ts`（`T-037`）：锁定 `ModelFinished`/`StepStarted`/`StepFinished`/`TraceStepDto`、`session_projection` 透传与兜底、`ModelFinished` 严禁含 `content`/`opaque`/`signature`/`payload` 及 `StopReason::Other` 脱敏、全量含 `None` 的 `ChatStreamEvent`/`TraceStepDto` 序列化递归零 `Value::Null` 校验（含 `first_token_ms: None`/`model: None` 键省略）及双端黄金夹具一致。
- `src/features/chat/{trace-steps.test.ts,StepTimeline.test.tsx,ChatWorkspace.test.tsx}`、`src/app/App.test.tsx`、`e2e/step-timeline.spec.ts` 与 `design-guard`（`T-038`）：锁定千分位、速率计算与回落、`formatStepMetrics` 共享复用与按钮无障碍名称分隔、`mergeTerminalSteps` + `mergeDetailWithTerminal` 补齐步级与消息级 `usage`、长模型名截断不挤压数值、亮/暗双模式截图核验及零 `design-guard` 报错。
