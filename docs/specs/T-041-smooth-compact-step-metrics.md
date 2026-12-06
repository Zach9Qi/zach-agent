---
status: done
updated: 2026-12-06
task: T-041
---

# T-041 指标带 Token 平滑与缩写、流中逐步收起

## 目标
流式运行时 Token 数字平滑递增而非逐帧跳变，大数 Token 与速率在指标带按 k/M 缩写，每一步完成即收起，不等整轮结束。

## 背景与现状
- 人类 2026-12-06 反馈：Token 变化太快；数量过大时希望缩写，速率同理；每一步完成就可以收起。
- 现状 `src/features/chat/StepTimeline.tsx` 的 `TokenMicroGroup` 直接渲染 `formatTokenCount` 千分位全量，`liveUsage` 每次刷新都直接跳到新值；步头速率固定一位小数。
- 现状 `computeStepAutoOpen` 在 `streaming` 下对所有步返回展开，已完成步要等 `run_finished` 才收折（[ADR-0017](../architecture/adr/0017-step-aggregated-turn-timeline.md) 第 3 节）。

## 范围
- 做：
  - `trace-steps.ts` 新增 `formatCompactTokenCount`（四舍五入后小于 `1,000` 原样显示，千级起 `1.5k` / `12.3k` / `123k` / `1.2M` / `123M`，进位越档时升档）与 `formatCompactRate`（`<0.1`、百以下一位小数、百级取整、千级起 `1.2k`，不含单位）。
  - 新增 `use-smoothed-count.ts`：`useSmoothedCount(target, enabled = true, durationMs = 400)`，增长时按缓出曲线逐帧过渡；首次出现直接显示、下降或缺失立即跳变、`enabled=false`、`prefers-reduced-motion: reduce` 或缺少 `requestAnimationFrame` 时不做动画；到达目标即停帧，卸载取消。
  - `StepTimeline.tsx`：汇总条与步头次行 Token 组改用平滑值 + 缩写，方向子项 `title` 给出精确千分位（`上行 123,456`）；平滑仅在回合 `streaming` 时启用，终态立即落定精确值。步头速率改用 `formatCompactRate`，`title` 给出精确 `formatTokensPerSecond`。展开详情 `<dl>` 网格保持精确千分位与一位小数速率不变。
  - `computeStepAutoOpen`：`streaming` 下已有后继的 `completed` 步即时收起，运行中、失败、中止步与末步保持展开（末步留到 `run_finished` 按终态规则处理，避免异常收口时先收后展）；用户手动切换过的步仍尊重其选择，审批锁定规则不变。
  - 同步 [patterns.md](../design/patterns.md) 第 4 节、[ADR-0017](../architecture/adr/0017-step-aggregated-turn-timeline.md) 单步收敛规则与 [ADR-0019](../architecture/adr/0019-live-model-progress-and-structured-step-metrics-ui.md) 补充节。
- 不做：
  - 修改 Rust、IPC、Schema；修改实时秒表 `X.Xs` 的刷新节拍。
  - 流中实时速率（速率仍在 `model_finished` 后出现）。

## 行为规格
- 给定 `formatCompactTokenCount`，当输入 `999` / `1,000` / `1,500` / `12,345` / `99,950` / `999,500` / `1,234,567`，那么分别输出 `999` / `1.0k` / `1.5k` / `12.3k` / `100k` / `1.0M` / `1.2M`。
- 给定 `formatCompactRate`，当输入 `0.05` / `64.54` / `99.96` / `153.4` / `960` / `1234`，那么分别输出 `<0.1` / `64.5` / `100` / `153` / `960` / `1.2k`。
- 给定流中某步下行 Token 从 `100` 变为 `900`，当变化发生，那么当帧仍显示 `100`，随后若干动画帧内单调递增并最终精确停在 `900`；系统开启减少动态效果时立即显示 `900`。
- 给定回合收口（非 `streaming`）时 Token 由流中累计切换为权威用量（含权威值与流中最后一次累计相同、过渡尚未走完的情况），那么立即显示精确值，不做过渡。
- 给定汇总用量 `↑1,234,567 ↓98,765`，那么汇总条显示 `1.2M` 与 `98.8k`，悬浮分别显示 `上行 1,234,567`、`下行 98,765`；展开推理详情仍显示 `上行123,456`、`速率1234.0 tok/s` 等精确值。
- 给定流中第 1 步完成、第 2 步开始，那么第 1 步即时收起、第 2 步展开；用户随后手动展开第 1 步，后续推进不再收起它；流中失败步保持展开并显示错误原因。
- 给定流中仅有的末步已 `completed` 而 `run_finished` 尚未到达，那么该步保持展开；随后以 `max_steps_exceeded` 收口时仍保持展开，不出现先收后展。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `trace-steps.test.ts` 覆盖两个缩写函数（含进位升档边界）；`use-smoothed-count.test.tsx` 覆盖首现直显、缓出过渡、续接不回跳、下降跳变、`enabled=false`、减少动态效果、卸载取消；`StepTimeline.test.tsx` 覆盖流中逐步收起、手动展开不被收起、失败步保持展开、缩写与 `title` 精确值、详情保留精确值、流中 Token 逐帧平滑 | `bun run test -- src/features/chat src/app/App.test.tsx` |
| A2 | 亮/暗双模式截图核验沿用 `e2e/step-timeline.spec.ts`（步头速率断言随缩写更新）；样式只用 [tokens.md](../design/tokens.md) 语义类，`design-guard` 零未豁免报错、零 `design-waiver` | `bun run test:e2e -- e2e/step-timeline.spec.ts && bun run lint` |
| A3 | 全工作区门禁通过 | `python harness/bin/hx.py gate` |

## 设计要点
- 缩写阈值取 `1,000`（人类 2026-12-06 确认）：千级起统一缩写，指标带宽度稳定；一位小数在 `<100` 档保留，避免 `12k` → `13k` 的粗跳。悬浮 `title` 与展开详情保留精确值。
- 平滑用 `useSyncExternalStore` + 实例内 store，`requestAnimationFrame` 驱动，不引入动画依赖；曲线与 `--ease-apple` 同为缓出。
- 风险 `medium`：仅前端展示与折叠策略，契约文档同 PR 更新。

## 待澄清
（无；缩写阈值 `1,000` 已由人类确认，“流中失败步保持展开”沿用既有异常态规则。）
