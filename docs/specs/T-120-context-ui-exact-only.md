---
status: doing
updated: 2026-12-12
task: T-120
---

# T-120 上下文 UI 仅展示准确态、移除来源标签与估算分类、移除弹窗手动压缩

## 目标
让对话指标带与上下文占用浮层仅呈现后端基于模型真实用量回报的准确态数据：非准确态直接隐藏、未命中模型目录的兜底窗口不伪造百分比与 `/ 200k`、移除「精确/估算」来源徽章与估算三项分类明细，并将浮层收口为精简只读信息面板（手动压缩统一保留由输入舱 `/compact` 命令触发）。

## 范围
- 做：
  - `src/features/chat/compaction/compaction-helpers.ts`：
    - 新增纯函数 `isDisplayableExactContextStatus(status: ContextStatusDto | null | undefined): status is ContextStatusDto`，严格要求 `status != null && status.usageSource === "exact" && status.usedTokens > 0`。
    - 删除死导出 `formatContextUsageSourceLabel` 及无用的 `ContextUsageSource` 导入；将三段估算条计算 `computeContextBreakdownBar` 精简为单段进度条与阈值刻度计算 `computeContextUsageBar`（返回 `{ usedPercent, thresholdPercent }`；当 `!windowTokensKnown || windowTokens <= 0` 时返回 `{ usedPercent: 0, thresholdPercent: null }`）。
  - `src/features/chat/ChatWorkspace.tsx`、`src/features/chat/metrics/SessionMetricsBar.tsx`、`src/features/chat/compaction/ContextStatusPopover.tsx`、`src/features/chat/state/use-chat-domain.ts`：
    - 收紧 `showContextInBar` 为 `hasConversation && isDisplayableExactContextStatus(contextStatus)`，非 `exact` 状态（新会话、`estimated`、`exact_plus_delta`、刚压缩完、切换模型/工作区未回复等）彻底隐藏指标带上下文微项。
    - 已知窗口（`windowTokensKnown && windowTokens > 0`）：按钮展示 `上下文 {percentLabel}`（保留压力色）与无来源后缀的原生 `title`；只读 Popover 展示标题「上下文占用」、关闭按钮、真实总量与百分比、单段总占用进度条、自动压缩阈值刻度线与阈值数值行、降级提示（按需）及底部 `/compact` 只读提示。
    - 未知窗口（`!windowTokensKnown || windowTokens <= 0`）：按钮以中性色仅展示精确已用 token 数 `上下文 {formatTokenCount(status.usedTokens)}`（不显示百分比），原生 `title` 说明已用精确 token 数且模型未对齐上下文窗口上限；只读 Popover 展示精确已用 token 数（`{formatTokenCount(status.usedTokens)} tokens`）、未对齐窗口说明（可在设置中覆写）、按需降级提示与底部 `/compact` 只读提示，不显示 `/ 200k`、百分比、进度条及基于兜底窗口的阈值。
    - 移除 Popover 头部来源徽章、`title` 末尾来源后缀、三段分项进度条与「系统指令 / 工具定义 / 对话历史」三行分类明细，以及底部保留重点输入框、「立即压缩上下文」按钮与弹窗压缩相关 Props / 状态（`isDesktop` / `canCompact` / `isCompacting` / `onCompact` / `onCancelCompact`、`canManualCompact`、`onCompactSession`、`compactionSlice.onCompact`）。
    - 完整保留输入舱 `/compact [focus]` 全链路（含 `parseCompactSlashCommand`、`validateCompactFocus`、`isManualCompacting`、`onCancel`、`compactionNoticeBar`、压缩进行中状态行与输入舱「停止压缩」按钮）。
    - 同步更新 `SessionMetricsBar.tsx` 文件头注释，补列已渲染的「费用」微项并移除「手动压缩浮层」表述。
  - 更新 `docs/design/patterns.md`、纯函数单测与组件/接线集成测试。
- 不做：
  - 不修改后端任何 Rust 代码、IPC 契约或 `ContextStatusDto` 字段（已由 [T-119](T-119-exact-context-telemetry.md) 交付）。
  - 不修改聊天输入框交互或新增斜杠命令候选菜单（归后续独立斜杠命令交互任务）。
  - 不改动 `CompactionDivider` 或 `/compact` 压缩执行与取消协议。

## 行为规格
1. **给定** 会话上下文状态为 `null`、`usageSource === "estimated"`、`usageSource === "exact_plus_delta"`，或 `usageSource === "exact"` 但 `usedTokens <= 0`（或无对话内容）；
   **当** 渲染 `ChatWorkspace`；
   **那么** `isDisplayableExactContextStatus` 对非准确态返回 `false`，指标带不渲染上下文微项；若耗时/速率/缓存/费用也均无数据则整条指标带隐藏。
2. **给定** 会话存在对话且 `contextStatus` 为 `usageSource === "exact"`、`usedTokens > 0`、`windowTokensKnown === true` 且 `windowTokens > 0`；
   **当** 渲染 `ChatWorkspace` 并点击指标带上下文按钮；
   **那么** 按钮显示 `上下文 {percentLabel}` 且 `title` 为 `上下文占用 <used> / <window> tokens`（无「精确/估算」后缀）；展开的只读 Popover 显示标题「上下文占用」（无来源徽章）、总量与百分比、单段总占用进度条、自动压缩阈值刻度与数值行（若阈值 > 0）、降级提示（若有）及 `/compact` 只读提示；不出现「系统指令 / 工具定义 / 对话历史」三行估算分类，也不出现保留重点输入框或「立即压缩上下文」按钮；按 `Escape` 关闭后焦点归还触发按钮，切离对话页（`active=false`）自动关闭且返回不自动弹开。
3. **给定** 会话存在对话且 `contextStatus` 为 `usageSource === "exact"`、`usedTokens > 0` 且 `windowTokensKnown === false`（或 `windowTokens <= 0`）；
   **当** 渲染 `ChatWorkspace` 并点击指标带上下文按钮；
   **那么** 按钮以中性色仅显示 `上下文 <formatTokenCount(usedTokens)>`（不显示百分比），`title` 说明当前已用精确 token 数且未对齐上下文窗口上限；展开的只读 Popover 显示 `<formatTokenCount(usedTokens)> tokens`、未对齐模型上下文窗口说明（可在设置中覆写）与 `/compact` 只读提示，不显示 `/ 200k`、百分比、进度条或基于兜底窗口的阈值。
4. **给定** 已移除上下文浮层内的手动压缩按钮；
   **当** 用户在输入舱输入 `/compact` 或 `/compact <保留重点>` 并提交，或在压缩中点击停止按钮 / 按 `Escape`；
   **那么** `/compact` 全链路与压缩中状态行、停止按钮、`compactionNoticeBar` 均保持可用且行为不变。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `compaction-helpers` 纯函数单测覆盖 `isDisplayableExactContextStatus`、单段进度条 `computeContextUsageBar`（含超窗钳位与未知窗口）及保留的 `/compact` 解析校验 | `bun run test -- src/features/chat/compaction-helpers.test.ts` |
| A2 | 组件与顶层接线测试覆盖：非 `exact` 隐藏、已知/未知窗口按钮与只读 Popover 展示、无来源徽章/无估算分类/无弹窗压缩按钮、离页重置与 `/compact` 全链路 | `bun run test -- src/features/chat/ChatWorkspace.compaction.test.tsx src/app/App.compaction.test.tsx src/app/App.settings.test.tsx` |
| A3 | 死导出与前端卫生守卫全绿，确保 `formatContextUsageSourceLabel` 及估算三段字段彻底清理且零死导出 | `bun run test -- src/test/frontend-hygiene.test.ts` |
| A4 | 样式全部使用 `docs/design/tokens.md` 语义类，`design-guard` 零未豁免报错，亮/暗语义 Token 对比度矩阵合规；完整门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点
- **显隐口径统一**：复用后端 [T-119](T-119-exact-context-telemetry.md) 新增的三档 `usageSource`（`"exact" | "exact_plus_delta" | "estimated"`）与 `windowTokensKnown`，在 `ChatWorkspace` 层以 `isDisplayableExactContextStatus` 作为单一显隐闸门，使指标带上下文微项与耗时 / tok/s / 缓存命中 / 费用一样遵循“无真实数据不展示”原则。
- **只读单段浮层**：`ContextStatusPopoverProps` 收窄为 `{ status: ContextStatusDto; active?: boolean }`，同步收窄 `SessionContextBarProps` 与 `ChatCompactionSlice`，避免在上下文展示组件中耦合桌面态权限与压缩提交表单；维持 `key={active ? "active" : "inactive"}` 状态边界隔离（T-116）与 `useDismissibleLayer` 键盘/焦点行为。
- **单向依赖与零死代码**：继续遵循 `docs/architecture/overview.md` 依赖分层，所有逻辑归口 `src/features/chat/compaction/` 与 `src/features/chat/ChatWorkspace.tsx`，删除未消费的来源标签格式化与三段比例字段。

## 待澄清
- 无（全部语义、显隐口径与移除范围已由人类确认）。
