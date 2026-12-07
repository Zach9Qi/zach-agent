---
status: doing
updated: 2026-12-07
task: T-056
---

# T-056 回合汇总条平均 Token 速率与缓存命中率展示

## 目标
用户在每轮对话的汇总条（如 `已完成 12 步` 所在行）直接看到本轮加权平均纯生成速率与本轮缓存命中率，无需逐一展开步骤估算。

## 范围
- 做：
  - **纯函数（`src/features/chat/cache-stats.ts`）**：
    - 抽离内部累加逻辑，新增 `turnCacheStats(steps)`：遍历本轮步骤，仅累加权威 `step.usage` 中上报 `cacheReadTokens` 且 `inputTokens > 0` 的步骤（按 Token 加权、未上报不进分母、不采用流中 `liveUsage`），无可统计步骤返回 `undefined`；`sessionCacheStats` 复用同一累加逻辑。
    - 扩展 `formatCacheHitTitle(stats, { scope })` 支持 `scope: "step" | "turn" | "session"`；`scope: "turn"` 输出 `本轮缓存命中 47%：缓存读 420 / 上行 900`（有缓存写时附 ` · 缓存写 80`）`（统计 N 步）`。
  - **纯函数（`src/features/chat/step-format.ts` 并在 `trace-steps.ts` 重新导出）**：
    - 抽离单步纯生成样本提取 `stepDecodeSample(step)`，与 `computeTokensPerSecond` 保持严格同口径（要求权威 `usage.outputTokens > 0` 与 `modelDurationMs > 0`，`firstTokenMs` 存在且 `modelDurationMs > firstTokenMs` 时 `decodeMs = modelDurationMs - firstTokenMs`，否则回落 `modelDurationMs`）。
    - 新增 `TurnOutputRateStats` 与 `computeTurnOutputRate(steps)`：按 `Σ outputTokens / Σ decodeMs` 计算本轮加权平均纯生成速率，未上报输出或模型耗时的步骤不进入分母，无可统计步骤返回 `null`。
    - 新增 `formatTurnRateTitle(stats)`：精确悬浮说明串，如 `本轮平均速率 150.0 tok/s：下行 300 / 纯生成 2.0s（统计 2 步）`。
  - **展示原语与回合汇总条（`src/features/chat/step-timeline-metrics.tsx`、`StepGroup.tsx`、`StepTimeline.tsx`）**：
    - `step-timeline-metrics.tsx` 新增 `RateMetric`（`Gauge` + `formatCompactRate` + `tok/s`，带 `data-metric-rate` 与 `data-rate-scope`）供 `StepGroup` 与 `StepTimeline` 共享；`CacheMicroGroup` 新增 `scope?: "step" | "turn"` 与 `data-cache-scope`。
    - `StepTimeline.tsx` 仅在终态（`!isRunning`，含 `completed` / `cancelled` / `failed` / `max_steps_exceeded`）计算并展示本轮平均速率与本轮缓存命中率：
      - 平均速率与总耗时合入同一微分组 `[data-metric-group="duration"]`，以 `HairlineDivider` 隔开（耗时元素保持 `[data-summary-duration]`，速率使用 `RateMetric scope="turn"` 且带 `formatTurnRateTitle`）；仅有总耗时或仅有平均速率时分别单独渲染，两者均缺失时不渲染该组。
      - 本轮缓存命中率在 `TokenMicroGroup` 之后以 `<CacheMicroGroup stats={summaryCache} scope="turn" />` 渲染；无真实上报缓存读的步骤时不渲染。
      - 运行态（`streaming`）不展示回合平均速率与回合缓存命中率，保持运行态汇总条精简稳定。
    - 保留标题栏的整会话 `SessionCacheIndicator` 不变（标题栏看整条会话、汇总条看本轮、步头看单步）。
  - 同步 [patterns.md](../design/patterns.md) 第 4 节与 [ADR-0019](../architecture/adr/0019-live-model-progress-and-structured-step-metrics-ui.md) 补充节。
- 不做：
  - 运行态（`streaming`）回合汇总条滚动速率/缓存展示、整会话级平均速率、价格估算或跨会话统计。
  - 任何 Rust、IPC、SQLite Schema 或样式 Token 改动。

## 行为规格
- 给定终态回合含 2 步：第 1 步 `firstTokenMs = 420, modelDurationMs = 1420, outputTokens = 200`（纯生成 `1000ms`），第 2 步 `firstTokenMs = 300, modelDurationMs = 1300, outputTokens = 100`（纯生成 `1000ms`），那么汇总条计时/速率微分组依次展示总耗时 `3.2s`、发丝竖线与 `150 tok/s`，速率 `title` 为 `本轮平均速率 150.0 tok/s：下行 300 / 纯生成 2.0s（统计 2 步）`。
- 给定终态回合含多步不均匀输出（如 `900 tok / 9000ms` 与 `100 tok / 200ms`），那么本轮平均速率按总下行 / 总纯生成耗时加权为 `108.7 tok/s`（展示 `109 tok/s`），而非各步算术平均 `300 tok/s`。
- 给定终态回合混入无 `modelDurationMs`、`outputTokens = 0` 或失败无 `usage` 的步骤，那么这些步骤不计入速率分母与统计步数；若全部步骤均不可计算，那么汇总条不渲染速率，绝不显示 `0 tok/s`。
- 给定终态回合仅单帧响应（`firstTokenMs === modelDurationMs`），那么回落使用 `modelDurationMs` 参与累加，不除零。
- 给定终态回合含 2 步：第 1 步 `cacheReadTokens = 420, inputTokens = 900, cacheCreationTokens = 80`，第 2 步未上报 `cacheReadTokens`，那么汇总条在 Token 组后展示 `缓存 47%`，`title` 为 `本轮缓存命中 47%：缓存读 420 / 上行 900 · 缓存写 80（统计 1 步）`；若所有步骤均未上报 `cacheReadTokens` 或 `inputTokens <= 0`，那么汇总条不渲染缓存组，绝不显示 `0%`。
- 给定终态回合步骤真实上报 `cacheReadTokens = 0, inputTokens = 1200`（如 OpenAI），那么汇总条展示 `缓存 0%`。
- 给定运行态回合（`status = "streaming"`），即使前序步骤已完成且带有权威 `modelDurationMs` 与 `cacheReadTokens`（或当前步带有 `liveUsage`），那么回合汇总条不渲染平均速率与缓存命中率；一旦切入终态，立即展示。
- 给定异常终态回合（`cancelled` / `failed` / `max_steps_exceeded`），若已完成的步骤带有权威 `modelDurationMs`/`outputTokens` 或 `cacheReadTokens`，那么汇总条照常展示对应统计；若无可统计步骤则省略。
- 给定仅含 `modelDurationMs` + `outputTokens` 但缺少整步 `durationMs` 的终态回合，那么汇总条仍渲染 `[data-metric-group="duration"]` 并仅展示速率，无多余分隔线。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 纯函数单测：`turnCacheStats`、`formatCacheHitTitle(scope="turn")`、`computeTurnOutputRate`、`formatTurnRateTitle` 覆盖加权计算、未上报不稀释、单帧回落、零输出/除零保护与文案格式 | `bun run test -- src/features/chat/cache-stats.test.ts src/features/chat/trace-steps.test.ts` |
| A2 | 组件与集成测试：终态汇总条平均速率与缓存微分组、仅耗时/仅速率边界、运行态隐藏与切入终态显现、异常终态表现、标题栏会话缓存保持不变 | `bun run test -- src/features/chat src/app` |
| A3 | 亮/暗双模式与三档视口（`680×800` / `920×800` / `1280×800`）截图核验：`e2e/step-timeline.spec.ts` 断言汇总条平均速率与缓存命中率、精确 `title`、运行态隐藏与三档视口不溢出并产出亮/暗 PNG，逐图核对 [anti-patterns.md](../design/anti-patterns.md) 第 2 节；样式仅用 [tokens.md](../design/tokens.md) 语义类，`design-guard` 零未豁免报错、零 `design-waiver` | `bun run test:e2e -- e2e/step-timeline.spec.ts && bun run lint` |
| A4 | 全工作区门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点
- 口径一致性：回合速率与单步 `computeTokensPerSecond` 共享 `stepDecodeSample`（扣除首字等待与工具耗时，按 `Σ outputTokens / Σ decodeMs` 加权），保证单步回合的汇总条速率与第 1 步步头速率严格相等；回合缓存命中率与 `sessionCacheStats` 共享权威 `step.usage` 加权累加逻辑。
- 视觉克制：平均速率与总耗时复用既有微分组容器 `[data-metric-group="duration"]` + `HairlineDivider`，仅新增 1 个 `缓存 XX%` 微分组，与单步步头次行视觉语言一致，常规视口单行 `32px` 容纳且窄屏可经 `flex-wrap` 自然折行；零边框、零阴影、零新样式 Token。
- 纯前端展示与统计，零 Rust/IPC/Schema 改动，风险 `medium`。

## 待澄清
（无；人类已于 2026-12-07 确认三项口径：① 平均 Token 速率采用加权纯生成速率 `Σ下行 / Σ纯生成耗时`；② 仅在终态展示回合平均速率与缓存命中率；③ 保留标题栏整会话缓存命中率，三层共存。）
