---
status: doing
updated: 2026-12-07
task: T-049
---

# T-049 拆分前端 types/chat.ts、时间轴与步骤模块、抽离浮层关闭 Hook 并清理渲染期状态补丁

## 目标

在保持全部前端交互、IPC 黄金契约与亮/暗视觉表现零回归的前提下，将前端 `src/types/chat.ts` 拆分为纯 IPC DTO 与前端 UI/导航类型，抽离 `step-format.ts` 彻底消除 `trace-steps.ts` ↔ `tool-presenters.tsx` 循环依赖并落地前端零循环依赖与类型分层结构测试（`G-02`、`G-03`），将超限的 `trace-steps.ts` 与 `StepTimeline.tsx` 拆分为高内聚子模块，抽离共享轻浮层关闭 Hook `use-dismissible-layer.ts`，并清理不必要的渲染期状态补丁。

## 范围

- 做：
  - 拆分 `src/types/chat.ts`（删除原混装文件，按“首个正式版本前不做兼容”原则直接迁移全仓 `src/` 与 `e2e/` 导入）：
    - 纯后端 IPC DTO（零 UI/导航/React 依赖）：`src/types/ipc-common.ts`（`Platform`、`IpcErrorCode`、`IpcError`、`ApprovalRiskLevel`、`ApprovalDecision`）、`src/types/ipc-provider.ts`（连接 Profile / 运行时状态 / 推理强度 / 步数上限）、`src/types/ipc-policy.ts`（持久化安全策略与自定义规则）、`src/types/ipc-chat.ts`（会话 / Trace / 工具输出 / Token 用量 / `ChatStreamEvent` / `ChatStreamEnvelope`）；
    - 前端视图与导航类型：`src/types/ui-chat.ts`（`LiveOutput`、`TimelineToolCall`、`TimelineStep`、`ChatMessageStatus`、`ChatMessage`、`ApprovalCardStatus`、`ApprovalCardItem`）与 `src/types/ui-navigation.ts`（`WorkbenchView`、`SettingsTabId`）；
    - 落地 `G-03` 边界约束：在 `eslint.config.js` 的 `boundaries/elements` 中区分 `types-ipc`（`src/types/ipc-*.ts`）与 `types-ui`（`src/types/ui-*.ts`），禁止 `types-ipc` 引用 `types-ui` 或 UI 框架包（`react`/`react-*`/`lucide-react`），禁止 `services` 与 `lib` 引用 `types-ui`，并在 `src/test/layering.test.ts` 补充对应正反样例测试。
  - 抽离 `src/features/chat/step-format.ts` 并拆分 `src/features/chat/trace-steps.ts`（995 行）：
    - `src/features/chat/step-format.ts`：沉淀 `ABORTED_TOOL_TEXT`、`LiveTimingTarget`、`DirectionalTokens`、耗时/秒表、Token 缩写与聚合、速率计算、步头/摘要格式化与工具目标/入参/出参格式化，零依赖 `tool-presenters.tsx`；
    - `src/features/chat/step-reducer.ts`：沉淀 `LIVE_OUTPUT_MAX_CODE_UNITS`、`liveStepId`、`applyStepEvent`（拆出审批挂起/恢复辅助函数控制单函数体量）、`stripLiveOutput`、`joinStepTexts`、`closeRunningSteps`、`mergeTerminalSteps`；
    - `src/features/chat/step-projection.ts`：沉淀 `isStepWaitingForFirstToken`、`describeRunningAction`（单向依赖 `tool-presenters.tsx`）、`resolveStreamingPhase`、`TurnPresentation`、`resolveTurnPresentation`、`approvalCardKey`、`isPendingApproval`、`assignApprovalsToSteps`、`TimelineRow`、`buildStepRows`、`buildTimelineRows`；
    - `src/features/chat/tool-presenters.tsx` 改由 `./step-format` 导入所需常量与纯格式化函数，切断与 `trace-steps.ts` 的双向循环；`src/features/chat/trace-steps.ts` 收缩为薄重导出门面，生产子模块直接引用底层原子模块构成无环 DAG。
  - 落地 `G-02` 前端静态运行时循环依赖检测：在 `src/test/layering.test.ts` 使用项目既有 `typescript` AST 扫描 `src/` 生产源码静态运行时 `import`/`export ... from`（忽略纯 `import type`/`export type` 与全 `type` 具名导入导出），以 DFS 判环并输出完整环路径 `A -> B -> A`，附正反样例自检（直接互引、三节点含重导出环、纯 `import type` 互引不误报、菱形无环 DAG 不误报）并断言真仓零环。
  - 拆分 `src/features/chat/StepTimeline.tsx`（1018 行）为高内聚子模块并保持 `StepTimeline` 对外导出不变：
    - `src/features/chat/step-timeline-metrics.tsx`：`ROW_BUTTON_CLASS`、`MICRO_GROUP_CLASS`、`BreathingDot`、`HairlineDivider`、`TokenMicroGroup`、`Metric`、`UsageDetail`；
    - `src/features/chat/StepTimelineRows.tsx`：`ExpandableRow`（内部）、`ReasoningRow`、`ModelRow`、`ToolRow`、`AbnormalRow`；
    - `src/features/chat/StepGroup.tsx`：`StepGroup` 与 `StepGroupProps`（含步内自动展开策略）；
    - `src/features/chat/StepTimeline.tsx`：顶层汇总条、时钟编排与步骤列表壳组件。
  - 抽离共享轻浮层关闭 Hook `src/lib/ui/use-dismissible-layer.ts`：
    - 统一外部 `pointerdown`（支持多元素 ref 列表，兼容 Portal 弹层；所有 ref 未挂载时不误关）与 `Escape`（默认捕获阶段拦截，已 `defaultPrevented` 或 `isComposing` 时跳过）关闭逻辑，向回调透传关闭原因 `"outside" | "escape"`，内部以 ref 持有最新回调与引用列表避免重渲染重绑监听；
    - 复用于 `src/lib/ui/select.tsx`、`src/features/chat/ModelSwitcher.tsx` 与 `src/features/chat/WorkspacePicker.tsx`，补充独立单元测试 `src/lib/ui/use-dismissible-layer.test.tsx`。
  - 清理不必要渲染期状态补丁：
    - `src/features/chat/WorkspacePicker.tsx` 与 `src/lib/ui/select.tsx`：移除多余的 `prevDisabled` 镜像状态，改为仅在 `disabled && open` 实际冲突时收起（避免关闭状态下每次 `disabled` 切换都触发多余同步重渲染），保持禁用态收起与恢复禁用不自动重弹语义；
    - `src/features/chat/StepTimelineRows.tsx`（原 `ExpandableRow`）：将耦合的双布尔状态（`open` + `hasAutoExpanded`）收敛为单一 3 态有限状态机（`"idle" | "open" | "closed"`），修复用户在 `autoExpand` 首次变真前手动操作后被覆盖的边界问题，并保持运行中终端自动展开一次、用户手动收起不抢夺、结束后不自动收起语义；
    - `src/features/settings/SettingsView.tsx`（`ExecutionStepsGroup`）：将 `syncedSource` + 渲染期三连 `setState` 替换为按 `sourceKey` 作用域派生的草稿态（`draft`），彻底消除该组件渲染期 `setState`。
  - 在 `src/test/layering.test.ts` 补充本任务目标生产文件的定向体量核验测试（有效行数 ≤ 650 行，附超限负向样例自检）。
- 不做：
  - 不改动 Rust 后端代码、SQLite Schema v4 或 IPC 黄金夹具 `src/test/fixtures/session-ipc-golden.json`。
  - 不拆分 `src/app/App.tsx`、`ProviderProfilesSection.tsx`、`SecurityPolicySection.tsx` 与 `SettingsView.tsx` 主体（属 `T-050`）。
  - 不改动 `harness/` 门禁脚本与规则（`G-04`/`G-05`/`G-06`/`G-10`/`G-12` 按 [mechanical-guards.md](../quality/mechanical-guards.md) 第五节走独立 harness PR）。
  - 不削弱或删减任何既有前端单测、契约测试或 E2E 断言。

## 行为规格

- 给定 `src/types/ipc-*.ts` 与 `src/types/ui-*.ts` 拆分完成且 `eslint.config.js` 生效，当 `types-ipc` 导入 `types-ui` 或 `react`，或 `services` / `lib` 导入 `types-ui` 时，ESLint 分层规则必须报错并给出修复指引；当 `services` 导入 `types-ipc` 或 `types-ui` 导入 `types-ipc` 时零报错。
- 给定前端静态运行时导入判环检查（`G-02`），当构造两节点直接互引或三节点含重导出环时必须报出完整环路径；当模块仅通过 `import type` / 全 `type` 具名导入互引或构成菱形 DAG 时不得误报；当扫描真仓 `src/` 生产源码时必须零环。
- 给定 `StepTimeline`、`trace-steps`、`tool-presenters` 拆分后的全部模块，当运行现有单测、黄金 IPC 契约测试与流式/历史时间轴用例时，全部事件归并、耗时/速率/Token 统计、审批归位、展开折叠与流中终端自动展开行为与重构前完全一致；特别地，用户在 `autoExpand` 未激活前手动展开再收起某行，后续 `autoExpand` 变为 `true` 时不得覆盖用户选择。
- 给定挂载 `useDismissibleLayer` 的弹层（含 `Select` Portal 双 ref、`ModelSwitcher`、`WorkspacePicker`），当在浮层外按下指针时以 `"outside"` 触发关闭，在浮层内任一 ref 内按下指针时不关闭，按下 `Escape` 时按配置在捕获阶段阻止默认行为与冒泡并以 `"escape"` 触发关闭（已 `defaultPrevented` 或 IME `isComposing` 时不误关），`open === false` 时零全局监听器残留。
- 给定 `WorkspacePicker`、`Select` 与 `ExecutionStepsGroup`，当 `disabled` 在关闭态反复切换时不触发多余镜像态重置、在展开态切入 `disabled` 时同步收起且解除禁用后不意外重弹；当 `ExecutionStepsGroup` 收到上游 `runtimeStatus.maxSteps` 更新时自动派生最新值且用户编辑/保存/失败回滚行为与重构前完全一致。
- 给定既有亮/暗双模式 E2E 视觉与布局测试，所有样式仍仅使用 `docs/design/tokens.md` 语义类，`design-guard` 零未豁免报错，亮/暗模式布局与交互零回归。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 前端类型检查、ESLint（含 `design-guard` 与 `G-03` 类型分层规则）零警告零错误 | `bun run lint; bun run typecheck` |
| A2 | 分层结构测试（含 `G-02` 零环正反样例与真仓断言、`G-03` `types-ipc`/`types-ui` 正反样例与本任务定向体量核验）、黄金 IPC 契约测试、`useDismissibleLayer` 与全量前端单元测试零断言删减全绿 | `bun run test` |
| A3 | Playwright 端到端测试（含时间轴、审批工作区、设置与亮/暗双模式布局不变量）全绿 | `bun run test:e2e` |
| A4 | 全量本地门禁通过 | `python harness/bin/hx.py gate` |

## 设计要点

- 架构依据：[ADR-0020](../architecture/adr/0020-architecture-boundaries-and-primitives-extraction.md) 第 4 节与 [mechanical-guards.md](../quality/mechanical-guards.md) `G-02`、`G-03`、`G-04`、`G-06`、`G-10`。
- **单向模块 DAG**：`types/ipc-*` → `types/ui-*`；在 `features/chat/` 内 `step-format.ts` 与 `step-reducer.ts` 为零同层依赖底层，`tool-presenters.tsx` 单向依赖 `step-format.ts` 与 `tool-details.tsx`，`step-projection.ts` 单向依赖 `step-reducer.ts` 与 `tool-presenters.tsx`，`StepTimeline*` 仅消费上述原子模块，`trace-steps.ts` 作为顶层重导出门面不被任何底层模块反向引用。
- **Fast Refresh 兼容**：拆分 `StepTimeline.tsx` 时，各 `.tsx` 文件只导出 React 组件与常量（不混出普通工具函数），保持 `react-refresh/only-export-components` 零报错。
- **Hook 引用稳定性**：`useDismissibleLayer` 在 `useLayoutEffect` 中将最新 `refs` 与 `onDismiss` 同步到内部 ref，主监听 `useEffect` 仅依赖 `[open, captureEscape]`，避免调用方内联 `[containerRef]` 导致每次重渲染反复解绑/重绑全局事件，同时满足 `eslint-plugin-react-hooks` v7 的 `react-hooks/refs` 规则。
- **Dialog 不强套轻浮层 Hook**：`Dialog` 需要冒泡阶段消费 `Escape`、拖拽防误关遮罩逻辑、`closeDisabled` 与 `Tab` 焦点陷阱，保留其独立实现；`useDismissibleLayer` 专注轻浮层（`Select`、`ModelSwitcher`、`WorkspacePicker`）。

## 待澄清

无。
