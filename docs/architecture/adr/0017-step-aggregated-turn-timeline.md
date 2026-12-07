---
status: accepted
updated: 2026-12-07
---

# ADR-0017 按步聚合的 Turn 时间轴、流内审批归位与正文投影契约

## 背景

[ADR-0011](0011-sqlite-persistence-and-trace-timeline-contract.md) 与 [ADR-0012](0012-builtin-tools-session-workspace-and-in-stream-approval.md) 落地后，单个助手回合在界面上拆成三段平铺：`StepTimeline`（默认收折，打平全部步骤子行）→ 全部 `ApprovalCard` → 整轮拼接的 `MarkdownContent`。现状有三处结构断层：

1. **步内信息割裂**：模型在工具调用前后输出的中间说明文字无法随所属步骤查看，统一混入底部正文；流式期间 `App.tsx` 直接用 `+` 拼接 `text_delta`，与 `session_projection.rs` 按 `"\n\n"` 连接 `ContentBlock::Text` 不一致。
2. **流中过程不可直接观察**：流式生成期间时间轴默认收折，用户需点击才能看到当前步的推理、中间正文、终端实时输出（[T-034](../../specs/T-034-streaming-tool-output-ui.md)）与工具进度。
3. **审批卡脱离上下文**：`ApprovalCard` 仅按 `runId` 堆在时间轴外下方，无法定位到触发它的具体步骤。

底层 `agent-core` 已按步持久化 `TraceEntry` 与 `Role::Assistant` 消息，流事件亦全部携带 `step_index`。因此本决策在不改动 `agent-core` 与 SQLite Schema（`CURRENT_SCHEMA_VERSION` 保持 `3`）的前提下，演进 [ADR-0011](0011-sqlite-persistence-and-trace-timeline-contract.md) 第 4/6 节与 [ADR-0012](0012-builtin-tools-session-workspace-and-in-stream-approval.md) 第 5 节；后端契约由 [T-035](../../specs/T-035-step-text-projection-and-dto.md) 落地，前端渲染与交互由 [T-036](../../specs/T-036-step-aggregated-timeline-ui.md) 落地。

## 决策

### 1. DTO 与历史投影扩展（`src-tauri` 与 `src/types/chat.ts`，`T-035`）

- **`TraceStepDto` 新增 `text` 字段**：
  - Rust（`src-tauri/src/dto.rs`）：`#[serde(default, skip_serializing_if = "Option::is_none")] pub text: Option<String>`；TS（`src/types/chat.ts`）：`text?: string`。
  - 语义与不变量：仅存该单步的助手非空文本；绝不输出 `Some("")`（空文本或未配对步骤省略该字段）。当一步含多个 `ContentBlock::Text`（或流式多个 `blockIndex`）时，过滤空串后按块序升序以 `"\n\n"` 连接。
- **`ChatMessageDto.content` 与 `TraceStepDto.text` 的关系**：
  - `ChatMessageDto.content` 仍为本回合全部 `Role::Assistant` 非空 `ContentBlock::Text` 以 `"\n\n"` 连接的完整纯正文；无步骤的消息（如仅含单步纯文本且无 `TraceEntry`）由 `message.content` 渲染正文。
  - 按首个正式版本前不做兼容原则，直接更新 `TraceStepDto` 与黄金夹具 `src/test/fixtures/session-ipc-golden.json`，不设旧版双字段兼容层。
- **`align_steps` 与 `fallback_step` 投影规则（`src-tauri/src/session_projection.rs`）**：
  - **正常与重试配对**：沿用 `order_turn_traces` 按 `run_id` 首次出现序 + `step_index ASC` 排序与 `trace_matches` 配对规则。`step_from_trace` 从已配对的 `Assistant` 消息提取 `text`；`stop_reason == None` 或未匹配 `tool_use_id` 的失败/中止 Trace 不消费消息，`text` 为 `None`；步间取消边界 Trace（`is_step_boundary_marker`）继续仅参与回合 `status` 判定，不投影为步骤。
  - **尾部未配对步骤（`fallback_step`）**：当 `append_messages` 已落盘而 `append_traces` 未写入导致 `assistants` 存在未配对尾部时，`fallback_step` 同步提取 `text`；若 `steps` 非空（例如前序步已生成步骤，尾步为纯正文），即使该尾步无推理与工具调用也合成 `fallback_step` 承载其 `text`，确保多步回合的收尾正文存在对应步骤；若 `steps` 为空且唯一 `Assistant` 消息无推理、无工具，仍不合成步骤（`steps: []`）。
- **脱敏边界**：
  - 助手输出文本（`ContentBlock::Text` → `TraceStepDto.text`、`ChatMessageDto.content` 与流式 `TextDelta`）**不经 `storage_sqlite::redact_text` 处理**，避免误伤助手在代码或文档示例里书写的 `api_key`、`Authorization: Bearer` 等片段，并保证实时流与历史投影逐字符一致。
  - 既有脱敏防线全部维持不变并严禁退化：历史 `thinkingText` 经 `redact_text`，`toolCalls` 入出参经 `redact_tool_arguments` / `ToolOutputDto::redacted`，`tool_output_delta` 经 `ToolOutputLineRedactor` + `redact_sensitive_text`，`approval_requested` / `approval_resolved` 经 `redact_approval_arguments` + `redact_sensitive_text`，`TraceEntry.error` / `TraceStepDto.error` 经 `redact_text`，`IpcError` 经 `redact_sensitive_text`。

### 2. 实时流归并、会话切换合并与最终收尾步判定（`T-036`）

- **流式按块按步归并（`src/features/chat/trace-steps.ts` + `src/app/App.tsx`）**：
  - `TimelineStep` 仅在前端视图层新增可选 `textBlocks?: Record<number, string>`（不进 IPC DTO），在 `stripLiveOutput` 中与 `liveOutput` 一并剥离。
  - `applyStepEvent` 处理 `text_delta` 时按 `(stepIndex, blockIndex)` 累积增量，并按数值 `blockIndex` 升序过滤非空块后以 `"\n\n"` 重算 `step.text`；`App.tsx` 同步以 `steps` 中非空 `step.text` 按 `"\n\n"` 拼接更新 `message.content`，消除实时无 `"\n\n"` 的分叉。
- **最终收尾步判定（`resolveTurnPresentation`）**：
  - `steps` 非空且回合 `status === "completed"` 时，取末步 `last = steps[steps.length - 1]`：当且仅当 **`last.status === "completed"`、`last.toolCalls.length === 0` 且 `last.text` 非空** 时，判定 `last` 为**纯正文收尾步**。
  - 运行中（`streaming`）：**不提前猜测**收尾步（`closingText = null`），全部步内文本直接随所属步骤实时展开渲染，避免文本因后续出现工具调用而从底部跳回时间轴。
  - 正常完成（`completed`）且存在纯正文收尾步（含“只有 1 步且无工具、无推理的简单问答”与“多步工具后纯正文收尾”）：将 `last.text` 直接零气泡零边框铺在画布底部，并在时间轴内部隐藏 `last.text` 以防重复渲染两遍；若 `last.toolCalls.length > 0` 或 `last.text` 为空，则 `closingText = null`，步内文本保留在各自步骤内。
  - 异常终态（`failed` / `cancelled` / `max_steps_exceeded`）：**绝不判定为纯正文收尾步**（`closingText = null`），中断前已流出的部分文本与 `liveOutput`（当屏）全部留存在各自步骤内，配合回合状态提示展示，不伪装成正常回答。
- **后台切换会话合并（`mergeDetailWithTerminal`）**：
  - 非运行态切回会话调用 `get_session_detail` 时，将磁盘 `detail.steps` 与内存 `SessionTerminalSnapshot.steps` 按以下规则合并去重：
    1. **优先按 `step.id` 对齐，兼容 `fallback_step` 去重**：先按 `step.id` 精确匹配；若快照步未命中同 `id` 磁盘步，且磁盘存在 `id` 满足 `id.endsWith(":step")`（非 `/:step:\d+$/` 规范格式）且同 `stepIndex` 的 `fallback_step`，按 `stepIndex` 对齐为同一步去重（保留磁盘步的 `id` 及经 `redact_*` 脱敏的工具与推理字段，避免 `append_messages` 已落盘而 `append_traces` 失败/取消时渲染出重复步骤）。
    2. **补全未落盘流式字段与尾部步**：对齐后的步骤在保留磁盘经脱敏与计时的规范字段前提下，若磁盘侧因 `Assistant` 消息未落盘（如模型流在 `MessageStop` 前断流/取消，或首工具即宿主报错跳过写消息）而缺失 `text`、`thinkingText`、`hasRedactedThinking` 或 `error`，则以快照对应步的字段补齐；既未命中 `id` 也未命中 `fallback_step` 的快照尾部步按序追加。`liveOutput` 仍按 [ADR-0015](0015-streaming-tool-output-channel.md) 第 6 节在切离时由 `stripLiveOutput` 剥离。
    3. **同步消息 `content`**：合并完成后，同步以 `joinStepTexts(mergedSteps)`（若为空串则回退保留原 `last.content` 或 `terminal.content`）更新该消息的 `content`，避免 `last.content` 与合并后各步正文口径分叉。

### 3. 按步聚合折叠策略与单步形态（`T-036`，对齐 [patterns.md](../../design/patterns.md) §4）

- **外层总时间轴默认状态**：
  - `streaming`：默认展开（`open = true`），实时显示每步内容；
  - `completed`：到达 `run_finished(completed)` 时自动收折为顶部单行汇总条（高 `32px`，`已完成 N 步 · X.Xs · ↑上行 ↓下行`；原 `Y tokens` 由 [ADR-0018](0018-step-model-timing-and-directional-tokens.md) 第 4 节演进），历史加载亦默认收折；**若用户在本轮期间手动切换过总时间轴折叠状态，尊重用户选择，不在 `run_finished` 时强行覆盖**；
  - `failed` / `cancelled` / `max_steps_exceeded`：默认保持/初始展开（`open = true`），确保报错原因、已中止工具与中断前部分输出直接可见。
- **单步容器与按步折叠**：
  - 每步显示轻量步头（`第 K 步` + 模型名 + 首字耗时/`tok/s`/上下行 Token，缺项省略；运行中右端显示 `6px` 呼吸点；详细分栏与指标口径演进见 [ADR-0018](0018-step-model-timing-and-directional-tokens.md) 第 4 节），其中 `K` 取回合展示序列 `1..N`（避免同回合重试多个 `run_id` 时出现重复 `第 1 步`）。严禁卡片套卡片、彩色左竖条、渐变或装饰阴影。
  - 单步初始与终态收敛规则：`streaming` 默认由 [T-052](../../specs/T-052-dual-mode-chat-timeline.md) 演进为无步界的过程叙事流；用户手动切入流中按步视图时沿用 [T-041](../../specs/T-041-smooth-compact-step-metrics.md) 逐步收起策略（已有后继的 `completed` 步即时收起，运行/失败/中止/末步保持展开）。收口至任何终态（`completed` / `failed` / `cancelled` / `max_steps_exceeded`）与历史加载时，按 [T-052](../../specs/T-052-dual-mode-chat-timeline.md) 演进为默认进入按步回溯视图且展开外层后**所有步骤默认全部展开**（步内原始详情仍按需点开，用户手动切换过的单步始终尊重其选择）。
  - 只有 1 步且无工具、无推理的简单纯文本问答：完成态保留顶部单行轻量指标条（如 `已完成 1 步 · 0.8s · 120 tokens`），下方直接渲染干净助手正文；点开指标条及步头后仅见模型/停止原因/Token 明细，不重复渲染正文。
  - 为 M2 子 Agent 委托预留结构简洁性：步骤列表组件按单个 `TimelineStep` 递归单元组织，但当前不在 `TraceStepDto` 添加 `parentStepId` 或 `children` 等死字段。

### 4. 流内审批卡归步嵌入、折叠穿透与兜底规则（`T-036`，对齐 [ADR-0012](0012-builtin-tools-session-workspace-and-in-stream-approval.md) 与 [patterns.md](../../design/patterns.md) §5）

- **归步绑定与裁决退场**：优先按 `(runId, stepIndex)` 精确匹配 `step.id === "${runId}:step:${stepIndex}"`；仅当未命中且目标步属于无标准运行前缀的合成兜底步（`!/:step:\d+$/.test(step.id)`，如 `fallback_step` 生成的 `"<messageId>:step"`）时，才允许按 `step.stepIndex === card.stepIndex` 回退匹配（**严禁跨不同 `runId` 的标准步骤错配**）。命中后仅在 `pending`/`submitting` 态将完整 `ApprovalCard` 嵌入对应步骤内部、紧邻同一 `toolUseId` 工具行下方（未找到工具行时置于该步末尾）。按 [T-053](../../specs/T-053-resolved-approval-dismissal.md) 演进：审批通过（`approved`）后卡片直接退场并从会话状态清理，保证当屏终态与 SQLite 历史加载同构；已归属工具行的拒绝（`denied`）与中止（`aborted`）亦退去大卡片容器，由工具行自身状态与说明行承接；仅无匹配工具行的兜底槽位在 `denied`/`aborted` 时收敛为无边框单行轻量状态行。
- **折叠态穿透可见性与锁定点击语义**：只要某步存在 `pending` 或 `submitting` 状态的审批卡，外层时间轴与该所属步骤的真实展开态 `effectiveOpen` 均强制为 `true`（`Collapse` `open={true}`，清除 `aria-hidden` 与 `inert`），确保待审卡在任何折叠状态下对用户即时可见、可聚焦且可交互。**在 `pending`/`submitting` 审批锁定展开期间，外层或该所属步的折叠切换点击一律忽略（不修改内部 `userOpen` 与手动覆盖记忆态）**，避免出现“点击无反应却在审批裁决后意外弹回折叠”或篡改原有折叠记忆的错乱；审批裁决完成或中止解除锁定后，恢复各自原有的折叠状态与正常切换控制。
- **无匹配兜底规则（不弱化安全规则）**：
  1. **同轮兜底**：审批卡匹配到 `message.runId`，但 `message.steps` 尚无对应步骤时，渲染在所属助手消息 `<article>` 内的轮次兜底区；
  2. **跨轮/历史兜底**：无任意消息匹配 `card.runId`（如切换会话加载历史后仍有未决审批卡）时，渲染在对话列表底部 `orphanApprovals` 兜底区（已决/已中止旧卡随 `get_session_detail` 清理规则回收）。
- **安全不变量不变**：跨会话后台审批不抢当前会话焦点；当前可见会话多卡并存时仍由全局唯一最新 `pending` 卡拿默认焦点（聚焦 `拒绝`）；`riskLevel === "high"` 不渲染 `始终允许` 且完整展示命令/路径。

## 备选方案与放弃原因

- **流式期间预测当前步为收尾步并先渲染在画布底部**：只要模型后续发出 `tool_call_started`，正文必须从底部跳回步骤内部，造成明显闪烁。
- **仅修改 `ChatMessageDto.content` 语义为“仅收尾正文”并取消 `TraceStepDto.text`**：中间步骤的正文无法归步呈现，且破坏没有步骤的回合与检索/复制口径。
- **在 `agent-core` 新增流事件或改 SQLite Schema**：现有 `TraceEntry` 与 `StoredMessage`、`step_index` 已承载全部按步信息，改内核与库结构属于不必要的破坏面扩展。
- **给 `TraceStepDto.text` 叠加 `redact_text`**：会误把助手输出的示例代码或 JSON 教程里的 `"api_key": "..."` 替换成 `[REDACTED]`，且破坏与实时 `TextDelta` 的一致性。

## 后果（好的和坏的）

- **好**：不改 `agent-core` 与 SQLite Schema 即可按步聚合推理、中间正文、工具调用与审批卡；消除实时流与历史投影的段落拼接分叉；流式不跳动、异常不隐藏、简单问答维持单行指标条。
- **坏**：`StepTimeline` 由扁平子行升级为两级折叠（外层回合 + 内层单步），现有直接断言扁平列表行数的单测与 E2E 需同步按新行为改写。

## 如何机械地守住这个决策

- `src-tauri/tests/ipc_contract.rs` 与 `src/test/ipc-golden-contract.test.ts`（`T-035`）：锁定 `TraceStepDto.text` 黄金契约、多块 `"\n\n"` 拼接、空块省略、未配对失败步 `text: None`、`fallback_step` 含尾步纯正文，以及 `TraceStepDto.text` 不误伤示例代码的同时 `thinkingText`/`toolCalls`/`error` 仍严格脱敏。
- `src/features/chat/trace-steps.test.ts`、`StepTimeline.test.tsx`、`ChatWorkspace.test.tsx`、`App.test.tsx`（`T-036`）：锁定 `text_delta` 按 `(stepIndex, blockIndex)` 归并、`resolveTurnPresentation` 纯正文收尾与不重复渲染、`streaming` 展开 / `completed` 自动收折（含多步单步收敛与手动切换不被抢夺）/ 异常终态保持展开、`mergeDetailWithTerminal` 的 `fallback_step` 去重与未落盘 `text`/`thinkingText`/`hasRedactedThinking`/`content` 补全、以及 `(runId, stepIndex)` 审批精确归步（不跨 `runId` 错绑）与锁定期点击不篡改记忆态及聚焦 `拒绝`。
- `e2e/step-timeline.spec.ts`、`e2e/approval-workspace.spec.ts` 与 `design-guard`（`T-036`）：产出亮/暗双模式截图并核对 [anti-patterns.md](../../design/anti-patterns.md) 第 2 节，校验无嵌套卡片、无彩色左竖条、`design-guard` 零未豁免报错。
