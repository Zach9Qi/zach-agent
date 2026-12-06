---
status: todo
updated: 2026-12-06
task: T-036
---

# T-036 前端按步聚合时间轴、流内审批归位与流式同构

## 目标
将助手回合改造为按每一步（`step`）聚合展示：流式期间按步实时展开（含步内推理、中间正文、工具调用与实时终端输出），正常完成后自动收折为汇总条并仅在底部铺出纯正文收尾步，异常终态保持展开不隐藏错误与部分输出，并将流内审批卡按 `(runId, stepIndex)` 归步嵌入且在折叠态下穿透可见。

## 背景与现状
- [T-035](T-035-step-text-projection-and-dto.md) 已为 `TraceStepDto` 提供单步 `text` 字段。
- 现状 `src/features/chat/trace-steps.ts` 的 `buildTimelineRows` 将全回合步骤打平，无法按步容器组织；`StepTimeline.tsx` 在运行态默认收折；`ChatWorkspace.tsx` 在 `StepTimeline` 下方依次渲染全部 `ApprovalCard` 和整轮拼接的 `MarkdownContent`。
- `src/app/App.tsx:1020` 直接用 `+` 拼接 `text_delta`，跨块/跨步缺少 `"\n\n"` 分隔符，且 `mergeDetailWithTerminal` 在异常终态切回会话时可能丢弃未落盘的流式步正文。
- 契约见 [ADR-0017](../architecture/adr/0017-step-aggregated-turn-timeline.md) 第 2–4 节与 [patterns.md](../design/patterns.md) 第 4–5 节。

## 范围
- 做：
  - **视图层类型与纯归并逻辑（`src/types/chat.ts`、`src/features/chat/trace-steps.ts`）**：
    - `TimelineStep` 新增可选前端视图字段 `textBlocks?: Record<number, string>`（不进 IPC DTO），在 `stripLiveOutput` 中与 `liveOutput` 一并剥离；
    - `applyStepEvent` 处理 `text_delta` 时按 `(stepIndex, blockIndex)` 累积增量，并按 `blockIndex` 数值升序过滤非空块后用 `"\n\n"` 重算 `step.text`；
    - 新增纯函数：`joinStepTexts`（用 `"\n\n"` 连接非空 `step.text`）、`formatStepHeader`（生成 `第 K 步 · X.Xs · Y tokens`，缺项省略）与 `resolveTurnPresentation`（严格按 ADR-0017 第 2 节判定纯正文收尾步，确保流中、无收尾步与异常终态均不把过程文提前或错误铺底）；
    - 将子行构造重构为按单步作用域输出，消除跨步打平。
  - **按步聚合时间轴组件（`src/features/chat/StepTimeline.tsx`）**：
    - **外层折叠策略**：`running` 默认展开；`completed` 在 `run_finished(completed)` 时自动收折为 `32px` 单行汇总条，历史加载默认收折；**若用户在本轮期间手动切换过总时间轴，尊重用户选择，不在结束时强行抢夺**；`failed` / `cancelled` / `max_steps_exceeded` 默认保持/初始展开；
    - **单步容器**：1px `border-hairline` 外层导轨内按步分组；每步顶部渲染轻量步头（`h-7 rounded-sm hover:bg-fill-hover`、`14px` 旋转 `ChevronRight`、`第 K 步`、单步耗时与 Token、运行中 `6px` `animate-breathe` 点），支持按步折叠/展开。严守 [tokens.md](../design/tokens.md) 与 [anti-patterns.md](../design/anti-patterns.md)（零嵌套卡片框、零彩色左竖条、零渐变、零装饰阴影）；
    - **单步内容与去重**：步内渲染推理行、步内 `MarkdownContent` 正文（**当该步已被底部 `closingText` 渲染时不再重复渲染正文**；单步纯文本问答点开步头后仅见模型/停止原因/Token 详情）、`T-032`/`T-034` 工具调用行、归属本步的 `ApprovalCard`（紧邻匹配 `toolUseId` 工具行下方或步末）与无工具承接的异常/中止行；
    - **按步默认展开与终态收敛**：运行态步默认展开；从 `streaming` 收口至 `completed` 且总步数 `> 1` 时，将未手动切换过的单步收敛为折叠态（含 `failed` 或未决审批卡的步除外），保证实时收尾后点开汇总条与历史加载一致；收口至异常终态时确保未手动关闭的非完成步、含失败/取消工具步及末步保持展开；完成态 1 步默认展开该步；用户手动切换过的单步始终尊重其选择。
  - **工作台组装、审批归位与状态同步（`src/features/chat/ChatWorkspace.tsx`、`src/app/App.tsx`）**：
    - `ChatWorkspace` 使用 `resolveTurnPresentation` 渲染：简单 1 步纯文本问答完成态保留顶部 `已完成 1 步 · ...` 指标条与底部零气泡零边框正文；按 `(runId, stepIndex)` 精确匹配 `step.id === "${runId}:step:${stepIndex}"` 把回合审批卡分发进 `StepTimeline` 对应步骤（仅对非 `/:step:\d+$/` 的合成兜底步允许按 `stepIndex` 回退匹配，严禁跨不同 `runId` 错配）；存在 `pending` / `submitting` 卡时外层与所属步强制穿透展开（清除 `inert`/`aria-hidden`），且**锁定期忽略折叠切换点击、不篡改内部展开态与手动覆盖记忆**，审批结束后恢复正常控制；保留同轮无匹配步兜底与跨轮 `orphanApprovals` 兜底，并维持全局单张最新 `pending` 卡聚焦 `拒绝`；
    - `App.tsx` 的 `handleStreamEvent` 用 `joinStepTexts(runState.steps)` 更新 `message.content`；`mergeDetailWithTerminal` 先按 `step.id` 对齐磁盘与 `SessionTerminalSnapshot.steps`，对无匹配 `id` 的磁盘 `fallback_step`（`id.endsWith(":step")`）按 `stepIndex` 去重（保留磁盘脱敏后的工具与推理字段），补齐磁盘缺失的未落盘 `text`/`thinkingText`/`hasRedactedThinking`/`error` 与尾部未落盘步（不保留已剥离的 `liveOutput`），合并后同步用 `joinStepTexts(mergedSteps)`（空串时回退原 `last.content` / `terminal.content`）更新 `message.content`。
  - **测试与文档收口**：更新并强化 `trace-steps.test.ts`、`StepTimeline.test.tsx`、`ChatWorkspace.test.tsx`、`App.test.tsx`、`e2e/tauri-mock.ts`、`e2e/step-timeline.spec.ts`、`e2e/approval-workspace.spec.ts`（旧断言因行为改变而替换时，保证断言数量只增不减并在注释说明）；合并时将 [ADR-0017](../architecture/adr/0017-step-aggregated-turn-timeline.md) 状态升为 `accepted` 并同步 `docs/architecture/adr/README.md`。
- 不做：
  - 修改任何 Rust 代码、IPC 契约或 `src/features/design-specimen/` 静态样板。
  - M2 子 Agent 嵌套步骤数据结构与渲染。

## 行为规格
- 给定流式多步执行（Step 0 推理+中间正文+`file_read`，Step 1 `terminal_exec` 实时输出，Step 2 最终答复），当各步流事件到达时，那么外层时间轴与当前步默认展开，Step 0 的中间正文、Step 1 的终端实时输出直接可见，且不提前把文本抽到画布底部。
- 给定上述运行收到 `run_finished(completed)` 且用户未手动切换过总时间轴，那么外层时间轴自动收折为 `已完成 3 步 · ...` 单行汇总条，画布底部零气泡零边框铺出 Step 2 正文；当点击展开汇总条后，Step 0/1 保留各自中间正文与工具，Step 2 不再重复渲染已在底部铺出的正文。
- 给定用户在流式期间手动点击收起了总时间轴（或点击展开后未再改动），当 `run_finished(completed)` 到达时，那么外层保持用户选择的折叠状态，不被强行改写。
- 给定只有 1 步且无工具、无推理的简单纯文本问答完成，那么顶部显示单行 `已完成 1 步 · X.Xs · Y tokens`，下方直接铺出干净正文；点开汇总条及步头可见模型与 Token 详情且不重复正文。
- 给定 `run_finished` 为 `failed`、`cancelled` 或 `max_steps_exceeded`，或从历史加载这些终态，那么外层时间轴保持/默认展开，异常步或末步展开显示报错原因、已中止状态与中断前部分正文，不伪装成底部最终正文。
- 给定多块 `text_delta`（`blockIndex: 0` 与 `blockIndex: 1`，或跨步 `stepIndex: 0` 与 `1`），那么 `step.text` 与 `message.content` 均以 `"\n\n"` 拼接，与历史投影 `session_projection.rs` 逐字符一致。
- 给定后台运行中的会话出现（a）`append_messages` 已落盘但 `append_traces` 失败/取消导致磁盘产出 `fallback_step`（`id` 以 `":step"` 结尾），或（b）模型流在 `MessageStop` 前断流/取消导致磁盘仅存无 `Assistant` 消息的残缺 `TraceEntry`，当切回该会话拉取 `get_session_detail` 时，那么 `mergeDetailWithTerminal` 对 `fallback_step` 按 `stepIndex` 去重绝不渲染重复步，补齐未落盘的 `text`/`thinkingText`/`hasRedactedThinking`/`error` 并同步更新 `message.content`，且不保留切离前已剥离的 `liveOutput`。
- 给定某步触发 `approval_requested`，那么该审批卡按精确 `step.id === "${runId}:step:${stepIndex}"` 渲染在对应步骤内部（仅对非 `/:step:\d+$/` 兜底步允许按 `stepIndex` 回退，多 `runId` 同回合绝不跨运行错绑）；即便用户先前手动收折了外层时间轴或该步骤，只要该卡处于 `pending` 或 `submitting`，外层与所属步强制可见且可交互、锁定期点击折叠按钮不篡改内部记忆态，`拒绝` 按钮获得焦点（多卡并存仅最新 `pending` 卡拿焦点，高风险不渲染 `始终允许`）；裁决或中止解除锁定后恢复原折叠控制；无匹配步骤或无匹配 `runId` 时按同轮与 `orphanApprovals` 兜底展示。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `trace-steps.test.ts` 覆盖 `text_delta` 按 `(stepIndex, blockIndex)` 归并、`"\n\n"` 拼接与空块跳过、`stripLiveOutput` 剥离 `textBlocks`、`formatStepHeader`（含缺项省略）、`resolveTurnPresentation`（流中/1步纯文本/多步纯文本收尾/工具收尾/异常终态） | `bun run test -- src/features/chat/trace-steps.test.ts` |
| A2 | `StepTimeline.test.tsx` 与 `ChatWorkspace.test.tsx` 覆盖：流式默认展开、完成后自动收折（含多步 `streaming -> completed` 未手动切换单步收敛为折叠与异常终态保持展开）、手动切换不被 `run_finished` 抢夺、步头按步折叠、收尾正文不重复渲染、1 步简单问答、审批卡按 `(runId, stepIndex)` 精确归步（含多 `runId` 不错绑）、锁定期点击折叠钮不篡改记忆态及穿透聚焦 `拒绝` 与高风险规则、同轮/跨轮审批兜底 | `bun run test -- src/features/chat` |
| A3 | `App.test.tsx` 覆盖跨块/跨步实时 `"\n\n"` 同构、`run_finished` 自动收折与用户覆盖尊重、`mergeDetailWithTerminal` 的 `fallback_step` 去重与补全未落盘 `text`/`thinkingText`/`hasRedactedThinking`/`error` 及同步 `message.content`、`approval_requested` 跨会话与切回焦点安全 | `bun run test -- src/app/App.test.tsx` |
| A4 | E2E（`step-timeline.spec.ts`、`approval-workspace.spec.ts`、`markdown-message.spec.ts`）通过并输出亮/暗双模式 PNG 截图，逐图核对 [anti-patterns.md](../design/anti-patterns.md) 第 2 节（无嵌套卡片、无彩色左竖条、无渐变/阴影、对比度与暗色模式正常）；`design-guard` 零未豁免报错 | `bun run test:e2e && bun run lint` |
| A5 | 全量门禁通过且 `ADR-0017` 升为 `accepted` | `python harness/bin/hx.py gate` |

## 设计要点
- 完整契约见 [ADR-0017](../architecture/adr/0017-step-aggregated-turn-timeline.md) 第 2–4 节与 [patterns.md](../design/patterns.md) 第 4–5 节；实现须严守 [tokens.md](../design/tokens.md) 语义类（不得在组件内自造色值或字号）。
- 涉及审批卡可见性/焦点安全及跨端契约收口，风险等级为 `high`，实现 PR 须调用 `reviewer` 审查。
- 涉及文件：`src/types/chat.ts`、`src/features/chat/{trace-steps.ts,trace-steps.test.ts,StepTimeline.tsx,StepTimeline.test.tsx,ChatWorkspace.tsx,ChatWorkspace.test.tsx}`、`src/app/{App.tsx,App.test.tsx}`、`e2e/{tauri-mock.ts,step-timeline.spec.ts,approval-workspace.spec.ts}`、`docs/architecture/adr/{0017-step-aggregated-turn-timeline.md,README.md}`。预计生产代码 diff 约 550–750 行，含测试总 diff 控制在 1,500 行内。

## 待澄清
（无；人类已于 2026-12-06 确认所有产品与边界取舍。）
