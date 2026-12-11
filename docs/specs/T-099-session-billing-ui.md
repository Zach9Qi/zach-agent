---
status: doing
updated: 2026-12-12
task: T-099
---

# T-099 前端会话账单与步骤费用展示 UI

## 目标
在聊天状态栏（`SessionMetricsBar`）、回合汇总条（`StepTimeline`）、单步指标带（`StepGroup`）与步骤/压缩详情（`UsageDetail` / `CompactionDivider`）中以统一克制的美元微格式呈现真实锁存费用，严格区分 `$0` 免费与未知无定价，并在混合含未定价步骤时通过悬浮提示标明统计范围。

## 范围
- 做：
  - 在 `src/shared/model-metadata.ts`（或会话格式化共享纯模块）提供统一的整数微美元格式化纯函数（如 `< $0.001`、`$0.012`、`$1.25`、免费 `$0`，`undefined`/`null` 省略不渲染，不引入 CNY 汇率）。
  - 扩展 `src/features/chat/metrics/session-metrics.ts` 与 `SessionMetricsBar.tsx`：汇总全会话已结束步骤与压缩记录的 `costMicroUsd`，在「耗时 | tok/s | 缓存命中 | 费用 | 上下文」信息带按需展示累计费用；全部未知时省略，全免费显示 `$0`，混合存在未定价步骤/压缩时在 tooltip 明确提示「仅统计已定价步骤」。
  - 扩展 `src/features/chat/timeline/step-format.ts`、`StepTimeline.tsx`、`StepGroup.tsx`、`StepTimelineRows.tsx`（`UsageDetail`）与 `CompactionDivider.tsx`：按需展示单步费用、回合汇总费用、展开详情费用与压缩检查点费用，未知费用完全省略且不渲染占位符或 `$0`。
  - 补齐纯函数单测与核心组件展示/省略/混合未定价 tooltip 单测，通过 `design-guard`、`arch-guard` 与亮/暗双模式视觉核验。
- 不做：
  - 不修改任何 Rust 后端代码、SQLite Schema 或 Tauri IPC 契约（已在 [T-098](T-098-session-billing-backend.md) 完成）。
  - 不引入汇率换算，不在左侧会话列表栏强行新增多行账单装饰，不新增 `design-waiver`。

## 行为规格
1. **美元费用紧凑格式化与未知/免费区分**：
   - **给定**整数微美元 `costMicroUsd`
   - **当**格式化展示费用时
   - **那么**`0` 渲染为 `$0`，`1..999` 微美元紧凑展示 `< $0.001`（悬浮提示给出精确美元值），`>= 1_000` 微美元按清晰精度展示（如 `$0.012`、`$1.25`），`undefined`/`null` 返回空并彻底省略。
2. **`SessionMetricsBar` 会话累计费用与覆盖提示**：
   - **给定**会话已结束步骤与压缩记录中包含至少 1 项非空 `costMicroUsd`（含 `0`）
   - **当**渲染 `SessionMetricsBar` 时
   - **那么**展示费用微项；若存在未定价的有响应/有用量步骤或压缩记录，tooltip 明确标明统计覆盖数并提示「仅统计已定价步骤」；若全部未定价则不渲染费用项。
3. **步骤时间轴与详情费用展示**：
   - **给定**单步、回合或压缩检查点携带 `costMicroUsd`
   - **当**渲染 `StepTimeline` 汇总条、`StepGroup` 次行指标带、`UsageDetail` `<dl>` 网格与 `CompactionDivider` 展开元信息时
   - **那么**在对应语义位置紧凑展示美元费用，遵守 `docs/design/tokens.md`、`patterns.md` 与 `anti-patterns.md`，无边框卡片套框与锁类名测试。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 微美元格式化、会话/回合/单步费用聚合与混合未定价覆盖统计纯函数单测全绿 | `bun run test -- src/shared/model-metadata.test.ts src/features/chat/session-metrics.test.ts src/features/chat/trace-steps.format.test.ts` |
| A2 | `SessionMetricsBar`、`StepTimeline`、`UsageDetail` 与 `CompactionDivider` 费用展示与省略测试全绿 | `bun run test -- src/features/chat/ChatWorkspace.messages-metrics.test.tsx src/features/chat/StepTimeline.metrics.test.tsx src/features/chat/ChatWorkspace.compaction.test.tsx` |
| A3 | `design-guard`、`arch-guard`、`frontend-hygiene` 与全仓门禁全绿，零 `design-waiver` | `python harness/bin/hx.py gate --base main` |
| A4 | 亮/暗双模式核对 `docs/design/anti-patterns.md` 第 2 节（内置浏览器或 `E2E_SCREENSHOTS=1`） | 内置浏览器亮/暗双模式核查 |

## 设计要点
- 遵循 [tokens.md](../design/tokens.md)、[patterns.md](../design/patterns.md) 与 [anti-patterns.md](../design/anti-patterns.md)，复用 `text-meta`、`tabular-nums`、`MICRO_GROUP_CLASS` 与 `DetailGridSection` 现有视觉语言，不新增设计 token，零 `design-waiver`。
- 严守 ESLint `boundaries` 分层：纯微美元格式化函数落入 `src/shared/model-metadata.ts`，费用聚合统计复用 `src/features/chat/metrics/` 与 `src/features/chat/timeline/`。

## 待澄清
无。
