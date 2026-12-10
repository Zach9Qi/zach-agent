---
status: done
updated: 2026-12-09
task: T-072
---

# T-072：前端消息时间戳、用户消息复制与回退确认交互 UI

## 目标

基于 [T-071](T-071-rewind-runtime-timestamps-and-ipc.md) 的事件流与回退 IPC，完成对话时间标签展示、用户消息悬停/聚焦复制与回退按钮、统一回退确认弹窗、原文回填与输入框聚焦及前端状态清理，完成设计规范收尾并将 ADR-0023 状态推进为 `accepted`。

## 范围

- **含**：
  - `src/features/chat/message-time.ts`（新建）：本地时区 24 小时制 `yyyy-MM-dd HH:mm:ss` 纯格式化工具。
  - `src/features/chat/UserMessageFooter.tsx`（新建）：用户气泡下方右对齐同行时间 + 复制/回退图标按钮与 1.5s 勾选反馈。
  - `src/features/chat/RewindConfirmDialog.tsx`（新建）：复用 `src/lib/ui/dialog.tsx` 的回退确认弹窗（含影响轮次、文件清单、工作区外/跨工作区提示、无文件提醒、`terminal_exec` 警示、`blockedReason` 阻断提示与默认聚焦「取消」）。
  - `src/features/chat/ChatWorkspace.tsx`：接入 `UserMessageFooter`、助手回复末尾终态左对齐时间、回退入口与回填后输入框聚焦（通过 `focusSignal` 或命令式时机避开 `Dialog` 关闭回焦抢占）。
  - `src/app/hooks/use-chat-sessions.ts` & `src/app/App.tsx`：串联 `previewRewind` / `rewindSession`，清理本会话 `lastTerminal` 终态缓存、递增 `loadSeq`、剪枝过期审批、回填当前会话草稿并聚焦输入框；保留第 1 条回退后的会话与工作区绑定。
  - 对应 Vitest 单测与交互测试（`message-time.test.ts`、`ChatWorkspace.test.tsx` / `App.test.tsx` 等）。
  - 文档收尾：更新 `docs/design/patterns.md` 第 3 节、将 [ADR-0023](../architecture/adr/0023-message-timestamps-and-session-rewind.md) 与 [ADR 索引](../architecture/adr/README.md) 状态更新为 `accepted`，更新 [执行计划](../exec-plans/completed/message-timestamps-and-rewind.md)。
- **不含**：
  - 不改后端 Rust 代码或 SQLite Schema，不改顶层窗口滚动壳层布局。

## 行为规格

1. **消息时间戳展示**：
   - 时间文本统一采用本地时区 24 小时制 `yyyy-MM-dd HH:mm:ss` 与语义样式 `text-meta text-fg-secondary tabular-nums`（遵循 [tokens.md](../design/tokens.md) 与 [anti-patterns.md](../design/anti-patterns.md)，不使用硬编码色值或 `text-fg-tertiary`）。
   - 用户气泡下方右对齐常显发送时间；助手回复最下方左对齐仅在回合进入终态（`completed` / `cancelled` / `max_steps_exceeded` / `failed`）后常显最终时间，`streaming` 生成中不显示，多步 ReAct 仅在最底部显示一次。
2. **用户消息辅助操作行**：
   - 与发送时间在同一右对齐行内渲染「复制」与「回退」图标按钮；按钮常驻布局占位并默认 `opacity-0 pointer-events-none`，仅在悬停或键盘聚焦该用户消息（`group-hover` / `group-focus-within`）时切为 `opacity-100 pointer-events-auto`，杜绝未悬停误点击与右侧时间文字水平跳动。
   - 「复制」：单一图标按钮，复制 `message.content` 原文到剪贴板，沿用代码块策略切换勾选图标 `1.5s`，剪贴板不可用时静默忽略，会话生成中始终可用。
   - 「回退」：单一图标按钮（不设二级菜单），在会话生成中、非桌面预览态或消息尚未落盘锚定权威 ID/时间戳时禁用。
3. **回退确认弹窗、执行与输入框重填**：
   - 点击「回退」先调用 `previewRewind`；若请求失败，在会话内给出可见错误提示且不丢失当前对话。
   - 确认弹窗基于 `Dialog` 封装，默认初始焦点落在「取消」，主危险动作按钮使用危险语义变体（参考 [patterns.md](../design/patterns.md) 第 7 节）：
     - 非最后一条用户消息时，明确标注将同时清除后续 `subsequentUserTurns` 轮对话；
     - 若 `affectedFiles` 非空，逐条展示路径与动作（`恢复原内容` / `删除新建文件` / 超限不可还原说明，工作区外或与当前绑定工作区不同时显式标记）；
     - 若 `affectedFiles` 为空，明确显示「本次回退不涉及文件变更（仅回退对话）」；
     - 若 `hasTerminalExec` 为真，明确提示终端命令产生的文件改动不会被自动回退；
     - 若 `blockedReason` 存在，在弹窗内联显示阻断原因并禁用「确认回退」按钮。
   - 确认执行 `rewindSession` 成功后：先提交后端返回的最新会话消息列表并关闭弹窗（移除原触发回退按钮节点），再在提交后将焦点设置到已回填 `restoredPrompt` 的输入框，避开 `Dialog` 卸载时的 `previousFocusRef` 回焦抢占；同时清理本会话 `lastTerminal` 终态缓存、递增 `loadSeq`、剪枝失效审批。回退第 1 条用户消息时保留当前会话与工作区，消息列表回到空态。

## 验收项

| 项 | 期望 | check |
|---|---|---|
| 时间格式化与用户操作/弹窗交互单测 | 覆盖 24 小时制格式、终态/流式显隐、复制与 1.5s 恢复、禁用条件、弹窗分情况文案（含 `blockedReason` 禁用确认）、取消默认焦点、回填聚焦不遭回焦抢占与 `lastTerminal` 清理 | `bun run typecheck; bun run test -- src/features/chat src/app` |
| UI 规范、对比度与双模式视觉核查 | 引用 [tokens.md](../design/tokens.md) 与 [patterns.md](../design/patterns.md)；`design-guard` 全绿；亮/暗双模式截图/内置浏览器核对时间标签对比度、显隐零跳动及弹窗层级符合 [anti-patterns.md](../design/anti-patterns.md) 第 2 节；既有冒烟回归通过 | `bun run lint; bun run test:e2e -- e2e/smoke.spec.ts` |
| PR 门禁 | 静态检查与前端门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点

- 参考 [ADR-0023](../architecture/adr/0023-message-timestamps-and-session-rewind.md) 第 1、5 节与 [patterns.md](../design/patterns.md) 第 3、7 节。
- **组件与 Hook 体量守卫**：新增子组件（`UserMessageFooter`、`RewindConfirmDialog`）与工具模块（`message-time.ts`）严格控制在 `<= 650` 行、`useState <= 8`、`Props <= 15`；既有 `ChatWorkspace.tsx`（存量 29 props）与 `use-chat-sessions.ts` 不突破 `<= 650` 行预算且不无序膨胀 props；测试只断言语义角色、文本、焦点、禁用态与行为效果，不锁定 Tailwind 类名。

## 待澄清

- 无。
