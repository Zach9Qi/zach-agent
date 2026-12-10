---
status: done
updated: 2026-12-10
task: T-085
---

# T-085 对话侧上下文状态、`/compact` 快捷命令与压缩分界线 UI

## 目标

基于 [T-084](T-084-headless-compaction-orchestration-and-ipc.md) 与 [ADR-0025](../architecture/adr/0025-context-management-and-compaction.md)，在对话工作台落地上下文占用观测、手动触发压缩（`/compact [focus]` 与指标带 Popover）、运行态「正在压缩上下文」反馈与可展开的非破坏性压缩分界线，使用户能够直观查看上下文水位并按需触发或审查压缩摘要。

## 范围

- 做：
  - **输入舱 `/compact [focus]` 快捷命令**：严格匹配 `/compact` 或 `/compact <文本>` 时拦截为手动压缩（不写入用户消息历史）；空会话、流式生成中、压缩中、切工作区或回退中阻断并给内联提示；`skipped` 显示中性提示并清空输入，报错显示红条并保留输入草稿；手动压缩期间主按钮切为停止按钮并与 `Escape` 联动调用 `cancel_run`。
  - **`SessionMetricsBar` 上下文占用微项与 Popover**：当存在 `contextStatus` 且有对话内容时展示「上下文 `XX%`」（达自动压缩阈值或 `compactionRecommended` 切 `text-warning`，触发硬裁剪或 `≥ 95%` 切 `text-danger`）；点击弹出轻浮层展示 `usedTokens / windowTokens`、来源（精确 / 估算）、系统/工具/对话三项拆解条与自动压缩阈值标记，并提供「立即压缩上下文」与可选保留重点输入框。
  - **对话流非破坏性压缩分界线**：按 `createdAtMs` 插入到压缩实际发生的位置（与实时流、历史重载严格同构）；默认收折为左右发丝线与居中单行按钮（压缩前后 Token 与触发方式），点击原位展开查看模型、时间、保留重点、涉及文件清单与结构化摘要正文。
  - **流事件与运行态接入**：在 `use-chat-stream-runner`、`use-chat-sessions`、`use-session-compaction` 与 `workbench-coordinator` 接入 `context_status_updated`、`context_compaction_started`、`context_compacted`、`context_compaction_failed` 四条流事件与 `compact_session` 独占协调；回合结束及切换模型/工作区后静默刷新 `contextStatus`；回退结果自动同步截断后的 `compactions` 与 `contextStatus`。
  - **设计规范同步**：更新 [patterns.md](../design/patterns.md) 第 3、6 节补充压缩分界线与上下文微项规范。
- 不做：
  - 不实现设置页自动压缩开关/阈值与服务商模型窗口覆写 UI（拆入后续独立设置页前端任务）；不修改后端 Rust 代码、IPC 契约或黄金夹具。

## 行为规格

1. **`/compact [focus]` 解析与边界**：
   - 给定输入为 `/compact` 或 `/compact 保留 schema 变更`，当按下回车或点击发送时，那么拦截并调用 `compact_session({ sessionId, focus })`，不调用 `send_message`；输入 `/compacts` 或 `说明 /compact` 时按普通消息发送。
   - 给定空会话（无历史消息）输入 `/compact`，当提交时，那么不调用 IPC 并在输入舱上方给出中性提示。
   - 给定 `compact_session` 返回 `status: "skipped"`，那么展示中性提示并清空输入框；返回 `IpcError` 时展示错误条并保留输入草稿；手动压缩进行中按停止按钮或 `Escape` 调用 `cancel_run({ sessionId })`。
2. **上下文占用微项与 Popover**：
   - 给定会话已加载或流中收到 `context_status_updated`，当存在对话内容时，那么 `SessionMetricsBar` 展示上下文占用百分比，点击弹出浮层呈现总用量、来源、三项拆解与阈值标记，并允许空闲时填写可选保留重点发起压缩；运行中或压缩中禁用压缩按钮并支持停止压缩。
   - 给定回合 `run_finished` 完成，那么静默刷新会话 `contextStatus` 以包含刚落盘的本轮回复，不闪烁加载态也不覆盖当前转录。
3. **流内压缩与分界线展示**：
   - 给定流中收到 `context_compaction_started`，那么当前回复运行态阶段文案切为「正在压缩上下文…」或「上下文超窗，正在应急压缩…」；收到 `context_compacted` 后立即原位插入可展开压缩分界线；收到 `context_compaction_failed` 后清除压缩中状态并展示单处警告提示。
   - 给定会话包含一条或多条 `SessionCompactionDto`，当点击某条分界线时，那么原位展开展示摘要正文、触发方式、保留重点（如有）与已读/已修改文件列表，且不影响上下历史消息的完整浏览与回退。
4. **互斥协调与回退一致**：
   - 给定会话正在手动压缩，那么禁止发送消息、回退、切换工作区与删除会话；回退完成后自动采用后端返回的最新 `compactions` 与 `contextStatus`。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 纯逻辑单测（`/compact` 解析、focus 校验、占用/水位/分项计算、消息与压缩记录按时间交错合并与去重）全绿 | `bun run test -- src/features/chat/compaction-helpers.test.ts` |
| A2 | 组件与顶层接线单测（`SessionMetricsBar` 上下文 Popover、`CompactionDivider` 展开/收起、`/compact` 拦截与取消、4 条流事件状态投影）全绿 | `bun run test -- src/features/chat/ChatWorkspace.compaction.test.tsx src/app/App.compaction.test.tsx` |
| A3 | 样式只用 `docs/design/tokens.md` 语义类，`design-guard` 零未豁免报错，类型检查与门禁全绿 | `python harness/bin/hx.py gate` |
| A4 | 亮/暗双模式核对 `docs/design/anti-patterns.md` 第 2 节（内置浏览器实测压缩分界线、上下文 Popover 与压缩态布局） | 内置浏览器亮/暗双模式核查 |

## 设计要点

- 依据 [ADR-0025](../architecture/adr/0025-context-management-and-compaction.md) 第 5 节复用既有 `compact_session`、`cancel_run`、`get_session_detail` 与 4 条 `ChatStreamEvent`，零后端改动。
- 压缩分界线采用纯前端方案：按 `createdAtMs` 交错排入对话流（流式未落盘消息时间戳视作 `+Infinity`），保证实时流与历史重载同构且手动 `/compact` 结果直接出现在当前视口底部。
- 独立抽取 `src/app/hooks/use-session-compaction.ts` 与 `src/features/chat/compaction/{compaction-helpers.ts,CompactionDivider.tsx,ContextStatusPopover.tsx}`，严守 `harness/bin/lib/arch.py` 单文件行数与组件 `useState`/`props` 上限。

## 待澄清

- 无（已于 2026-12-10 与人类确认拆分为对话侧与设置侧两个前端任务及全部交互语义与边界）。
