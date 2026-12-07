---
status: accepted
updated: 2026-12-07
---

# ADR-0019 实时模型进度流事件与全链路动态计时、结构化步指标 UI 契约

## 背景

[ADR-0018](0018-step-model-timing-and-directional-tokens.md)（`T-037` / `T-038`）落地单步模型名、TTFT、`tok/s` 与上下行 Token 后，运行中观测与步头布局仍有四处缺口：

1. **流中模型进度不可见**：`project_agent_event` 丢弃了 `ModelStreamEvent::MessageStart` 与 `MessageDelta`，首字耗时（TTFT）与流首真实上行/缓存用量（如 Anthropic `message_start`）必须等到 `ModelFinished` 才下发；对仅产出 `ToolUse` / `ToolInputJson` 的步骤，流中更是没有前端增量事件可观测。
2. **全链路缺少实时计时与审批暂停**：运行期间顶部汇总条、单步步头及工具/推理/模型行仅有呼吸点而无动态秒表；触发人工审批挂起时计时也未在界面上同步停表并提示等待审批。
3. **单行步头横向挤压**：步序、超长模型 ID 与右栏指标共处同一行，大数字指标与长模型名在常规和窄窗下互相抢占空间。
4. **扁平摘要扫描效率低**：指标区与步内 `UsageDetail` 采用纯文本 `·` 拼接，缺少语义分组与跨步纵向对齐。

本决策演进 [ADR-0010](0010-tauri-ipc-streaming-and-window-shell.md)、[ADR-0015](0015-streaming-tool-output-channel.md)、[ADR-0017](0017-step-aggregated-turn-timeline.md) 与 [ADR-0018](0018-step-model-timing-and-directional-tokens.md)，保持 `crates/agent-core/` 与 `crates/storage-sqlite/`（Schema v4）零改动。按高风险契约拆分为 [T-039](../../specs/T-039-live-model-progress-ipc.md)（流事件契约与双端最小接入）与 [T-040](../../specs/T-040-live-timers-and-structured-step-ui.md)（动态计时、审批暂停与结构化 UI）；`T-040` 合并后本 ADR 转为 `accepted`。

## 决策

### 1. 瞬态实时模型进度流事件与双端最小接入（`T-039`）

- **零内核/零存储改动**：维持 `crates/agent-core/` 与 `crates/storage-sqlite/` Schema v4 不变；`model_progress` 与 `ToolOutputDelta`（[ADR-0015](0015-streaming-tool-output-channel.md)）同属瞬态流观测事件，不落盘、不进入 `TraceEntry` 与 `TraceStepDto`。
- **新增 `PartialUsageDto` 与 `ChatStreamEvent::ModelProgress`（`src-tauri/src/dto.rs`、`src/types/chat.ts`）**：
  - `PartialUsageDto`（TS `PartialTokenUsageDto`）：`input_tokens`、`output_tokens`、`cache_read_tokens`、`cache_creation_tokens`、`reasoning_tokens`、`total_tokens` 全部为 `Option<u64>`，均带 `#[serde(default, skip_serializing_if = "Option::is_none")]`；
  - `ChatStreamEvent::ModelProgress`（TS `type: "model_progress"`）：包含 `step_index: u32` 及可选字段 `model?: String`、`first_token_ms?: u64`、`usage?: PartialUsageDto`，全部可选字段省略 `None` 以保证序列化递归零 `Value::Null`，严禁透传 `response_id`/`content`/`ReasoningOpaque`/`signature`/`payload`/`item_id`/`data`。
- **静态投影 `project_agent_event`（`src-tauri/src/dto.rs`）**：
  - `ModelStreamEvent::MessageStart`：提取非空白 `model` 与输入侧真实字段（`input_tokens`、`cache_read_tokens`、`cache_creation_tokens`），**显式过滤占位 `output_tokens`**（以及 `reasoning_tokens`/`total_tokens`）；构造 `PartialUsageDto` 后若 6 项字段全为 `None` 必须折叠为 `usage: None`（禁止序列化出空对象 `"usage": {}`）；若 `model` 与 `usage` 均为空则返回 `None`；
  - `ModelStreamEvent::MessageDelta`：提取非空 `PartialUsage` 真实字段；6 项均为空折叠为 `None` 并返回 `None`。
- **末位 `Hook::before_model` + `LiveModelProgressTracker`（`src-tauri/src/runtime.rs`）**：
  - 在 `run_hooks` 末尾固定挂载轻量 `LiveModelProgressHook`，于 `before_model` 记录步内 `model_started = Instant::now()` 与改模后的非空白 `model_request.model`；
  - 在 `run_turn_with_sink` 回调中，`LiveModelProgressTracker` 复用与 `agent-core::runtime::is_first_token_event` 一致的首字判据（非空 `Text`/`Thinking`/`ToolInputJson` 增量，或 `BlockStart(ToolUse | RedactedThinking)`）：
    - 每步首次命中时立即发出 `ModelProgress { step_index, first_token_ms: Some(ms), .. }`，排序严格先于对应 `text_delta`/`thinking_delta`/`redacted_thinking`；对无前端增量事件的 `BlockStart(ToolUse)` 与 `ToolInputJson` 同样实时锁定首字；
    - 若前序 `before_model` 修改了 `model_request.model`（与 `StepStarted.model` 不同且非空白），在未被 `MessageStart` 刷新前随首个 `ModelProgress`（含无用量的 `MessageStart` 或首字事件）透传该非空白 `model`；
    - 随后 `ModelFinished` 到达时仍以 `agent-core` 权威值覆盖 `model`、`first_token_ms`、`model_duration_ms` 与 `usage`。
- **前端视图状态与归并（`src/types/chat.ts`、`src/features/chat/trace-steps.ts`、`src/app/App.tsx`）**：
  - `TimelineStep` 新增纯视图层字段 `liveUsage?: PartialTokenUsageDto`、`startedAtMs?: number`、`pausedAtMs?: number`、`excludedWaitMs?: number`；`TimelineToolCall` 新增 `startedAtMs?: number`、`pausedAtMs?: number`、`excludedWaitMs?: number`；`stripLiveOutput` 剥离上述全部视图层字段（连同 `textBlocks` 与 `call.liveOutput`），确保回退快照与 `TraceStepDto` 纯净对齐；
  - `applyStepEvent(steps, runId, event, nowMs = Date.now())`：`step_started`/隐式建步初始化步计时，`tool_call_started` 初始化工具计时，`tool_output_delta` 更新 `liveOutput` 时必须保留工具的 `startedAtMs`/`pausedAtMs`/`excludedWaitMs`，`tool_call_finished` 清理工具瞬态计时；`model_progress` 非破坏性合并 `liveUsage`、刷新非空白 `model`、首次锁定 `firstTokenMs`；`approval_requested` 为运行中步与对应工具记录 `pausedAtMs: nowMs`（已暂停不覆盖），`approval_resolved` 累加 `max(0, nowMs - pausedAtMs)` 至 `excludedWaitMs` 并清除 `pausedAtMs`；`model_finished`/`step_finished` 收敛时清空 `liveUsage`（`step_finished` 同时清空步瞬态计时字段）；`closeRunningSteps` 在终态同步清空 `liveUsage` 与步/工具全部瞬态计时字段（`startedAtMs`/`pausedAtMs`/`excludedWaitMs`），使当屏终态、回退快照与 SQLite 重载口径严格一致；
  - `App.tsx` `handleStreamEvent` 保持穷尽分支，并在 `model_progress`、`approval_requested`、`approval_resolved` 同步调用 `syncSteps()` 刷新步骤状态。`T-039` 不修改 `T-038` 既有渲染文案与组件布局。

### 2. 全链路动态计时、审批暂停与结构化步头/微分组 UI（`T-040`，对齐 [patterns.md](../../design/patterns.md) §4 与 [tokens.md](../../design/tokens.md)）

- **真实 Token 口径**：仅展示模型真实返回的 Token（Anthropic `message_start` 仅展示真实上行与缓存字段，绝不在仅知上行时虚构 `↓0`；OpenAI 等无流首用量的协议在 `message_delta`/`model_finished` 前不展示 Token）；终态下若所有步骤均无权威 `step.usage` 且回合 `messageUsage` 为全零（`0/0`，如模型未完成即取消或报错），汇总条省略 Token 组而非虚构 `↑0 ↓0`；严禁离线估算或 `~` 估算前缀。
- **全链路动态计时与审批暂停（`use-live-clock.ts`、`trace-steps.ts`、`StepTimeline.tsx`、`ChatWorkspace.tsx`）**：
  - `useLiveClock(active, intervalMs = 100)` 仅在存在运行中且非全量审批暂停的计时对象时按 `100ms` 节拍刷新时间戳，且在 `active` 由 `false` 切为 `true`（如审批恢复）的同帧立即同步当前时间戳不回退，避免恢复首帧闪现 `0.0s`；单步/工具实时耗时统一按 `max(0, (pausedAtMs ?? nowMs) - startedAtMs - (excludedWaitMs ?? 0))` 计算，与后端 `StepTrace::exclude_wait` 保持一致；
  - 存在 `pending`/`submitting` 审批卡时，汇总条、所属步与对应工具行计时统一暂停并显示中性 `等待审批`（`text-fg-secondary`；琥珀色严格限定于 `ApprovalCard` 内部）；
  - 顶部汇总条采用 `min-h-8 py-1 flex-wrap` 允许窄屏折行，运行中显示累计真实耗时（已完成步 `durationMs` + 当前运行步实时耗时）、累计真实上下行 Token 与当前阶段（`等待审批` → 正在执行的工具动作 / `等待模型响应` → `正在思考` → `正在生成`）；运行中工具行与推理/模型行紧邻呼吸点跳动实时耗时秒表（`X.Xs`）。
- **双行结构化步头（`StepGroup`）**：
  - 首行（`min-h-7 py-1`）：`ChevronRight` + `第 K 步`（`font-medium text-fg`）+ 模型名（`font-mono text-meta text-fg-secondary truncate`，带 `title` 悬浮全名）+ 右侧整步耗时（运行中实时跳动、审批挂起显示 `等待审批`、终态显示权威 `durationMs`）+ 运行态 `6px` `animate-breathe` 点；
  - 次行（`mt-1 flex flex-wrap items-center gap-x-2 gap-y-1 pl-5.5`）：与 `第 K 步` 左对齐，窄屏或大数字下自然换行且各步纵向对齐；若步骤既非等待首字态又无任何 TTFT / `tok/s` / 真实 Token 指标则不渲染次行，保持紧凑单行。
- **极简微分组与 `<dl>` 键值网格**：
  - 次行与顶部汇总条指标区按语义划为微分组（`bg-surface-subtle rounded-xs px-1.5 py-0.5 text-meta tabular-nums`，组内相邻子项以 `h-2.5 w-px bg-hairline` 发丝竖线隔开，图标统一 `lucide-react` `12px` `strokeWidth={1.6}` `aria-hidden`）：
    - 计时/速率组：`Clock` + 弱灰标签（`等待首字`/`首字`）+ `font-medium text-fg` 数值（等待中跳动 `X.Xs`，首字到达即刻锁定精确 `formatDuration`）；有速率时竖线后接 `Gauge` + `font-medium text-fg` 数值 + 弱灰单位 `tok/s`；
    - 上下行 Token 组：`ArrowUp` + `<span className="sr-only">↑</span>` + `font-medium text-fg` 千分位上行；仅当收到真实下行时才以竖线隔开渲染 `ArrowDown` + `<span className="sr-only">↓</span>` + `font-medium text-fg` 千分位下行；
  - `UsageDetail` 改为结构化响应式 `<dl>` 键值网格，以 `border-t border-hairline` 分隔模型名（整行 `break-all`）、计时段（首字 / 模型 / 整步 / 速率）与 Token 段（上行 / 下行 / 缓存读 / 缓存写 / 推理）；样式仅用 [tokens.md](../../design/tokens.md) 语义类，零边框、零阴影、零彩色胶囊、零 `design-waiver`。

### 3. 指标带平滑与缩写、流中逐步收起（[T-041](../../specs/T-041-smooth-compact-step-metrics.md) 补充）

- 汇总条与步头次行的 Token 数值改为千级起 k/M 缩写（`formatCompactTokenCount`），速率改为 `formatCompactRate`，两者以 `title` 给出精确值；第 2 节“千分位”口径在指标带内不再适用，仅保留于 `title` 与 `<dl>` 详情网格。
- 流中 Token 增长经 `useSmoothedCount` 按缓出曲线逐帧过渡，终态、下降与减少动态效果时立即落定，不改变“仅展示真实已上报 Token”的口径（首次出现直显，不从 0 计数）。
- 流中已有后继的步完成即收起（末步留到 `run_finished` 按终态规则处理），演进 [ADR-0017](0017-step-aggregated-turn-timeline.md) 单步收敛规则。

### 4. 审批挂起态去重与锁定外观收敛（[T-051](../../specs/T-051-approval-card-redesign.md) 补充）

- 存在 `pending`/`submitting` 审批卡时，仍保持全部计时暂停与零后台时钟；但 `等待审批` 文案与呼吸点收敛为顶部汇总条唯一承载，步头右侧改为静态冻结耗时（无耗时则留空、无呼吸点），正下方已挂载未决审批卡的工具行右侧不再重复渲染 `等待审批` 与呼吸点（已运行 ≥ 100ms 时保留静态冻结秒表，刚启动拦截时留白），演进第 2 节中“三处同显等待审批”的约定。
- 审批锁定展开期间，外层与所属步头折叠按钮置 `aria-disabled="true"`、取消悬停高亮并隐去折叠箭头（步头保留图标占位避免横向跳动），消除“可见箭头却点击无响应”的交互歧义。
- 按 [T-053](../../specs/T-053-resolved-approval-dismissal.md) 补充：流内审批卡仅在 `pending`/`submitting` 期间以完整卡片呈现；审批通过后直接退场并清理内存条目，过程叙事流中获批只读调用恢复参与探索簇合并；已归属工具行的拒绝/中止退去大卡片改由工具行说明行承接，无工具行兜底槽位收敛为单行轻量状态行。

### 5. 双模式展示分工与终态全步展开（[T-052](../../specs/T-052-dual-mode-chat-timeline.md) 补充）

- 运行中（`streaming`）默认渲染过程叙事流（去步界与步级遥测，仅保留顶部汇总条的实时阶段/总耗时/累计平滑 Token，按叙述正文、实时思考、跨步只读探索簇、变更与终端里程碑及超长前序按需折叠呈现）；大循环结束（含异常终态）与历史加载默认进入按步回溯视图且展开外层时全部步骤默认展开。
- 外层展开时于顶部汇总行右侧提供克制的 `按步` / `过程` 视图切换入口，切换记忆按生命周期隔离，大循环结束自动落回按步回溯视图；外层收折时隐藏该入口，审批挂起期间允许切入按步视图核查指标且不抢夺审批卡默认焦点。
- 前端视图层 `TimelineStep` 增加 `thinkingStartedAtMs` / `thinkingDurationMs` 纯瞬态字段（经 `stripLiveOutput` / `closeRunningSteps` 剥离），供过程叙事流展示思考耗时，零 Rust/IPC/Schema 改动。

### 6. 单步、回合汇总条与单会话缓存命中率及平均速率（[T-055](../../specs/T-055-cache-hit-rate-ui.md)、[T-056](../../specs/T-056-turn-summary-rate-and-cache.md) 补充）

- 命中率 = 缓存读 / 总上行（IR `input_tokens` 已含缓存读写），仅统计真实上报 `cacheReadTokens` 且上行 > 0 的步骤；未上报不进分母、不显示 `0%`，延续第 2 节“只展示真实上报 Token”口径。
- 单步取 `usage ?? liveUsage`（Anthropic `message_start` 流首即可显示），步头次行在 Token 组后渲染 `cache` 微分组，`UsageDetail` Token 段追加 `缓存命中`；会话级只累加权威 `step.usage`（按 Token 加权），经 `TitleBar` 新增的 `trailing` 插槽展示。
- 回合汇总条（[T-056](../../specs/T-056-turn-summary-rate-and-cache.md)）仅在终态（`!isRunning`）追加本轮加权平均纯生成速率（复用与单步 `computeTokensPerSecond` 相同的 `stepDecodeSample`，按 `Σ outputTokens / Σ decodeMs` 加权，与总耗时合入 `[data-metric-group="duration"]` 并以 `HairlineDivider` 隔开）与本轮缓存命中微分组（累加本轮权威 `step.usage`，挂于 `TokenMicroGroup` 之后），运行态不展示以保持过程叙事流汇总条精简，标题栏会话级指示保持保留，零 Rust/IPC/Schema 改动。

## 备选方案与放弃原因

- **修改 `crates/agent-core/` 新增内部实时进度事件**：会扩大会涉及的 SPI 与工作区范围；宿主末位 `Hook::before_model` + 复用 `is_first_token_event` 判据已能得到一致首字计时，并保持微内核零外部依赖与零改动。
- **流首对无用量协议做离线估算或渲染 `~` / `↓0`**：估算与计费口径不符且在界面制造虚假精确度，只在收到真实字段时渲染。
- **保留单行步头或采用带框卡片/彩色标签**：单行步头在超长模型名与双指标并存时相互挤压；带框或彩色标签违反 [anti-patterns.md](../../design/anti-patterns.md) 静谧精密灰阶基线。

## 后果（好的和坏的）

- **好**：零改动 `agent-core` 与 SQLite v4 即可实现流首真实上行可见、等待首字秒表到精确 TTFT 的即时切换、审批挂起零计时偏差与双行纵向对齐布局。
- **坏**：流运行态引入 100ms 视图时钟节拍（仅在运行中且非审批暂停时启用）；黄金流事件夹具与部分既有步头/汇总条测试断言须随 `T-039`/`T-040` 演进。

## 如何机械地守住这个决策

- `src-tauri/tests/{ipc_contract.rs,chat_bridge.rs}` 与 `src/test/ipc-golden-contract.test.ts`（`T-039`）：锁定 `PartialUsageDto`/`ModelProgress` 零 `Value::Null`、禁止序列化空对象 `"usage": {}` 与零密文泄露、`MessageStart` 丢弃占位 `output_tokens`、空事件过滤、`Hook::before_model` 改模透传、`BlockStart(ToolUse)` 首字触发先于增量事件、以及双端黄金夹具同步。
- `src/features/chat/{trace-steps.test.ts,StepTimeline.test.tsx,ChatWorkspace.test.tsx}`、`src/app/App.test.tsx`、`e2e/step-timeline.spec.ts` 与 `design-guard`（`T-040`）：锁定实时秒表、审批暂停/恢复、双行对齐不重叠、Anthropic 流首无 `↓0`、`<dl>` 键值网格、亮/暗双模式与 `680×800`/`920×800`/`1280×800` 三档视口截图核验，以及 `bun run lint` 零 `design-guard` 报错与零 `design-waiver`。
