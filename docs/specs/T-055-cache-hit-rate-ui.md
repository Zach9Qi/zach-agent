---
status: done
updated: 2026-12-07
task: T-055
---

# T-055 单步与单会话提示缓存命中率展示

## 目标
用户能直接看到每一步和当前会话的提示缓存命中率，判断缓存是否生效、哪一步失效。

## 范围
- 做：
  - **纯函数（新增 `src/features/chat/cache-stats.ts`，避免 `step-format.ts` 继续膨胀）**：
    - `stepCacheStats(step)`：取 `usage ?? liveUsage`，仅当 `cacheReadTokens` 已真实上报且 `inputTokens > 0` 时返回 `{ cacheReadTokens, inputTokens, cacheCreationTokens?, steps: 1 }`，否则 `undefined`。
    - `sessionCacheStats(messages)`：遍历全部消息的 `steps`，只累加权威 `step.usage` 中上报了 `cacheReadTokens` 且 `inputTokens > 0` 的步骤（分母只含这些步骤，不被未上报步骤稀释）；无可统计步骤返回 `undefined`。
    - `formatCacheHitRate(stats)`：命中率 = `cacheReadTokens / inputTokens`（上限 1），按整数百分比输出；`0 < r` 且四舍五入为 0 时输出 `<1%`，`r < 1` 且四舍五入为 100 时输出 `99%`，恰为 0 / 1 时输出 `0%` / `100%`。
    - `formatCacheHitTitle(stats, { scope })`：精确值说明串，如 `缓存命中 47%：缓存读 420 / 上行 900 · 缓存写 80`（无缓存写字段时省略该段）；`scope: "session"` 时前缀 `本会话` 并附 `（统计 N 步）`。
  - **步头次行（`StepGroup.tsx`）**：Token 微分组之后新增 `data-metric-group="cache"` 微分组，内容 `缓存 47%`（弱灰标签 + `font-medium text-fg` 数值），`title` 为 `formatCacheHitTitle`；仅当 `stepCacheStats` 有值时渲染，并参与次行显隐判定。
  - **步内详情（`step-timeline-metrics.tsx` `UsageDetail`）**：Token 段在 `缓存写` 之后新增 `缓存命中` 字段。
  - **会话级（`TitleBar.tsx`、`App.tsx`、新增 `src/features/chat/SessionCacheIndicator.tsx`）**：`TitleBar` 新增 `trailing?: ReactNode` 插槽（位于标题与窗口控制按钮之间）；`App` 以 `sessionCacheStats(chatSessions.currentMessages)` 渲染 `SessionCacheIndicator`：`缓存命中 47%`（`text-meta text-fg-secondary tabular-nums`，数值 `font-medium text-fg`），`title` 附精确值与统计步数，挂 `data-tauri-drag-region` 不阻断拖动；无可统计步骤时不渲染。
  - 同步 [patterns.md](../design/patterns.md) 第 4 节与 [ADR-0019](../architecture/adr/0019-live-model-progress-and-structured-step-metrics-ui.md) 补充节。
- 不做：
  - 跨会话 / 全项目统计、回合级汇总条命中率、价格系数与节省估算、缓存失效原因诊断。
  - 任何 Rust、IPC、SQLite Schema 改动（数据已由 `traces.cache_read_tokens` / `cache_creation_tokens` 落盘并随会话详情加载）。

## 行为规格
- 给定步骤 `usage = { inputTokens: 900, outputTokens: 200, cacheReadTokens: 420, cacheCreationTokens: 80 }`，那么步头次行出现 `缓存 47%`，`title` 为 `缓存命中 47%：缓存读 420 / 上行 900 · 缓存写 80`，展开详情 Token 段含 `缓存命中47%`。
- 给定步骤 `usage` 不含 `cacheReadTokens`（协议未上报），那么步头无 `cache` 微分组，详情无 `缓存命中` 字段，绝不显示 `0%`。
- 给定 OpenAI 步骤 `usage = { inputTokens: 1200, outputTokens: 50, cacheReadTokens: 0 }`，那么显示 `缓存 0%`（真实上报的 0 命中）。
- 给定运行中步骤仅有 Anthropic `message_start` 投影的 `liveUsage = { inputTokens: 1500, cacheReadTokens: 1000 }`，那么步头立即显示 `缓存 67%`；收到权威 `usage` 后以权威值为准。
- 给定 `inputTokens` 为 0 或缺失，那么不计算命中率（避免除零）。
- 给定会话含 3 步：`420/900`、无缓存字段 `200`、`1000/1500`，那么会话命中率 = `(420+1000)/(900+1500)` = `59%`，`title` 注明统计 2 步；无任何可统计步骤时标题栏不渲染缓存指示。
- 给定命中率 `0.004` / `0.996`，那么分别显示 `<1%` / `99%`。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 纯函数单测：单步/会话统计、未上报不计入分母、除零保护、百分比边界与 title 文案 | `bun run test -- src/features/chat` |
| A2 | 组件与集成测试：步头 `cache` 微分组显隐与流中 `liveUsage`、`UsageDetail` 字段、`TitleBar` 插槽与 `App` 会话指示 | `bun run test -- src/features/chat src/features/window-chrome src/app` |
| A3 | 亮/暗双模式截图核验：`e2e/step-timeline.spec.ts` 断言步头 `缓存 47%` 与标题栏会话命中率并产出亮/暗 PNG，逐图核对 [anti-patterns.md](../design/anti-patterns.md) 第 2 节；样式只用 [tokens.md](../design/tokens.md) 语义类，`design-guard` 零未豁免报错、零 `design-waiver` | `bun run test:e2e -- e2e/step-timeline.spec.ts && bun run lint` |
| A4 | 全工作区门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点
- 口径：IR `input_tokens` 已统一为总上行（Anthropic 解析把缓存读写加回，OpenAI `prompt_tokens` / `input_tokens` 本身含缓存），命中率 = 缓存读 / 总上行，跨协议一致。Anthropic 额外上报缓存写，OpenAI 无该字段。
- 遵循 [ADR-0019](../architecture/adr/0019-live-model-progress-and-structured-step-metrics-ui.md)“只展示真实上报 Token”：未上报不显示 `0%`；会话分母只计上报步骤，按 Token 加权而非各步百分比平均。
- 会话统计只用权威 `step.usage`，流中 `liveUsage` 仅用于单步即时展示，避免会话值在流中来回跳动。
- 纯前端展示，零 Rust/IPC/Schema 改动，零新样式 Token，风险 `medium`。

## 待澄清
（无；人类已于 2026-12-07 确认只做单会话与单步命中率，按官方协议字段实现。）
