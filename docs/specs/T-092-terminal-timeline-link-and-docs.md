---
status: done
updated: 2026-12-11
task: T-092
---

# T-092 时间轴终端块双向联动、文档同步与收尾

## 目标
打通对话步骤时间轴终端块与右侧内置终端面板的双向联动与运行态契约解析，完成产品、设计与架构文档同步，将 [ADR-0026](../architecture/adr/0026-three-column-workbench-and-pty-terminal.md) 转为 `accepted` 并归档三栏工作台与真 PTY 内置终端执行计划与规格索引。

## 范围
- 做：
  - 扩展 `src/features/chat/timeline/terminal-output.ts`：新增 `{ kind: "running"; terminalId: string }` 状态解析 `running: terminal_id=<id>` 文本头与脱敏屏幕纯文本，返回中性状态标签「正在终端中运行」。
  - 扩展 `src/types/ui-chat.ts`、`src/features/chat/timeline/step-reducer.ts` 与 `src/app/hooks/use-chat-stream-runner.ts`：实时消费 `tool_terminal_bound` 绑定 `TimelineToolCall.terminalId`（贯穿 `tool_output_delta` / `tool_call_finished` 并于 `stripLiveOutput` 剥离以守住 `G-03`）。
  - 升级 `src/features/chat/timeline/tool-details.tsx` 的 `TerminalLiveOutput` 改用 `useLayoutEffect` 同步贴底（用户手动上翻后暂不抢滚，滚回底部恢复），并提供克制的「在终端中查看 / 接管终端」按钮。
  - 更新 `src/features/chat/timeline/tool-presenters.tsx` 与 `StepTimelineRows.tsx`：接入窄端口 `TimelineTerminalLink`（`chat`/`terminal`/`right-pane` 保持零互导）；为 `terminal_exec`（含 `running: terminal_id=...` 历史回放与实时 `tool_terminal_bound`）以及 `terminal_list`/`terminal_read`/`terminal_read_user`/`terminal_interrupt` 提供中文语义展示；存在待输入态（`awaitingInput`）时展示克制琥珀色轻提示与「接管终端」入口，后台保活运行态展示中性运行横幅与「在终端中查看」入口，与展开区按钮严格互斥（每行最多 1 个跳转按钮）。
  - 在 `src/app/hooks/use-right-pane.ts`、`use-terminal-sessions.ts`、`use-workbench-controller.ts`、`src/app/App.tsx` 与 `src/features/terminal/{TerminalPane,XtermViewport}.tsx` 打通一键展开右栏（遵守 `< 1080px` 窄屏左栏互斥）、选中目标标签并向 `xterm.js` 下发显式聚焦信号；坚守 [ADR-0026](../architecture/adr/0026-three-column-workbench-and-pty-terminal.md) 已拍板默认值 #3（Agent 启动命令不强行弹开右栏）。
  - 补齐单元测试（`tool-presenters.test.tsx`、`trace-steps.test.ts`）与双模式端到端验收（`e2e/smoke.spec.ts` 覆盖 `running: terminal_id=...`、`tool_terminal_bound`、`awaitingInput` 轻提示与一键展开聚焦）。
  - 同步修订 [vision.md](../product/vision.md)、[patterns.md](../design/patterns.md) 与 [overview.md](../architecture/overview.md)，将 [ADR-0026](../architecture/adr/0026-three-column-workbench-and-pty-terminal.md) 转为 `accepted`，将执行计划移至 [completed/three-column-workbench-and-pty-terminal.md](../exec-plans/completed/three-column-workbench-and-pty-terminal.md)，并将 `T-087`～`T-092` 归档至 [archive-M2-pre.md](archive-M2-pre.md)。
- 不做：
  - 不修改 Rust 后端、IPC 黄金契约或审批策略引擎。
  - 不新增浏览器/预览占位模块或强制自动弹开右栏。

## 验收项
- **A1（运行态头解析与时间轴归并）**：`parseTerminalOutput` 正确解析 `running: terminal_id=<id>` 及其屏幕输出与截断提示并拒绝非法空白 ID；`applyStepEvent` 处理 `tool_terminal_bound` 绑定 `terminalId` 且 `stripLiveOutput` 干净剥离；`TerminalLiveOutput` 通过 `useLayoutEffect` 同步贴底并在手动上翻后暂停抢滚。
- **A2（双向联动与默认值守恒）**：Agent 启动命令时不强行弹开右栏；点击时间轴「在终端中查看」或待输入轻提示「接管终端」可展开右栏、切换至目标终端标签并聚焦 `xterm.js`，`< 1080px` 窄屏自动收折左栏；终端关闭后零死按钮；`chat`/`terminal`/`right-pane` 零互导。
- **A3（文档同步与里程碑收尾）**：`vision.md`、`patterns.md`、`overview.md` 与 `ADR-0026`（`accepted`）同步一致；执行计划归档至 `docs/exec-plans/completed/` 且全仓跨文档链接有效；`T-087`～`T-092` 归档至 `archive-M2-pre.md` 并递增 `docs/specs/README.md` 下一可用编号。
- **A4（门禁与双模式视觉验收）**：`python harness/bin/hx.py gate` 与定向 `bun run test:e2e -- e2e/smoke.spec.ts` 全绿，亮/暗双模式截图验收无溢出、无对比度或视觉回归。

## 风险与边界
- 风险等级：`medium`（触及顶层 `App.tsx`、对话时间轴与终端聚焦联动，不涉 Rust/IPC 契约或安全策略）。
- 架构依据：[ADR-0026](../architecture/adr/0026-three-column-workbench-and-pty-terminal.md) 第 1、4、5 节与 5 项已拍板默认值、[已完成执行计划](../exec-plans/completed/three-column-workbench-and-pty-terminal.md)。

## 待澄清
- 无。
