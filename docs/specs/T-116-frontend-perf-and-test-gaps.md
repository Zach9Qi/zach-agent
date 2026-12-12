---
status: done
updated: 2026-12-12
task: T-116
---

# T-116 前端流式渲染与设置页懒挂性能修复、容错兜底、H-064 对比度与测试补盲

## 目标
修复长对话流式增量引发的全历史消息与 Markdown/时间轴无谓重渲染、消除设置页冷启动四 Tab 提前全挂与 `ContextStatusPopover` render 期同步 `setState`、修复 `ModelSwitcher` 思考强度徽章在 `bg-surface-subtle` 下的 `H-064` 对比度缺陷，并补齐应用顶层 `ErrorBoundary`、终端输入过滤跨 chunk 边界、流式 `seq` 去重/乱序防线及多待审批卡默认焦点回归测试。

## 范围
- 做：
  1. **流式全历史重渲染优化**：拆分 `src/features/chat/message/ChatMessageList.tsx` 独立行/回合子组件并引入 `React.memo` 与 `useMemo`（缓存 `approvalsByRunId`、`timelineItems`、`orphanApprovals` 与稳定行 props），为 `src/features/chat/MarkdownContent.tsx`、`src/features/chat/timeline/StepTimeline.tsx`、`src/features/chat/timeline/StepGroup.tsx` 与 `src/features/chat/compaction/CompactionDivider.tsx` 接入 `React.memo` 及稳定常量回退；在 `src/features/chat/ChatWorkspace.tsx` 保持空数组与 `compaction` 切片引用稳定，使流式增量仅重渲染活跃流式消息，已完成历史消息零无谓重渲染；补齐渲染计数回归单测。
  2. **设置页 4 Tab 按需懒挂**：优化 `src/features/settings/SettingsView.tsx`，将 `general` / `providers` / `security` / `about` 4 个 Tab 面板子树改为首次访问或搜索结果命中时才挂载，已挂载后继续以 `hidden` 保活保留未保存草稿；补齐懒挂与草稿保留回归单测。
  3. **修复 2 处前端小债**：
     - 消除 `src/features/chat/compaction/ContextStatusPopover.tsx` render 期同步 `setState`，改为 `key={active ? "active" : "inactive"}` 状态边界重置，并补齐离页自动关闭、返回不自动弹开的回归单测。
     - 修复 `H-064` 对比度：将 `src/features/chat/model-switcher/ModelSwitcher.tsx` 按钮内思考强度徽章从 `bg-accent-soft text-accent` 改为不透明 `bg-accent-tint text-accent`（亮/暗均满足 WCAG AA ≥ 4.5:1），同步更新 `docs/design/patterns.md`。
  4. **前端容错与高价值测试补盲**：
     - 新增符合设计系统 Token 与 `eslint-plugin-boundaries` 分层约束的顶层 `src/app/ErrorBoundary.tsx` 并接入 `src/main.tsx`，补齐 `src/app/ErrorBoundary.test.tsx`。
     - 新增 `src/features/terminal/terminal-input-filter.test.ts`，覆盖终端查询响应序列过滤、普通输入与控制键透传、xterm parser 跨 chunk 查询拦截与 UTF-8 代理对安全分片边界。
     - 在 `src/services/chat.ts` 与 `src/features/chat/state/use-chat-stream-runner.ts` 核查并补齐按 `seq` 单调水位线的重复/倒退乱序流事件丢弃防护与回归单测。
     - 补齐多待审批卡动态追加、焦点回落至前序 `pending` 卡及归步多卡焦点回归单测。
- 不做：
  - 不修改 `harness/**`、`src/test/arch-guard.test.ts`、`src/test/design-guard.test.ts`、`docs/specs/archive-*.md` 或其他并行执行计划文档。
  - 不修改 Rust 后端、IPC 协议、SQLite Schema 或 `src/styles.css`。
  - 不重复实现已在 `T-104` 完成的 `XtermViewport.test.tsx` 或已存在的 `src/services/opener.test.ts`。

## 行为规格
1. **流式渲染隔离**：
   - 给定对话列表包含已完成的历史用户消息、历史助手消息（含 `MarkdownContent` 与 `StepTimeline`）、压缩分界线以及末尾正在流式输出的助手消息；
   - 当向末尾流式消息追加 `text_delta` 或更新其 `steps`（历史消息对象引用不变）时，前置已完成历史用户消息行、历史助手消息行、历史 `MarkdownContent`、历史 `StepTimeline` 与历史 `CompactionDivider` 的渲染次数均不递增，仅末尾活跃流式消息重渲染。
2. **设置页 Tab 懒挂与保活**：
   - 给定冷启动进入 `SettingsView` 默认选中 `general` Tab；
   - 那么初始仅挂载 `general` 面板子树，`providers` / `security` / `about` 面板子树尚未挂载；
   - 当用户点击切换至某 Tab、受控 `activeTab` 切换至该 Tab 或跨分类搜索命中该 Tab 时，对应面板子树立即挂载并可见；
   - 当离开已挂载的 Tab 或在搜索过滤隐藏后再返回时，已挂载面板继续以 `hidden` 保活，未保存草稿完整保留。
3. **`ContextStatusPopover` 无 render 期同步 `setState`**：
   - 给定用户打开上下文占用浮层，当 `active` 转为 `false`（切离对话页）时，浮层立即关闭且组件渲染体零同步 `setState`；当 `active` 重新转为 `true` 返回对话页时，浮层保持关闭不自动弹开，再次点击可正常打开。
4. **`H-064` 思考强度徽章对比度**：
   - 给定 `ModelSwitcher` 在 `bg-surface-subtle` 触发胶囊内展示思考强度徽章，使用不透明 `bg-accent-tint text-accent`（符合 `docs/design/tokens.md` ≥ 4.5:1 对比度矩阵），零 `design-waiver`。
5. **顶层容错与高价值测试防线**：
   - 给定 `ErrorBoundary` 子树在渲染期抛错，捕获错误并展示中文故障标题、`role="alert"` 错误摘要、「尝试恢复」与「重新加载」按钮；点击「尝试恢复」重置错误态并重新渲染子树，点击「重新加载」触发重载回调。
   - 给定同一 `runId` 的流式事件携带重复或倒退的 `seq`（`event.seq <= lastSeq`），前端直接丢弃该过期/重复事件，绝不重复拼接文本、思考或工具输出；严格递增的后续 `seq` 正常归并。
   - 给定当前可见会话先后出现多张待审批卡，仅最新一张 `status === "pending"` 的卡片获得默认焦点「拒绝」；当最新卡转为 `submitting`、获批移除或被拒绝后，焦点自动回落至剩余最新的 `pending` 卡；普通流式增量不抢夺用户手动移出的焦点。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 流式历史零无谓重渲染单测与对话核心单测全绿 | `bunx vitest run src/features/chat/message/ChatMessageList.perf.test.tsx src/features/chat/ChatWorkspace.timeline-approval.test.tsx src/features/chat/ChatWorkspace.compaction.test.tsx src/features/chat/StepTimeline.test.tsx src/features/chat/MarkdownContent.test.tsx` |
| A2 | 设置页 Tab 懒挂与既有设置页单测全绿 | `bunx vitest run src/features/settings/SettingsView.test.tsx src/features/settings/SettingsView.providers.test.tsx src/features/settings/SettingsView.plaza.test.tsx src/features/settings/SettingsView.security.test.tsx` |
| A3 | 顶层 `ErrorBoundary`、终端输入过滤与流式 `seq` 去重/乱序单测全绿 | `bunx vitest run src/app/ErrorBoundary.test.tsx src/features/terminal/terminal-input-filter.test.ts src/features/terminal/terminal-logic.test.ts src/features/chat/state/use-chat-stream-runner.test.tsx src/services/chat.test.ts` |
| A4 | 样式仅用 `docs/design/tokens.md` 语义类，`design-guard` 零未豁免报错，完整 `hx gate` 与定向 E2E 全绿 | `python harness/bin/hx.py gate` 与 `bunx playwright test e2e/smoke.spec.ts e2e/settings-providers-policy.spec.ts e2e/chat-scroll.spec.ts` |

## 设计要点
- **`ChatMessageList` 渲染隔离**：将 `UserMessageRow` 与 `AssistantMessageRow` 拆分为 `React.memo` 子组件；在 `ChatMessageList` 内用 `useMemo` 缓存 `approvalsByRunId`、`timelineItems`、`assistantRunIds` 与 `orphanApprovals`，并向非最新回合仅透传精确派生后的 `turnApprovals`（缺省用共享 `EMPTY_APPROVALS`）、`turnLatestPendingKey`（非本轮则 `null`）、`alertError`（非最新则 `undefined`）与 `streamCompactingTrigger`（非最新则 `null`），确保历史回合 props 逐项 `Object.is` 稳定。`StepTimeline`、`StepGroup`、`MarkdownContent` 与 `CompactionDivider` 同步包裹 `React.memo`，`StepGroup` 仅在 `step.status === "running"` 时接收动态 `nowMs`，避免 100ms 实时时钟波及已完成步骤。
- **`SettingsView` 懒挂保活**：记录 `visitedTabs` 并在事件处理（`selectTab`、搜索输入）中同步追加，同时在渲染期用 `mounted = visitedTabs.has(tab) || showTab` 纯派生挂载判定，配合 `useEffect` 兜底受控 `activeTab` 变更或外部数据刷新触发的搜索命中，做到零 render 期 `setState`、首帧即挂无闪烁且已挂面板保持 `hidden` 保活。
- **`ContextStatusPopover`**：沿用 `T-104` `WorkspacePicker` 的 `key={active ? "active" : "inactive"}` 状态边界隔离，彻底移除 render 期 `setOpen(false)`，离页自动清理、返回不自动弹开，同页 Escape 仍保留输入草稿。
- **流式 `seq` 防线**：参照 `src/services/terminal.ts` 的 `lastDeliveredSeq` 单调水位线，在 `src/services/chat.ts` 与 `src/features/chat/state/use-chat-stream-runner.ts`（`SessionRunState.lastEventSeq`）双端守住 `envelope.seq <= lastSeq` 丢弃，既覆盖真实 Channel 投递也覆盖直接调用 hook `onEvent` 的链路。
- **`ErrorBoundary`**：放置于 `src/app/ErrorBoundary.tsx`（满足 `eslint-plugin-boundaries` 的 `entry -> app -> lib` 单向分层），接入 `src/main.tsx` 包裹 `<App />`，遵循 `docs/design/patterns.md` 第 8 节视觉规范且零 `console.*` 与零 `design-waiver`。

## 待澄清
无。
