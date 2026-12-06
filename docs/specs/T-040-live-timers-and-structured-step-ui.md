---
status: todo
updated: 2026-12-06
task: T-040
---

# T-040 全链路动态计时、审批暂停与结构化步头指标 UI

## 目标
落地全链路实时动态计时（顶部汇总条、单步步头等待首字与整步耗时、工具/推理/模型行秒表）、人工审批挂起时的统一暂停与等待提示、不挤压模型名的双行结构化步头、极简灰阶微分组及 `<dl>` 展开详情网格，并通过亮/暗双模式与多视口截图验收。

## 背景与现状
- [T-039](T-039-live-model-progress-ipc.md) 已交付 `model_progress` 实时流事件、`step.liveUsage` 与步/工具瞬态计时字段（`startedAtMs`/`pausedAtMs`/`excludedWaitMs`）。
- 现状 `src/features/chat/StepTimeline.tsx:48-107, 356-594` 的外层汇总条为固定 `h-8`、步头为固定 `h-7` 单行左右分栏、运行中仅显示静态呼吸点、`UsageDetail` 为扁平 `<p>` 段落。
- 现状 `src/features/chat/ChatWorkspace.tsx:100-111, 353-387` 仅向时间轴传入扁平 `summary` 字符串，缺少运行总耗时跳动、累计真实 Token、`等待模型响应` 与 `等待审批` 阶段反馈。
- 规范见 [ADR-0019](../architecture/adr/0019-live-model-progress-and-structured-step-metrics-ui.md) 第 2 节、[patterns.md](../design/patterns.md) 第 4 节、[tokens.md](../design/tokens.md) 与 [anti-patterns.md](../design/anti-patterns.md)。

## 范围
- 做：
  - **时钟 Hook 与纯函数计时/聚合逻辑（`src/features/chat/use-live-clock.ts`、`src/features/chat/trace-steps.ts`）**：
    - 新增 `useLiveClock(active: boolean, intervalMs = 100): number`：仅在存在运行中且非全量审批挂起的计时目标时启动 `100ms` 节拍刷新时间戳，空闲、暂停或卸载时清理定时器；当 `active` 由 `false` 切回 `true`（审批恢复）时同帧立即同步当前时间戳且不回退，防止恢复首帧闪现 `0.0s`。
    - 扩展 `trace-steps.ts`：
      - `computeLiveElapsedMs(target, nowMs)` 按 `max(0, (pausedAtMs ?? nowMs) - startedAtMs - (excludedWaitMs ?? 0))` 计算步/工具扣除审批等待后的实时耗时（缺 `startedAtMs` 返回 `undefined`，不虚构 `0.0s`）；
      - `computeTurnLiveElapsedMs(steps, nowMs)` 汇总已完成步 `durationMs` 与运行步实时耗时；
      - `formatLiveSeconds(ms)` 输出 `X.Xs` 一位小数实时秒表；
      - `aggregateStepTokens(step)` 与 `aggregateTurnTokens(steps, messageUsage?)` 优先取权威 `usage` 否则取 `liveUsage`，分别统计真实已上报的 `inputTokens` 与 `outputTokens`（终态下若所有步均无权威 `step.usage` 且 `messageUsage` 为全零 `0/0`，返回 `undefined` 不输出虚构 `↑0 ↓0`；**严禁引入离线估算或 `~` 前缀，绝不在仅知上行时虚构 `↓0`**）；
      - `isStepWaitingForFirstToken(step)` 严格判定：`step.status === "running" && step.startedAtMs !== undefined && step.firstTokenMs === undefined && step.modelDurationMs === undefined && !step.thinkingText && !step.hasRedactedThinking && !step.text && step.toolCalls.length === 0`；
      - `resolveStreamingPhase(message, hasPendingApproval)` 按顺序输出 `等待审批` → 正在执行的工具动作（`describeRunningAction` 或回落 `正在执行工具`）→ `等待模型响应` → `正在思考` → `正在生成`；
      - 同步使 `formatStepSummary`/`formatStepMetrics` 复用上述口径：仅知单向真实用量时不输出虚构 `↓0`，未收敛全零终态不输出 `↑0 ↓0`。
  - **汇总条、双行步头、微分组与 `<dl>` 详情网格（`src/features/chat/StepTimeline.tsx`、`src/features/chat/ChatWorkspace.tsx`）**：
    - **顶部汇总条**：外层触发器改用 `min-h-8 py-1 flex-wrap items-center gap-x-2 gap-y-1` 允许窄屏自然折行；运行中渲染 `6px` `animate-breathe` 点 + 当前阶段文案 + 计时微分组（`Clock` 12px + 实时总耗时，审批挂起暂停）+ 已收到的真实上下行 Token 微分组（`ArrowUp`/`ArrowDown` 12px）；终态保留 `ListChecks` + 状态步数 + 耗时/Token 微分组 + `ChevronRight`；无步骤运行态同步采用 `resolveStreamingPhase`。
    - **双行结构化步头（`StepGroup`）**：按钮改用 `min-h-7 py-1` 纵向容器：
      - 首行：`ChevronRight` + `第 K 步`（`font-medium text-fg`）+ 模型名（`font-mono text-meta text-fg-secondary truncate`，带 `title` 悬浮全名，获充裕横向空间，绝不被大数字挤压）+ 右侧整步耗时（运行中为实时跳动 `X.Xs`、存在 `pending`/`submitting` 审批时显示中性 `等待审批`、终态为权威 `durationMs`）+ 运行态 `6px` `animate-breathe` 点；
      - 次行（`mt-1 flex flex-wrap items-center gap-x-2 gap-y-1 pl-5.5`）：与首行 `第 K 步` 左对齐，窄屏或大数字下自然换行且各步纵向对齐；若步骤既非等待首字态（`startedAtMs` 就绪）又无任何 TTFT / `tok/s` / 真实 Token 指标则不渲染次行，保持紧凑单行。
    - **极简微分组（次行与顶部汇总条共享）**：容器 `bg-surface-subtle rounded-xs px-1.5 py-0.5 text-meta tabular-nums`，组内相邻子项以 `h-2.5 w-px bg-hairline` 发丝竖线隔开，图标统一 `lucide-react` `12px` `strokeWidth={1.6}` `aria-hidden`：
      - 计时/速率组：`Clock` + 弱灰标签（`等待首字`/`首字` `text-fg-secondary`）+ `font-medium text-fg` 数值（等待中跳动 `X.Xs`，首字到达即刻锁定精确 `formatDuration`）；存在速率时竖线后接 `Gauge` + `font-medium text-fg` 数值 + `text-fg-secondary` `tok/s`；
      - 上下行 Token 组：`ArrowUp` + `<span className="sr-only">↑</span>` + `font-medium text-fg` 千分位上行；仅当收到真实下行时才以竖线隔开渲染 `ArrowDown` + `<span className="sr-only">↓</span>` + `font-medium text-fg` 千分位下行（各可访问文本节点间保留空格分隔）。
    - **运行中子行秒表与审批暂停**：`ToolRow`、`ReasoningRow` 与 `ModelRow` 的 `Metric` 在运行态紧邻呼吸点实时跳动当前耗时秒表（`X.Xs`，缺 `startedAtMs` 时不虚构）；存在 `pending`/`submitting` 审批卡时统一暂停计时并显示中性 `等待审批`（`text-fg-secondary`，琥珀色严格限定于 `ApprovalCard` 内部）。
    - **步内 `<dl>` 键值网格**：`UsageDetail` 改为结构化响应式 `<dl>` 键值网格，以 `border-t border-hairline` 分隔模型名（整行 `break-all`）、计时段（首字 / 模型 / 整步 / 速率）与 Token 段（上行 / 下行 / 缓存读 / 缓存写 / 推理），不虚构未上报字段；保留 `ModelRow` 的 `停止原因` 与未知模型回退显示；全部样式仅用 [tokens.md](../design/tokens.md) 语义类，零 `design-waiver`。
  - **测试、E2E 多视口/双模式核验与 ADR 收口**：
    - 更新并强化 `trace-steps.test.ts`、`StepTimeline.test.tsx`、`ChatWorkspace.test.tsx`、`App.test.tsx`（含 `useLiveClock` 与计时暂停单测，各文件断言总数只增不减）；
    - 更新 `e2e/tauri-mock.ts`（`resolve_approval` 按待决 `approval_requested` 匹配实际 `stepIndex` 回传，不再硬编码 `0`，支持多步流中 `stepIndex >= 1` 审批恢复）、`e2e/step-timeline.spec.ts`：覆盖亮/暗双模式与 `680×800`、`920×800`、`1280×800` 三档视口截图核验；
    - 合并时将 [ADR-0019](../architecture/adr/0019-live-model-progress-and-structured-step-metrics-ui.md) 状态升为 `accepted` 并更新 [adr/README.md](../architecture/adr/README.md)。
- 不做：
  - 修改任何 Rust 代码、SQLite Schema 或 IPC 契约。
  - 引入离线 Token 估算或修改 `src/styles.css` 中的色值与字号 Token。

## 行为规格
- 给定新运行发起且收到 `step_started(model: "claude-sonnet-4-5")`，当尚未收到任何内容增量时，那么顶部汇总条显示 `等待模型响应` 与跳动总耗时，步头首行显示 `第 1 步`、`claude-sonnet-4-5`、实时整步秒表与 `6px` 呼吸点，步头次行计时组显示跳动中的 `等待首字 X.Xs`；当收到 Anthropic `message_start` 投影出的 `model_progress(usage: { inputTokens: 1500, cacheReadTokens: 1000 })` 时，那么步头次行与汇总条立即显示真实上行 `1,500` 且绝不出现虚构 `↓0`；当首个内容块到达并收到 `model_progress(firstTokenMs: 320)` 时，那么次行计时组立即锁定为精确 `首字 320ms`，整步耗时继续跳动；当 `model_finished` 到达时，那么立即刷新精确模型名、`tok/s` 与完整 `↑/↓`。
- 给定运行中工具行在 0.4s 时触发 `approval_requested`（或卡片处于 `pending`/`submitting`），当等待 5 秒后通过 `approval_resolved` 批准恢复时，那么挂起期间顶部汇总条、所属步头右侧与对应工具行均暂停计时并显示中性 `等待审批`（琥珀色仅限 `ApprovalCard` 内部，同一步内已完成的先前工具保留其 `durationMs`），恢复后从 `0.4s` 连续续跑而不累加审批等待时长。
- 给定多步历史含超长模型 ID（如 `accounts/fireworks/models/deepseek-v3p1-very-long-snapshot-identifier-20261206`）与无 TTFT/速率/Token 的极简步（仅有 `durationMs: 500`），当在窄窗（`680×800`）与桌面窗（`920×800`、`1280×800`）渲染时，那么首行长模型名仅截断自身并带 `title`、绝不被次行大数字挤压，多步次行左边缘均与 `第 K 步` 纵向对齐且大数字自然换行无横向溢出，极简步不渲染次行保持紧凑单行。
- 给定展开存在推理/模型详情且含模型名、首字/模型/整步/速率与上行/下行/缓存读写/推理用量的步骤，那么 `UsageDetail` 渲染为 `<dl>` 键值网格，模型名整行 `break-all`，并以 `border-t border-hairline` 分隔各段；若某步仅知上行或部分计时，则只渲染已上报键而不虚构 `下行 0`。
- 给定亮色与暗色外观及 `680×800`、`920×800`、`1280×800` 三档视口截图，那么逐图核对满足零重叠、零裁切、模型名清晰、次行对齐、`anti-patterns.md` 第 2 节全项通过，且 `design-guard` 零未豁免报错、零 `design-waiver`。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 前端单测与集成测试覆盖 `useLiveClock`、`computeLiveElapsedMs`、`computeTurnLiveElapsedMs`、`aggregateStepTokens`/`aggregateTurnTokens`（流首无 `↓0`）、`resolveStreamingPhase` 5 阶段、双行步头对齐与紧缩省略、微分组与 `<dl>` 网格、工具/推理/模型行秒表与审批挂起暂停 | `bun run test -- src/features/chat src/app/App.test.tsx` |
| A2 | 亮/暗双模式 + 三档视口（`680×800`、`920×800`、`1280×800`）截图核验：由 `e2e/step-timeline.spec.ts` 产出亮/暗及窄/宽视口 PNG 并逐图核对 [anti-patterns.md](../design/anti-patterns.md) 第 2 节（零重叠、零裁切、模型名清晰、各步次行纵向对齐、计时跳动、审批暂停、Anthropic 流首无 `↓0`）；样式仅用 [tokens.md](../design/tokens.md) 语义类，`design-guard` 零未豁免报错、零 `design-waiver` | `bun run test:e2e -- e2e/step-timeline.spec.ts && bun run lint` |
| A3 | 全工作区门禁通过且 `ADR-0019` 转为 `accepted` | `python harness/bin/hx.py gate` |

## 设计要点
- 完整契约见 [ADR-0019](../architecture/adr/0019-live-model-progress-and-structured-step-metrics-ui.md) 第 2 节与 [patterns.md](../design/patterns.md) 第 4 节；严守 [tokens.md](../design/tokens.md) 语义类。
- 本任务仅改前端交互计时与展示及单测/E2E（流事件契约与脱敏边界已由 `T-039` 锁定），风险等级为 `medium`。
- 涉及文件：`src/features/chat/{use-live-clock.ts,trace-steps.ts,trace-steps.test.ts,StepTimeline.tsx,StepTimeline.test.tsx,ChatWorkspace.tsx,ChatWorkspace.test.tsx}`、`src/app/App.test.tsx`、`e2e/{tauri-mock.ts,step-timeline.spec.ts}`、`docs/architecture/adr/{0019-live-model-progress-and-structured-step-metrics-ui.md,README.md}`。预计生产代码 diff 约 280–380 行，含测试总 diff 控制在 1,100 行内（≤ 12 个文件）。

## 待澄清
（无；人类已于 2026-12-06 确认所有产品与边界取舍。）
