---
status: done
updated: 2026-12-15
task: T-171
---

# T-171：重试等待每秒倒计时与折叠 `Attempt` 时间轴明细 UI

## 目标
让用户在模型调用发生自动重试退避等待时，能在时间轴顶部直接看到逐秒递减至「即将重试」的剩余等待倒计时，并在按步与过程两种时间轴视图下按需展开查看每次尝试（`Attempt`）的序号、状态、模型、耗时、首字耗时、残字标记与脱敏错误原因。

## 范围
- 做：
  - `src/types/ui-chat.ts` 与 `src/features/chat/timeline/step-reducer.ts`：
    - `StepRetryWait` 新增 `scheduledAtMs: number`，在 `step_retry_scheduled` 写入 `scheduledAtMs: nowMs`（保留既有 `attempts` 记录与 `resetDraft` 清理、`stripLiveOutput` / `closeRunningSteps` 剥离行为）。
  - `src/features/chat/timeline/StepTimeline.tsx`：
    - 将 `Boolean(activeRetryWait)` 纳入 `hasActiveTicker`，确保即使当前步缺少 `startedAtMs`，`useLiveClock` 仍驱动重试倒计时；
    - 依据 `remainingMs = Math.max(0, delayMs - Math.max(0, liveNow - scheduledAtMs))` 按整秒向上取整渲染 `剩余 Ns`，归零展示 `即将重试`，以 `tabular-nums` 防抖动。
  - `src/features/chat/timeline/StepAttemptsRow.tsx`、`StepGroup.tsx`、`process-projection.ts`、`ProcessStream.tsx`：
    - 新增独立折叠组件 `StepAttemptsRow`，仅在 `(step.attempts?.length ?? 0) > 0` 时渲染，默认折叠展示克制摘要（如 `重试记录 · 2 次尝试（1 次失败）` 或 `重试记录 · 3 次尝试`）；
    - 展开后按 `attemptIndex` 递增列出每次尝试的紧凑行（`bg-surface-subtle` 容器、项间 `border-t border-hairline` 分隔，无外层边框与阴影）：1-based 序号（`#1`）、状态文案（`失败` 用 `text-danger`、`已取消` 用 `text-fg-secondary`、`成功` 用 `text-fg`）、截断模型名 + `title`、`formatDuration(durationMs)`、可选首字耗时 `firstTokenMs`、非成功态 `hadPartialOutput` 轻标注（失败为 `断流前有残字`，取消为 `中断前有残字`）以及脱敏 `errorCode` / `errorMessage`（紧凑两行截断 + `title`）；
    - 同步接入按步视图（`StepGroup`）与过程视图（`process-projection` + `ProcessStream`）。
  - 单测：`src/features/chat/trace-steps.test.ts`、`src/features/chat/StepTimeline.live-clock.test.tsx`、`src/features/chat/StepTimeline.test.tsx`。
- 不做：
  - 不改任何 Rust 代码（`crates/`、`src-tauri/`）、IPC/DTO 契约与生成文件。
  - 不改顶层窗口与主列表滚动壳层（`src/app/App.tsx`、`TitleBar.tsx`、`SettingsView.tsx`、`src/styles.css`）。
  - 不新增自定义 Token 或 `design-waiver`；不实现 Phase 2 `Steer` / `Follow-up`。

## 行为规格
1. **给定** `applyStepEvent` 依次收到 `step_attempt_failed` 与 `step_retry_scheduled`（带 `delayMs` 与时间戳 `nowMs`）；
   **当** 归并生成 `TimelineStep`；
   **那么** `step.retryWait.scheduledAtMs` 等于 `nowMs`，且 `step.attempts` 完整保留已记录的尝试条目；收到 `step_retry_resolved` 或收口/剥离时清除 `retryWait` 并保留 `attempts`。
2. **给定** 运行中步骤存在 `retryWait`（无论该步是否已有 `startedAtMs`），`delayMs = 3000`、`scheduledAtMs = T`；
   **当** `StepTimeline` 处于流式态并随虚拟时钟逐秒推进；
   **那么** 等待提示条依次展示 `剩余 3s` → `剩余 2s` → `剩余 1s` → `即将重试`（100ms 子秒推进不引起文案抖动）；收到 `step_retry_resolved` 清除 `retryWait` 后，等待提示条退场且无其他活跃计时目标时停止后台定时器。
3. **给定** 某步骤 `attempts` 为空或未定义；
   **当** 在按步视图或过程视图渲染 `StepTimeline`；
   **那么** 不渲染「重试记录」行。
4. **给定** 某步骤包含多次 `attempts`（如第 1 次失败带 `hadPartialOutput: true`、`firstTokenMs`、`errorCode`/`errorMessage`，第 2 次成功）；
   **当** 在按步视图或过程视图渲染并点击「重试记录」；
   **那么** 默认处于折叠态（`aria-expanded="false"`），摘要显示尝试与失败计数；点击展开后按 `attemptIndex` 递增列出 `#1`、`#2` 等紧凑行，仅对非成功态且 `hadPartialOutput === true` 显示残字轻标注，完整呈现状态、模型、耗时、首字耗时与脱敏错误原因。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | Reducer、倒计时虚拟时钟与折叠 `Attempt` 组件单测全绿，类型与 lint 零告警（含 `design-guard`、`control-rhythm`、`arch-guard`、`test-guard`） | `bun run test; if ($LASTEXITCODE -eq 0) { bun run typecheck }; if ($LASTEXITCODE -eq 0) { bun run lint }` |
| A2 | 定向步骤时间轴 E2E 回归全绿，无布局溢出与色彩回归 | `bun run test:e2e -- e2e/step-timeline.spec.ts e2e/step-timeline-live.spec.ts` |
| A3 | 全仓门禁全绿 | `python harness/bin/hx.py gate` |
| A4 | 样式仅使用 `docs/design/tokens.md` 语义类，`design-guard` 零未豁免报错；亮/暗双模式经内置浏览器核对 `docs/design/anti-patterns.md` 第 2 节（无卡片套卡片、无彩色左竖条、无彩虹状态徽章、暗色文字与发丝线对比清晰） | 内置浏览器亮/暗双模式视觉验收（主会话核验） |

- [x] A4 亮/暗双模式内置浏览器视觉核验（已完成 1280×800 与 700×800 亮/暗双模式核验，无反模式与溢出）

## 设计要点
- 依据 [ADR-0034](../architecture/adr/0034-resilience-resumable-turns-and-run-control.md) 第 3、5 节与 [resilience-and-run-control.md](../exec-plans/active/resilience-and-run-control.md) Phase 1，本任务作为 `T-168` 垂直切片之后的独立 `medium` 纯 UI PR 交付，零后端/IPC 耦合。
- `StepAttemptsRow` 独立成组件文件，控制 `StepGroup.tsx` 与 `ProcessStream.tsx` 行数低于 500 行软上限；过程视图通过在 `process-projection.ts` 新增 `{ kind: "attempts" }` 块将重试记录统一纳入无步界过程流（运行中等待重试时也可在过程视图即时查看失败尝试明细）。
- 后端 `crates/agent-core/src/runtime/retry_loop.rs` 在成功尝试完成时也会将 `had_partial_output` 置为 `true`（表示本轮有内容块流出），因此前端仅对 `status !== "completed"` 的尝试展示残字轻标注，避免成功尝试误标「断流前有残字」。

## 待澄清
- 无。
