---
status: done
updated: 2026-12-10
task: T-073
---

# T-073：输入舱下方会话级指标信息带（总耗时、Token 速率、缓存命中）

## 目标

将原本置于标题栏右侧的会话级缓存命中率迁至悬浮输入舱正下方，并与「会话总耗时」「会话级 Token 速度」汇总为一条极简无边框只读信息带，让标题栏回归纯粹的「标题 + 工作区 + 窗口三键」，同时让用户在阅读最新回复与输入时就近掌握整段会话的真实执行效率。

## 范围

- **含**：
  - `src/features/chat/session-metrics.ts`（新建）与 `src/features/chat/session-metrics.test.ts`（新建）：纯统计与格式化模块——汇总全会话已结束步骤的累计执行耗时（`sessionDurationStats` / `formatSessionDuration` / `formatSessionDurationTitle`）、全会话加权平均纯生成速率（`sessionOutputRateStats` / `formatSessionRateTitle`），并组合既有 `sessionCacheStats` 导出 `computeSessionMetrics`。
  - `src/features/chat/SessionMetricsBar.tsx`（新建）：输入舱正下方无边框无底色极简单行只读信息带（居中、`text-meta text-fg-secondary tabular-nums`、数值 `font-medium text-fg`、`12px` 线性图标与 `1px` `bg-hairline` 发丝竖线分隔，各指标按需显隐并附精确 `title` 悬浮说明）。
  - `src/features/chat/ChatWorkspace.tsx`：在 `[data-composer-dock]` 内 `composerForm` 正下方挂载 `SessionMetricsBar`；无指标时保持原 `pb-4`（16px）底距，有指标时调整底距使信息带贴底均衡且不露出滚动正文。
  - `src/app/App.tsx`、`src/features/window-chrome/TitleBar.tsx`、删除 `src/features/chat/SessionCacheIndicator.tsx`：移除顶栏缓存命中胶囊（保留 `TitleBar` 通用 `trailing` 插槽供未来复用）。
  - 测试与 E2E 同步：`src/features/chat/ChatWorkspace.test.tsx`、`src/app/App.test.tsx`、`e2e/layout-invariants.ts`、`e2e/step-timeline.spec.ts`。
  - 文档更新：`docs/design/patterns.md` 第 1、4、6 节。
- **不含**：
  - 不改后端 Rust 代码、IPC 契约或 SQLite Schema，不改顶层窗口滚动壳层布局，不引入新样式 Token。

## 行为规格

1. **计算口径（零后端改动，严格只使用已落盘/权威步骤字段，不因流中 `liveUsage` 抖动）**：
   - **会话总耗时**：累加本会话所有非 `running` 且具合法非负 `durationMs` 步骤的 `step.durationMs`（即 Agent 实际思考、生成与工具执行总耗时，自动剔除审批等待与用户离开间隔）；格式自适应：`ms`（`< 1s`）、`X.Xs`（`< 60s`）、`Mm SSs`（`< 1h`）、`Hh MMm`（`>= 1h`，进位边界防 `60.0s` / `60s` / `60m` 溢出），悬浮 `title` 给出精确总耗时与统计步数。
   - **会话级 Token 速度**：复用 `step-format.ts` 的 `computeTurnOutputRate` 对全会话全部步骤做加权平均纯生成速率 `Σ outputTokens / Σ decodeMs`（其中 `decodeMs = modelDurationMs > firstTokenMs ? modelDurationMs - firstTokenMs : modelDurationMs`），显示复用 `formatCompactRate` + `tok/s`，悬浮 `title` 给出 `本会话平均速率 …：下行 … / 纯生成 …（统计 N 步）`。
   - **会话级缓存命中率**：直接复用 `cache-stats.ts` 的 `sessionCacheStats`、`formatCacheHitRate` 与 `formatCacheHitTitle(stats, { scope: "session" })`，未上报缓存读的步骤不计入分母，绝不虚构 `0%`。
2. **显隐与布局规则**：
   - 三项指标独立按需显示，仅存在真实数据时渲染对应项；若三项均为空（新会话、纯文本无步骤或刚回退至空会话），整行不渲染，保持空白态与 `pb-4` 原始底距。
   - 标题栏不再渲染 `[data-session-cache]`；输入舱下方以 `[data-session-metrics]` 承载 `[data-session-duration]`、`[data-session-rate]`、`[data-session-cache]`，无边框、无底色、无阴影，位于 `.composer-fade` 遮罩层之上确保滚动正文不透字。

## 验收项

| 项 | 期望 | check |
|---|---|---|
| 纯函数与组件/应用集成单测 | 覆盖三项聚合口径、自适应时长进位边界、忽略 `running`/`liveUsage`、按需显隐、顶栏移除旧胶囊与输入舱下方联动（含切会话） | `bun run typecheck; bun run test -- src/features/chat src/app` |
| 布局不变量、双模式视觉与 E2E 回归 | `design-guard` 全绿；亮/暗双模式核验信息带对比度、无边框克制形态与滚动不露字；`step-timeline`、`chat-scroll`、`smoke` 端到端全绿 | `bun run lint; bun run test:e2e -- e2e/step-timeline.spec.ts e2e/chat-scroll.spec.ts e2e/smoke.spec.ts` |
| PR 门禁 | 静态与相关域门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点

- 遵循 [tokens.md](../design/tokens.md)、[patterns.md](../design/patterns.md) 第 1、4、6 节与 [anti-patterns.md](../design/anti-patterns.md) 第 2 节；不向 `ChatWorkspace` 增加多余 props（直接复用既有 `messages`）。
- 新增模块保持 `<= 650` 行、`useState <= 8`、`Props <= 15`；测试只断言语义角色、文本、`title` 与显隐行为，不锁定 Tailwind 类名。

## 待澄清

- 无（已由人类确认落位在悬浮输入舱下方、总时长采用累计执行耗时口径）。
