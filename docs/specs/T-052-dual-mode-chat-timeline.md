---
status: doing
updated: 2026-12-07
task: T-052
---

# T-052 会话双模式时间轴：运行态过程叙事流、终态全步展开回溯与轻量视图切换

## 目标
让用户在 Agent 大循环运行中直接看到连续清晰的工作过程并在语义边界自动收缩已完成细节，而在大循环结束后默认进入按步回溯视图、一次点开即全部步骤展开，同时支持克制的双视图互切。

## 范围
- 做：
  - **纯视图投影层（`src/features/chat/process-projection.ts`）**：
    - 将 `TimelineStep[]` + `approvalsByStepId` 拍平投影为连续语义块序列（`thinking` / `narrative` / `exploration` / `action` / `trailing_approvals` / `abnormal`），不引入“第 K 步”边界与步级遥测。
    - 只读内置工具（`file_read`、`file_list`）在非错误、非中止、无挂载审批卡时自动跨步合并为 `exploration` 簇（并吸收其间无正文且已完成的短思考）；仅 1 项只读工具且无吸收思考时不套壳，直接输出为单行动作；出错、中止或带审批卡的只读工具必须独立露出，不藏进探索簇。
    - `file_edit` 提取灰阶行变更统计（`+N -M`）；计算活跃前沿标记（`isFrontier`）供终端输出按态收展。
    - 超长任务按需折叠：纯函数 `splitProcessBlocksForFolding` 保留末尾至少 `6` 个语义块（且绝不折叠含运行中状态或未决审批卡的块），当可折叠前序已完结块数 `>= 4` 时收敛为顶部可展开的「更早过程」摘要项（按查阅/修改/运行/失败汇总计数）。
  - **运行态思考瞬态耗时（`src/types/ui-chat.ts`、`src/features/chat/step-reducer.ts`）**：
    - 在前端视图层 `TimelineStep` 补充 `thinkingStartedAtMs` 与 `thinkingDurationMs`（纯瞬态字段，经 `stripLiveOutput` 与 `closeRunningSteps` 清理，不进 IPC 契约）。
  - **过程叙事流渲染（`src/features/chat/ProcessStream.tsx`）**：
    - 叙述正文（`narrative`）以 `text-body text-fg` 左对齐直铺阅读列，与最终落底正文保持同位无跳动；其余过程块（思考、探索簇、动作行、异常行）沿安静的 `1px border-hairline` 导轨组织，零外框卡片、零彩色左竖条、零额外阴影。
    - 思考块：进行中自动展开限高（`max-h-24`）自动贴底的实时思考预览（加密思考仅保留单行占位）；思考结束后自动收成单行 `已思考 …`，支持点击展开全文，尊重用户手动切换。
    - 探索簇：活跃时展开明细，离场后自动收缩为单行语义摘要（如 `已查阅 3 个文件、1 个目录`），点击原位展开完整清单与吸收的思考条目；尊重手动切换。
    - 变更与终端里程碑：复用 `ToolRow`，`file_edit` 显示中性灰 `+N -M` 变更数；`terminal_exec` 运行中（非审批挂起）自动展开实时输出、退出码 0 且推进到下一块后自动收起输出保留单行里程碑、报错（`status === "error"`）保持展开；始终尊重用户手动展开/收起；待决审批卡延续 T-051 冻结计时、去重挂起态与聚焦 `拒绝` 规则。
    - 超长前序折叠项：沿用 `ROW_BUTTON_CLASS` 单行轻量按钮 + `Collapse` 原位展开，手动展开后持续保持可见。
  - **终态全步展开与克制视图切换（`src/features/chat/StepTimeline.tsx`、`src/features/chat/StepGroup.tsx`、`src/features/chat/StepTimelineRows.tsx`、`src/features/chat/step-projection.ts`）**：
    - 生命周期自动分流：运行中（`streaming`）默认渲染过程叙事流（`process`）；大循环结束（`completed` / `failed` / `cancelled` / `max_steps_exceeded`）默认渲染按步回溯视图（`steps`），确保实时收口与 SQLite 历史加载同构。
    - 终态按步视图展开即全步展开：`computeStepAutoOpen` 在非 `streaming` 终态对全部步骤返回 `true`，点开外层汇总条即同时展开 `第 1 步..第 N 步`（步内单条工具/推理详情仍保持按需点开）；流中手动切至按步视图时保留既有 T-041 逐步收起策略。
    - 克制视图切换按钮：仅在外层展开时，于顶部汇总行右侧渲染极简无框文字按钮（`按步` / `过程`，`12px` 线性图标、`text-meta text-fg-secondary hover:bg-fill-hover hover:text-fg`）；外层收折时完全隐藏，不改变收折态视觉；审批挂起时允许切至按步视图核查模型与指标，且不夺走审批卡默认焦点。手动切换作用域绑定当前生命周期（`running` vs 终态），大循环结束时自然落回终态按步视图。
  - **规范与文档同步**：更新 `docs/design/patterns.md` 第 4 节、[ADR-0017](../architecture/adr/0017-step-aggregated-turn-timeline.md) 与 [ADR-0019](../architecture/adr/0019-live-model-progress-and-structured-step-metrics-ui.md)。
- 不做：
  - 修改任何 Rust 后端代码、IPC DTO、黄金夹具或 SQLite Schema。
  - 修改 `src/styles.css` 语义 Token、新增颜色变量或引入 `design-waiver`。

## 行为规格
- 给定回合处于 `streaming`，当渲染 `StepTimeline` 时，那么默认进入过程叙事流（`data-timeline-view="process"`），顶部保留实时状态/总耗时/累计平滑 Token 汇总条与右侧极简 `按步` 切换按钮，正文区域不渲染 `第 K 步` 步头与单步指标带。
- 给定运行中步骤处于思考态（收到 `thinking_delta` 且尚无正文或工具），那么过程流自动展开限高实时思考预览区；当后续收到 `text_delta` 或 `tool_call_started` 时，该思考块自动收折为单行 `已思考` 摘要（尊重用户手动展开/收起）。
- 给定运行中跨两步连续出现 `file_list` 与多个 `file_read`（中间可含无正文已完成思考），当后续出现正文或 `file_edit`/`terminal_exec` 时，那么这些连续只读调用自动合并收缩为一条 `已查阅 …` 摘要行，点击可原位展开查看每个只读调用与思考条目；若仅有 1 条只读调用且无吸收思考，则直接渲染单行工具不额外套组；若只读调用报错、中止或带有审批卡，则独立露出绝不并入探索簇。
- 给定运行中 `file_edit` 与 `terminal_exec`，那么 `file_edit` 始终保留单行里程碑并附中性灰 `+N -M` 变更数；`terminal_exec` 运行中（非审批挂起）自动展开实时输出，退出码 0 且推进到后续块后自动收起输出详情仅留单行里程碑，报错工具自动保持详情展开（均尊重用户手动切换）；审批挂起期间严格暂收自动展开并聚焦审批卡 `拒绝`。
- 给定运行中过程流累积 `>= 10` 个语义块（至少 4 个可折叠前序块位于末尾 6 块之前），那么前序已完结块自动折叠为单行 `更早过程 · …` 摘要，点击原位展开且后续推进不强行收回；含运行中或未决审批卡的块绝不被折叠。
- 给定回合处于终态（`completed` / `failed` / `cancelled` / `max_steps_exceeded`），那么默认进入按步回溯视图（`data-timeline-view="steps"`）；`completed` 外层默认收折且不显示视图切换按钮，异常终态外层默认展开；外层展开后所有 `第 1 步..第 N 步` 均默认展开，而每步内的工具原始详情与推理详情仍默认收起，单步步头仍可手动收起。
- 给定回合运行中用户点击 `按步` 切到按步视图检查实时指标后，当回合收口至终态时，自动落回终态按步视图且正常完成态遵守外层收折/手动优先规则；终态展开外层后可点击 `过程` 切到过程流视图查看（收尾正文同样不重复渲染）。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 新增 `process-projection.test.ts` 覆盖语义拍平、跨步探索聚类/单条直出/报错与中止及审批拆出、思考吸收、变更统计与超长前序折叠边界；`trace-steps.test.ts` 覆盖思考瞬态计时与剥离；`StepTimeline.test.tsx` 覆盖双视图全行为、手动优先、审批挂起允许切换且不夺焦点、外层收折隐藏切换与终态全步展开；`layering.test.ts` 保持零循环依赖与文件体量达标 | `bun run test -- src/features/chat src/test/layering.test.ts src/app/App.test.tsx` |
| A2 | 亮/暗双模式截图核验：由 `e2e/step-timeline.spec.ts` 与 `e2e/approval-workspace.spec.ts` 产出过程流（含探索收缩、编辑/终端、超长折叠）、视图切换、审批挂起与终态全步展开的亮/暗 PNG 并逐图核对 [anti-patterns.md](../design/anti-patterns.md) 第 2 节；样式只用 [tokens.md](../design/tokens.md) 语义类，`design-guard` 零未豁免报错、零 `design-waiver` | `bun run test:e2e -- e2e/step-timeline.spec.ts e2e/approval-workspace.spec.ts && bun run lint` |
| A3 | 全工作区门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点
- 纯前端投影与展示演进，零 Rust/IPC/SQLite 改动，零新样式 Token，风险等级 `medium`。
- 模块保持严格单向依赖 DAG：`step-format` / `step-reducer` / `tool-presenters` → `step-projection` / `process-projection` → `StepTimelineRows` → `StepGroup` / `ProcessStream` → `StepTimeline`，每个生产文件控制在 650 有效行以内。
- 异常终态（`failed` / `cancelled` / `max_steps_exceeded`）与正常完成统一归入终态按步回溯视图（异常终态外层默认展开、全部步展开），既满足故障排查对模型/停止原因/报错步的定位需求，又确保实时收口与 SQLite 历史重载 100% 同构；需要看过程叙事时可一键切回 `过程`。

## 待澄清
（无；4 项设计取舍已于 2026-12-07 确认。）
