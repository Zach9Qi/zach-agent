---
status: doing
updated: 2026-12-07
task: T-053
---

# T-053 流内审批裁决后退场、无卡兜底紧凑状态行与探索簇恢复合并

## 目标
让流内审批卡仅在待决策期间以强描边阻塞卡出现，一旦批准通过或在已有工具行承接下拒绝/中止即退去大卡片容器，消除时间轴视觉噪音、恢复过程叙事流只读探索簇合并，并使当屏终态与 SQLite 历史加载保持视觉同构。

## 范围
- 做：
  - **审批卡片收敛规则（`src/features/chat/ApprovalCard.tsx`、`src/features/chat/step-projection.ts`）**：
    - `pending` / `submitting` 态维持完整流内确认卡（高/常规风险分层、默认焦点落 `拒绝`、零参数截断、底栏左右分离）。
    - `approved` 态统一返回 `null` 直接退场，零占位残留。
    - `denied` / `aborted` 态在无对应 `ToolRow` 承接的兜底槽位（`trailingApprovals` / `turnFallbackApprovals` / `orphanApprovals`）收敛为单行轻量状态行（无 `border-border-strong`、无 `bg-surface-raised`、无参数预览块与操作按钮；`CircleX` 危险红配 `已拒绝` 及原因、`CircleSlash` 中性灰配 `已中止`，带 `role="status"`）。
    - 在 `step-projection.ts` 导出单一真相源 `isVisibleFallbackApproval(card)`（`card.status !== "approved"`），过滤兜底容器以免渲染空 `<div>`/`<li>` 或遮蔽流式状态提示。
  - **工具行与步骤/画布容器收口（`src/features/chat/{StepTimelineRows,StepGroup,ChatWorkspace}.tsx`、`src/app/hooks/use-session-approvals.ts`）**：
    - `ToolRow` 仅在存在 `pending` / `submitting` 审批卡时渲染 `afterDetail`；已批准、已拒绝或已中止的归属卡一律不再工具行下方渲染大卡片，拒绝态无出参时由 `ToolRow` 的红字说明行回退承接 `已拒绝`（含原因），中止态继续由 `ToolRow` 的中性 `已中止` 说明行承接。
    - `StepGroup`、`ProcessStream` 与 `ChatWorkspace` 对 `trailingApprovals` / `turnFallbackApprovals` / `orphanApprovals` 按 `isVisibleFallbackApproval` 过滤；无可见兜底卡时不渲染空包装容器。
    - `useSessionApprovals.recordApprovalResolved` 在收到 `approved: true` 时即刻从会话审批列表中移除该条目，避免长会话内存累积，并保留 `denied` 条目支撑当屏 `ToolRow` 回退说明与 `ProcessStream` 拒绝终端免自动展开。
  - **过程叙事流探索簇恢复（`src/features/chat/process-projection.ts`）**：
    - `isExplorationToolCall` 仅对存在未决审批（`pending` / `submitting`）、`denied` 或 `aborted` 审批的只读工具（`file_read` / `file_list`）禁止并入探索簇；获批放行后的只读调用自动恢复与相邻只读调用合并为探索簇。
    - `buildProcessBlocks` 仅在 `trailing` 存在可见兜底卡时产出 `trailing_approvals` 块，避免已批准兜底卡打断探索簇或膨胀前序折叠计数。
  - **样板页、设计规范与测试同步**：
    - 同步更新 `src/features/design-specimen/ApprovalCard.tsx`（批准退场、拒绝收敛为单行轻量状态行）、`docs/design/patterns.md` 第 4–5 节、[ADR-0017](../architecture/adr/0017-step-aggregated-turn-timeline.md) 第 4 节、[ADR-0019](../architecture/adr/0019-live-model-progress-and-structured-step-metrics-ui.md) 第 4 节及全部单测与 E2E。
- 不做：
  - 修改任何 Rust 后端代码、审批策略引擎、IPC 事件或 SQLite Schema。
  - 修改 `src/styles.css` 语义 Token 或引入 `design-waiver`。

## 行为规格
- 给定绑定到 `ToolRow` 的常规或高风险审批卡，当收到 `approval_resolved(approved: true)` 时，那么审批卡直接从 DOM 消失（0 占位），对应 `ToolRow` 恢复运行/完成，展开步骤后仅见干净工具行（与 SQLite 历史重载一致）。
- 给定运行态过程叙事流中 `file_list` 触发审批并获批完成后紧接 `file_read`，当 `file_list` 处于 `pending` 时独立露出并展示审批卡；当 `file_list` 获批完成且无报错时，与后续 `file_read` 合并为同一只读探索簇（`已查阅 1 个文件、1 个目录`）。
- 给定绑定到 `ToolRow` 的审批卡被拒绝（`denied`）或中止（`aborted`），那么工具行下方不再渲染 `[data-approval-card]` 卡片容器；`ToolRow` 自身以红色说明行展示拒绝原因（出参缺失时回退展示 `已拒绝` 或 `已拒绝：<原因>`）或以中性灰展示 `已中止`，且过程流中被拒绝的 `terminal_exec` 仍不自动弹开重复详情。
- 给定无对应 `ToolRow` 承接的兜底审批卡（`trailingApprovals` / `turnFallbackApprovals` / `orphanApprovals`），当其变为 `approved` 时完全移除且不留空容器（若 `steps` 为空且处于流式态，正常恢复流式状态提示）；当其变为 `denied` 或 `aborted` 时收敛为单行轻量 `role="status"` 状态行（无 `border-border-strong`、无 `bg-surface-raised`、无参数 `<pre>` 与按钮）。
- 给定多会话并行或切离重载，批准通过的审批条在 `useSessionApprovals` 中即刻清理，不残留孤立审批卡且不影响安全底线（待决卡仍强制穿透展开、默认焦点落 `拒绝`、高风险隐藏 `本会话始终允许`）。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 单测与集成测试覆盖 `ApprovalCard` 批准退场与无卡兜底紧凑态、`ToolRow` 已决不挂卡与拒绝/中止回退说明、`process-projection` 获批只读工具回归探索簇与空兜底过滤、`useSessionApprovals` 内存清理、`ChatWorkspace`/`App` 兜底与空态清理及 `design-specimen` 同步 | `bun run test -- src/features/chat src/features/design-specimen src/app` |
| A2 | 亮/暗双模式截图核验：由 `e2e/approval-workspace.spec.ts` 与 `e2e/step-timeline.spec.ts` 产出亮/暗 PNG 并逐图核对 [anti-patterns.md](../design/anti-patterns.md) 第 2 节；样式只用 [tokens.md](../design/tokens.md) 语义类，`design-guard` 零未豁免报错、零 `design-waiver` | `bun run test:e2e -- e2e/approval-workspace.spec.ts e2e/step-timeline.spec.ts && bun run lint` |
| A3 | 全工作区门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点
- 纯前端状态清理与展示收口，零 Rust/IPC/SQLite 改动，零新样式 Token，风险等级为 `medium`。
- 安全底线严格不变：`pending` / `submitting` 审批卡仍强制穿透折叠、默认焦点落在 `拒绝`、高风险显琥珀并隐藏 `本会话始终允许`、命令与路径完整展示不截断。
- 同步演进 [patterns.md](../design/patterns.md) 第 4–5 节、[ADR-0017](../architecture/adr/0017-step-aggregated-turn-timeline.md) 第 4 节与 [ADR-0019](../architecture/adr/0019-live-model-progress-and-structured-step-metrics-ui.md) 第 4 节。

## 待澄清
（无；人类已于 2026-12-07 确认采用方案 A：审批通过直接退场，归属工具行的拒绝/中止由工具行承接，无工具行兜底槽位收敛为单行轻量状态行。）
