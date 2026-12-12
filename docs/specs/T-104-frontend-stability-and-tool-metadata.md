---
status: doing
updated: 2026-12-12
task: T-104
---

# T-104 前端稳定性修复、过期残留清理与工具元数据收敛

## 目标
修复前端终端视口假节流与 `normalizeIpcError` 吞原文缺陷，清理历史死代码与轻度分层错位，收敛内置工具元数据与图标单一真相源，并消除时间轴与工作区选择器的 render 期同步 `setState`，在不改变既有视觉与交互语义的前提下提升前端稳定性与可维护性。

## 范围
- 做：
  1. 修复 `src/features/terminal/XtermViewport.tsx` 假节流为 leading + trailing 节流（`RESIZE_THROTTLE_MS = 80`），`callbacksRef` 切至 `useLayoutEffect`，解除 `viewportRect` 变化导致的 `ResizeObserver` 卸载重建，并补齐虚拟时钟节流回归单测（遵循 H-059）。
  2. 新增 `src/services/ipc-error.ts` 收敛 `IPC_ERROR_CODES`、`isIpcError`、`normalizeIpcError`、`previewRuntimeUnavailableError`；修复 `normalizeIpcError` 保留未知 `code` 或无 `code` 错误对象的原始 `message` 与布尔 `retryable`；消除 `services/terminal.ts` 对 `services/chat.ts` 的跨文件耦合；将 `services/chat.ts` 中的 Provider/安全策略/终端 Shell 配置 IPC 拆入 `src/services/settings.ts`；同步更新 G-09 双端契约扫描指向 `src/services/ipc-error.ts` 与新模块。
  3. 清理历史死代码与分层错位：移除 `src/features/chat/timeline/terminal-output.ts` 与 `InlineTerminalDetail` 的单 PTY 化过期类型与 `stderr` 死分支；移除 `presentTool` 旧 `string | null` 重载并修正 `StepTimelineRows.tsx` 过时 `terminal_exec` 注释；将 `parseStructuredDiffPayload` / `StructuredDiffHunk` 从 `src/lib/line-diff.ts` 迁入 `src/shared/structured-diff.ts`；将 `Ctrl/Cmd+J` 快捷键判定收敛至 `src/shared/workbench-shortcuts.ts`；更新 `src/app/App.tsx` 中 `RightPanePreviewContent` 过时注释（因 E2E 仍在使用 `?rightPanePreview=`）。
  4. 收敛内置工具元数据单一真相源：在 `src/shared/builtin-tools.ts` 使用 `Record<BuiltinToolName, BuiltinToolMeta>` 穷举定义 7 项内置工具的分类、中文标签与审批标题，在 `src/shared/builtin-tool-icons.ts` 与 `src/shared/builtin-tool-icon.tsx` 统一图标映射（统一 `write` 为 `FilePlus2`、`edit` 为 `FilePen`），重构 `SecurityPolicySection`、`ApprovalCard`、`tool-presenters`、`process-projection` 复用同一注册表。
  5. 消除 `ProcessThinkingRow`、`ExpandableRow` 与 `WorkspacePicker` 的 render 期同步 `setState`，改为纯派生 / React `key` 重置模式，保持原有展开、收起、审批暂收与浮层收敛交互 100% 等价。
- 不做：
  - 不改动任何 Rust 代码、IPC 协议、SQLite Schema、`harness/` 或 `src/styles.css`。
  - 不新增功能或改变视觉规范与交互设计（除修正 `write` 图标在审批卡/时间轴与设置页间的漂移外）。

## 行为规格
1. **终端视口节流与观察器生命周期**：
   - 给定已激活且容器尺寸非零的 `XtermViewport`，当尺寸首次变化时立即同步一次 `onResize`（leading）；
   - 当 80ms 节流窗口内连续触发多次 resize（如每 20ms 变化）时，不重置计时器，而是在 80ms 到期时以最新 `cols/rows` 同步一次，拖拽结束后补齐尾缘最终对齐（trailing）；
   - 当仅 `viewportRect` 宽高变化时，复用既有 `ResizeObserver` 实例而不卸载重建，且不打断当前节流周期；
   - 当组件卸载或 `active` 转为 `false` 时，清理待触发的尾缘定时器与动画帧，后续推进时间不再调用 `onResize`。
2. **IPC 错误规范化与服务拆分**：
   - 给定未知 `code` 但带非空字符串 `message` 的对象（如 `{ code: "RATE_LIMITED", message: "请求过频", retryable: true }`）或仅含 `message` 的普通错误对象，当调用 `normalizeIpcError` 时，保留原 `message` 与布尔 `retryable`（缺省为 `false`），并将未知 `code` 回落为 `"INTERNAL_ERROR"`；
   - 给定已知 8 项 `IpcErrorCode` 的完整 `IpcError`，`isIpcError` 返回 `true` 且 `normalizeIpcError` 原样透传；
   - 给定 `null`、空对象或空 `message` 对象，回落为 `"发生未知错误"`。
3. **单 PTY 输出与结构化 Diff/快捷键分层**：
   - `parseTerminalOutput` 与 `terminalStatusLabel` 仅保留 `exit` 与 `timeout` 两类状态与合并流 `stdout`，无 `signal`/`unknown`/`stderr` 死分支；
   - `src/lib/line-diff.ts` 仅承载纯 LCS 行/行内 Diff 算法，后端 `displayText` 结构化 Diff 解析归属 `src/shared/structured-diff.ts`；
   - `XtermViewport` 与 `useRightPane` 共用 `src/shared/workbench-shortcuts.ts` 的 `Ctrl/Cmd+J` 快捷键判定。
4. **内置工具元数据单一真相源**：
   - `BUILTIN_TOOL_META` 与 `BUILTIN_TOOL_ICONS` 以 `Record<BuiltinToolName, ...>` 编译期穷举 7 项内置工具；
   - `write` 在设置页、审批卡与时间轴统一使用 `FilePlus2`，`edit` 统一使用 `FilePen`，未知工具兜底 `Wrench`；
   - `process-projection.ts` 按 `getBuiltinToolCategory` 判定探索与变更工具，不再维护局部硬编码集合。
5. **无 render 期同步 `setState`**：
   - `ProcessThinkingRow`、`ExpandableRow` 与 `WorkspacePicker` 在渲染函数体内零 `setState` 调用，且全部既有展开/收起、审批挂起暂收与获批恢复、运行中禁用/切设置页关闭工作区浮层且恢复后不自动弹开的交互保持一致。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `XtermViewport` 节流（leading + trailing）、不重建 `ResizeObserver` 与卸载清理虚拟时钟回归通过 | `bunx vitest run src/features/terminal/XtermViewport.test.tsx src/features/terminal/TerminalPane.test.tsx` |
| A2 | `ipc-error` 未知错误码保原文单测、服务拆分与 G-09 双端契约扫描通过 | `bunx vitest run src/services/ipc-error.test.ts src/services/chat.test.ts src/services/terminal.test.ts src/test/ipc-golden-contract.test.ts` |
| A3 | 死代码清理、分层与内置工具元数据单测全绿 | `bunx vitest run src/shared/builtin-tools.test.ts src/shared/structured-diff.test.ts src/shared/workbench-shortcuts.test.ts src/lib/line-diff.test.ts src/features/chat/tool-presenters.test.tsx src/features/chat/process-projection.test.ts src/features/chat/ApprovalCard.test.tsx src/features/settings/SettingsView.security.test.tsx` |
| A4 | 消除 render 期 `setState` 后时间轴与工作区选择器全量交互单测通过 | `bunx vitest run src/features/chat/StepTimeline.test.tsx src/features/chat/StepTimeline.folding.test.tsx src/features/chat/StepTimeline.process.test.tsx src/features/chat/StepTimeline.live-clock.test.tsx src/features/chat/ChatWorkspace.test.tsx src/app/App.workbench.test.tsx` |
| A5 | 静态卫生（零死导出/死重导出）、ESLint 分层与完整门禁及定向冒烟 E2E 全绿 | `python harness/bin/hx.py gate` 与 `bunx playwright test e2e/smoke.spec.ts` |

## 设计要点
- `src/services/ipc-error.ts` 集中管理错误码集合与规范化逻辑，`src/services/chat.ts` 保留 `normalizeIpcError` 重导出保持 18 处生产调用方零破坏，同时将 15 个设置/Provider/安全策略/终端 Shell 配置命令迁至 `src/services/settings.ts` 并由 `use-runtime-settings.ts` 直接导入，严格满足 H-045 零死导出/零死重导出。
- `src/shared/builtin-tools.ts` 保持零 React/DOM 依赖供纯投影逻辑使用；图标映射拆分至 `src/shared/builtin-tool-icons.ts`（纯 `.ts`），React 渲染组件独立于 `src/shared/builtin-tool-icon.tsx`（满足 `react-refresh/only-export-components`）。
- `ProcessThinkingRow` 与 `ExpandableRow` 使用不可变手动覆写状态与纯派生消除 render 期 `setState`；`ToolRow` 在按步视图用挂载初始态 `mountedWhileRunning` 纯派生运行结束后的展开保持；`WorkspacePicker` 通过 `key={suppressed ? "suppressed" : "active"}` 在禁用/离页边界干净重置浮层状态，全面兼容 React 19 `react-hooks` 严格规则。

## 待澄清
无。
