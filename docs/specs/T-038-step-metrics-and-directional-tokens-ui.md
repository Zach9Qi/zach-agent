---
status: todo
updated: 2026-12-06
task: T-038
---

# T-038 单步模型、首字/速率与上下行 Token 展示 UI

## 目标
在聊天时间轴落地每一步当前模型名（超长仅截断模型名本身）、首字耗时与 `tok/s` 输出速率、外层汇总条与单步步头的 `↑上行 ↓下行` 千分位 Token 拆分展示，以及步内详情区扩展与 `fallback_step` 指标补全。

## 背景与现状
- [T-037](T-037-step-model-timing-metrics-contract.md) 已提供 `TraceStepDto.{firstTokenMs, modelDurationMs}`、`step_started.model`、`model_finished` 实时事件及 `applyStepEvent` 数据归并。
- 现状 `src/features/chat/trace-steps.ts:249-310` 使用 `formatTokens` 合并显示 `1.4k tokens` / `840 tokens`，`formatStepHeader` 未包含模型名、首字耗时与 `tok/s`，`mergeTerminalSteps`（`439-459`）未对 `fallback_step` 补齐 `model`/`durationMs`/`firstTokenMs`/`modelDurationMs`/`usage`/`stopReason`。
- 现状 `src/features/chat/StepTimeline.tsx:60-69, 150-191, 341-393` 步头未拆左右两栏且无超长模型 ID 截断保护，`UsageDetail`/`ModelRow`/`ReasoningRow` 未展示首字耗时、模型耗时、整步耗时、速率与缓存 Token 细分。
- 规范见 [ADR-0018](../architecture/adr/0018-step-model-timing-and-directional-tokens.md) 第 4 节、[patterns.md](../design/patterns.md) 第 4 节与 [tokens.md](../design/tokens.md)。

## 范围
- 做：
  - **指标计算、千分位格式化与快照合并（`src/features/chat/trace-steps.ts`）**：
    - 新增 `formatTokenCount(count)`（固定英文千分位逗号如 `1,240`，不依赖系统 locale）与 `formatTokenPair(usage)`（输出 `↑1,240 ↓340`）；
    - 新增 `computeTokensPerSecond(step)`：仅当 `usage.outputTokens > 0` 且 `modelDurationMs > 0` 时计算；当 `firstTokenMs !== undefined && modelDurationMs > firstTokenMs` 时按 `decodeMs = modelDurationMs - firstTokenMs` 计算 `(outputTokens * 1000) / decodeMs`，否则回落按 `modelDurationMs` 计算（防单帧/瞬时 flush 除零）；`formatTokensPerSecond(rate)` 小于 `0.1` 显示 `"<0.1 tok/s"`，其余保留 1 位小数（如 `"64.5 tok/s"`）；
    - 升级 `formatStepSummary` 为 `已完成 N 步 · X.Xs · ↑上行 ↓下行`（缺耗时或用量时省略对应段）；
    - 抽取 `formatStepMetrics(step)` 输出单步指标串（TTFT、`tok/s`，二者皆缺时回落 `formatDuration(durationMs)`，加 `↑上行 ↓下行`，缺项省略），供 `formatStepHeader` 与 `StepTimeline.tsx` 的 `StepGroup` 右栏共同复用；
    - 升级 `formatStepHeader` 复用 `formatStepMetrics` 产出包含步序、模型与单步指标的完整摘要串；
    - 升级 `mergeTerminalSteps`：对磁盘无 Trace 的 `fallback_step`（`id.endsWith(":step")` 且非规范格式）从终态快照补齐缺失的 `model`、`durationMs`、`firstTokenMs`、`modelDurationMs`、`usage`、`stopReason`；新增纯函数 `sumStepUsages(steps)` 并在 `src/app/App.tsx` 的 `mergeDetailWithTerminal` 中于补齐或追加带 `usage` 的步骤后同步重算消息级 `last.usage`，消除部分 Trace 落盘失败时外层汇总条与展开步之和的口径分叉。
  - **时间轴步头布局与步内详情区（`src/features/chat/StepTimeline.tsx`）**：
    - 单步步头改为左右两栏布局：
      - 左侧（`min-w-0 flex-1 flex items-center gap-1.5`）：`第 K 步`（`shrink-0 text-fg`）+ 独立空白文本节点 + 模型名（`min-w-0 truncate text-meta text-fg-secondary`，带 `title={step.model}`；超长模型名仅截断模型名本身，不挤压右侧指标）；
      - 右侧（`shrink-0 text-meta text-fg-secondary tabular-nums`）：独立空白文本节点后渲染 `formatStepMetrics(step)` + 运行中右端显示 `6px` `animate-breathe` 点（保证按钮无障碍名称中步序、模型名与指标具备空格分隔，不粘连）；
    - `UsageDetail` / `ModelRow` / `ReasoningRow` 展示模型名、首字耗时、模型耗时、整步耗时、输出速率与上下行/缓存读写/推理 Token 细分（均为千分位格式与 `tabular-nums`）；
    - 严守 [tokens.md](../design/tokens.md) 与 [anti-patterns.md](../design/anti-patterns.md)（零卡片套框、零彩色徽章/胶囊、零彩色左竖条、零渐变与阴影）。
  - **测试、E2E 与 ADR 收口**：
    - 更新并强化 `trace-steps.test.ts`、`StepTimeline.test.tsx`、`ChatWorkspace.test.tsx`、`App.test.tsx`、`e2e/tauri-mock.ts`、`e2e/step-timeline.spec.ts`；替换旧 `tokens` 合并串断言时保证每个测试文件的断言总数只增不减；
    - 合并时将 [ADR-0018](../architecture/adr/0018-step-model-timing-and-directional-tokens.md) 状态升为 `accepted` 并同步更新 [adr/README.md](../architecture/adr/README.md)。
- 不做：
  - 修改任何 Rust 代码、SQLite Schema、IPC 契约或 `src/features/design-specimen/`。
  - 修改 `src/styles.css` 中的色彩或字号 Token（复用既有语义类）。

## 行为规格
- 给定流式运行启动（`step_started` 含初始 `model`），工具尚未执行前，那么该步步头即时显示 `第 1 步` 与初始模型名及运行中呼吸点；当 `model_finished` 到达（即使随后立即进入长工具或挂起在审批卡），那么步头与详情区立即刷新为上游快照模型名、`首字 Xms`、`Y tok/s` 与 `↑上行 ↓下行`，无需等到 `step_finished`。
- 给定某步带有超长模型 ID（如 `accounts/fireworks/models/deepseek-v3p1-very-long-snapshot-identifier-20261206`），那么窄屏与桌面宽屏下仅模型名本身发生单行 `truncate` 截断并附 `title` 完整提示，`第 K 步` 与右侧 `首字 ... · ... tok/s · ↑... ↓...` 始终完整显示不被挤压或换行。
- 给定 `firstTokenMs = 420`、`modelDurationMs = 1420`、`outputTokens = 100`，那么 `computeTokensPerSecond` 按 `decodeMs = 1000` 算出 `100.0 tok/s`；给定单帧响应 `firstTokenMs = 500`、`modelDurationMs = 500`、`outputTokens = 20`，那么回落使用 `modelDurationMs = 500` 算出 `40.0 tok/s`（不除零）；给定超低速响应算出 `< 0.1`，那么格式化为 `"<0.1 tok/s"`；给定空输出或缺失 `modelDurationMs`，那么省略速率段。
- 给定步骤仅有 `durationMs` 而缺少 `firstTokenMs` 与 `tok/s`（如模型阶段前即取消、或历史空输出步），那么右侧指标区回落显示 `formatDuration(durationMs)`；给定多步完成且输入 `1,240`、输出 `340`，那么外层汇总条展示 `已完成 N 步 · X.Xs · ↑1,240 ↓340`（不依赖系统 locale）。
- 给定多步回合中第 0 步已有磁盘 Trace（`usage: 100/50`），第 1 步仅落盘消息而无 Trace 产出 `fallback_step`（`id` 以 `":step"` 结尾），终态快照保存第 1 步 `usage: 200/80` 及模型/计时字段，当切回该会话执行 `mergeDetailWithTerminal` 时，那么 `mergeTerminalSteps` 补齐第 1 步缺失的 `model`、`durationMs`、`firstTokenMs`、`modelDurationMs`、`usage`、`stopReason`，且 `App.tsx` 同步重算消息级 `usage` 为 `300/130`，使外层汇总条（`↑300 ↓130`）与展开后各步之和严格一致。
- 给定亮色与暗色外观下多步历史（含超长模型名、缓存/推理 Token 详情、失败/取消步）与实时流运行，那么亮/暗双模式截图均无卡片套框、彩色徽章/胶囊、彩色左竖条、渐变、阴影及对比度/重叠缺陷，且 `design-guard` 零未豁免报错。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `trace-steps.test.ts` 覆盖 `formatTokenCount`（固定英文千分位与零/大数）、`formatTokenPair`、`computeTokensPerSecond`（decode 减 TTFT、单帧 `firstTokenMs === modelDurationMs` 回落、零输出/零耗时/缺失返回 `null`）、`formatTokensPerSecond`（`<0.1 tok/s` 与 1 位小数）、`formatStepSummary`、`formatStepMetrics`、`formatStepHeader`（含缺失 TTFT/速率回落 `durationMs`）、`sumStepUsages` 及 `mergeTerminalSteps` 对 `fallback_step` 指标字段补齐 | `bun run test -- src/features/chat/trace-steps.test.ts` |
| A2 | `StepTimeline.test.tsx`、`ChatWorkspace.test.tsx` 与 `App.test.tsx` 覆盖超长模型名仅截断自身且带 `title`、右侧指标不被挤压、步头按钮无障碍名称含清晰空格分隔、`model_finished` 在工具/审批挂起前实时刷新、步内 `UsageDetail`/`ModelRow`/`ReasoningRow` 完整字段，以及“步 0 落盘 Trace + 步 1 为 `fallback_step`”切回后外层汇总条与步头 `↑/↓` 一致 | `bun run test -- src/features/chat src/app/App.test.tsx` |
| A3 | 亮/暗双模式截图核验：由 `e2e/step-timeline.spec.ts` 产出亮/暗 PNG 截图并逐图核对 [anti-patterns.md](../design/anti-patterns.md) 第 2 节（无嵌套卡片、无彩色胶囊/左竖条、无渐变阴影、长模型名不挤出指标、暗色对比度清晰）；样式仅用 [tokens.md](../design/tokens.md) 语义类，`design-guard` 零未豁免报错 | `bun run test:e2e -- e2e/step-timeline.spec.ts && bun run lint` |
| A4 | 全工作区门禁通过（含 `bun run typecheck`、全部前后端测试、`hx check`）且 `ADR-0018` 转为 `accepted` | `python harness/bin/hx.py gate` |

## 设计要点
- 完整契约见 [ADR-0018](../architecture/adr/0018-step-model-timing-and-directional-tokens.md) 第 4 节与 [patterns.md](../design/patterns.md) 第 4 节；实现严守 [tokens.md](../design/tokens.md) 语义类。
- 本任务仅改前端交互展示与单测/E2E（安全、IPC、Schema 与审批边界已由 `T-037` 及既有任务锁定），风险等级为 `medium`。
- 涉及文件：`src/features/chat/{trace-steps.ts,trace-steps.test.ts,StepTimeline.tsx,StepTimeline.test.tsx,ChatWorkspace.test.tsx}`、`src/app/{App.tsx,App.test.tsx}`、`e2e/{tauri-mock.ts,step-timeline.spec.ts}`、`docs/architecture/adr/{0018-step-model-timing-and-directional-tokens.md,README.md}`。预计生产代码 diff 约 200–280 行，含测试总 diff 控制在 950 行内（≤ 12 个文件）。

## 待澄清
（无；人类已于 2026-12-06 确认所有产品与边界取舍。）
