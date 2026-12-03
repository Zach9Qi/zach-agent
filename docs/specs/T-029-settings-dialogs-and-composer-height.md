---
status: doing
updated: 2026-12-03
task: T-029
---

# T-029 设置模态对话框原语、复合表单弹窗化与输入舱自适应上限收紧

## 目标
将设置页中冗长的多字段复合表单（模型与连接配置、自定义审批规则）以及危险删除确认收口为统一 macOS Sheet 风格模态对话框，同时收紧首页悬浮输入舱最大高度上限并确保跨平台自适应撑高与内部滚动体验一致。

## 范围
- **做**：
  - **语义 Token 与按钮变体扩展（`src/styles.css`、`src/lib/ui/button.tsx`、`docs/design/tokens.md`）**：
    - 在 `src/styles.css` `@theme` 与亮/暗三套主题块中新增模态遮罩语义 Token `--surface-scrim`（亮 `rgb(0 0 0 / 0.24)`，暗 `rgb(0 0 0 / 0.52)`，映射到 `bg-surface-scrim`），并同步更新 [tokens.md](../design/tokens.md)。
    - 在 `src/lib/ui/button.tsx` 新增实心危险变体 `destructive`（`bg-danger text-on-danger hover:opacity-90`），仅用于高危二次确认弹窗的主危险确认动作，同步补单测。
  - **统一模态对话框原语（`src/lib/ui/dialog.tsx`）**：
    - 通过 Portal 渲染居中模态对话框（`role="dialog"`、`aria-modal="true"`、`aria-labelledby`、可选 `aria-describedby`），遵循 [tokens.md](../design/tokens.md)（`bg-surface-scrim`、`bg-surface-canvas`、`rounded-lg`、`shadow-popover`、`border-hairline`）。
    - 顶栏（标题 + 可选副标题 + 关闭按钮）与底栏（操作区 / 固定错误反馈区）吸顶吸底，中间表单主体在 `max-h-[min(680px,calc(100vh-32px))]` 内独立滚动，保证 `560px` 最小窗口高度下底栏按钮始终可见。
    - 完整键盘与焦点闭环：打开时支持 `initialFocusRef`（默认回落至弹窗首个可聚焦内容或对话框面板）、`Tab` / `Shift+Tab` 焦点陷阱、关闭时归还焦点至触发元素；层级使用 `z-40`（低于 `Select` 的 `z-50`），在冒泡阶段监听 `Escape` 且忽略已 `defaultPrevented` 事件，确保弹窗内打开 `Select` 时按 `Escape` 先关 `Select` 再关 `Dialog`；支持 `closeDisabled`（异步提交期间禁止点击遮罩、关闭按钮或按 `Escape` 中途关闭）；支持可选 `onSubmit` 将表单包裹滚动体与固定底栏以稳定响应回车提交。
  - **设置页复合表单与危险删除弹窗化（`src/features/settings/ProviderProfilesSection.tsx`、`SecurityPolicySection.tsx`）**：
    - 「新增连接配置」与「编辑连接配置」迁移至 `Dialog`（`size="lg"`），移除原列表下方的内联长表单与 `ChevronUp` 展开切换；表单内「手动添加模型」保留原位单行输入，模型列表高度收紧至 `max-h-[160px]`；保存成功后自动关闭弹窗并在主页面显示状态提示，保存失败保留弹窗并在底栏上方内联展示 `role="alert"`；弹窗内「同步模型」与「清除密钥」保留弹窗打开并即时刷新反馈。
    - 删除连接配置增加二次确认 `Dialog`（`size="sm"`）：默认焦点落在安全的「取消」按钮，明示将一并清除系统钥匙串密钥且不可撤销，提供「确认删除」（`destructive`）按钮，删除中禁用关闭、删除失败在弹窗内报错、成功后关闭弹窗并提示。
    - 「新增自定义规则」与「编辑自定义规则」迁移至 `Dialog`（`size="md"`），副标题明确提示“规则会先加入待保存列表，关闭后点击页面底部的「保存安全策略」统一生效”，底栏提供「取消」+「应用规则」（`ink`）；「新增禁用路径」保留原位单行输入。
  - **首页输入舱最大高度收紧与跨平台自适应撑高（`src/lib/ui/use-auto-resize-textarea.ts`、`src/features/chat/ChatWorkspace.tsx`、`src/features/design-specimen/Composer.tsx`）**：
    - 抽离无副作用 Hook `useAutoResizeTextarea`：基于 `scrollHeight` 与计算态 `maxHeight` 同步 `textarea` 高度（监听值变化与窗口 `resize`，jsdom 下 `scrollHeight === 0` 时保留默认 CSS 高度），摆脱旧版 macOS WKWebView 对 `field-sizing: content` 的兼容风险。
    - 输入舱文本框上限从 `max-h-[200px]` 收紧为 `max-h-[min(140px,22vh)]`（默认 800px 窗口上限 140px 约 6 行，最小 560px 窗口自动收敛至约 123px 约 5 行），超出后内部滚动，清空草稿（如发送后）自动回缩至 `min-h-11`。
  - **文档与测试同步**：
    - 同步更新 [tokens.md](../design/tokens.md) 与 [patterns.md](../design/patterns.md)。
    - 新增 `dialog.test.tsx`、`use-auto-resize-textarea.test.tsx`，更新并扩充 `button.test.tsx`、`SettingsView.test.tsx`、`ChatWorkspace.test.tsx` 与 Playwright E2E（覆盖弹窗完整流、删除二次确认、Esc 与 Select 协作、输入舱多行撑高与滚动上限及亮/暗双模式截图）。
- **不做**：
  - 不修改 Rust 后端（`crates/*` 与 `src-tauri/`）、IPC 命令清单、DTO 结构与 SQLite Schema；不把单行追加输入（手动添加模型、新增禁用路径）做成弹窗；不向 `localStorage` 新增键。

## 行为规格
- 给定用户打开任意 `Dialog`，当弹窗渲染时，那么经 Portal 展示 `role="dialog"` 且 `aria-modal="true"`，焦点移入 `initialFocusRef` 或弹窗首个可聚焦区域，`Tab`/`Shift+Tab` 在弹窗内循环；当弹窗内展开 `Select` 时按 `Escape` 仅关闭 `Select`，再次按 `Escape` 关闭 `Dialog` 并将焦点还给原触发按钮；当 `closeDisabled` 为 `true` 时点击遮罩、关闭按钮或按 `Escape` 均不关闭弹窗。
- 给定用户在「模型与连接」点击「新增配置」或某配置的编辑图标，当模态对话框打开时，那么弹窗内可完整编辑协议参数、同步模型、手动添加/筛选/移除模型与清除密钥；提交保存成功后自动关闭弹窗并在列表页展示保存反馈，提交失败时弹窗保持打开且在固定底栏上方展示 `role="alert"`。
- 给定用户在「模型与连接」点击某配置的删除图标，当二次确认对话框打开时，那么不会立即调用删除 IPC、默认焦点落在「取消」按钮；点击「取消」或按 `Escape` 取消删除，点击「确认删除」才调用 `onDeleteProfile` 并在成功后关闭弹窗。
- 给定用户在「安全与权限」点击「新增规则」或规则编辑图标，当规则编辑对话框打开时，那么填写并提交「应用规则」后关闭弹窗并将规则加入待保存列表，随后点击主页面底部「保存安全策略」持久化；「新增禁用路径」仍在原位行内完成添加。
- 给定用户在首页悬浮输入舱输入 1–6 行文本或超长多行文本，当内容变化时，那么文本框随内容从 `44px`（`min-h-11`）自适应撑高并在 `min(140px, 22vh)` 处封顶转为内部滚动（`scrollHeight > clientHeight`），发送清空后自动回缩至单行最小高度。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `Dialog`、`useAutoResizeTextarea` 与 `Button` 新增单测及全量 Vitest 单测（含 Token 结构与 `design-guard` 规则测试）全部通过 | `bun run test` |
| A2 | Lint（含 `design-guard` 零未豁免报错与分层校验）、TypeScript 严格类型检查、无样板生产构建、机械检查与 Playwright E2E 全部通过 | `bun run lint`、`bun run typecheck`、`bun run build`、`python harness/bin/hx.py check slop`、`python harness/bin/hx.py check tests`、`python harness/bin/hx.py check docs`、`bun run test:e2e` |
| A3 | 亮/暗双模式截图验收模型配置弹窗、删除确认弹窗、自定义规则弹窗与输入舱超限滚动态，逐条核对 [anti-patterns.md](../design/anti-patterns.md) 第 2 节；样式只用 [tokens.md](../design/tokens.md) 语义类 | 运行 `bun run test:e2e` 生成亮/暗双模式截图并逐张肉眼审阅核验 |

## 设计要点
- 严格遵守前端分层 `types → lib → services → features → app`：`Dialog` 与 `useAutoResizeTextarea` 位于 `src/lib/ui/`，不依赖任何 `feature` 或 `service`。
- 层级与事件协调：`Dialog` 使用 `z-40`、`Select` 使用 `z-50`；`Select` 在 `window` 捕获阶段拦截 `Escape` 并 `stopPropagation`，`Dialog` 在 `window` 冒泡阶段响应 `Escape` 并忽略 `defaultPrevented`，天然形成栈式关闭顺序。
- 严格遵守 `hx check tests` 测试只增不减原则与 `design-guard` 规则：遮罩色走 `src/styles.css` 新增 `--surface-scrim`，不写 `bg-black/*` 或任意色值；不引入任何 `design-waiver`。

## 待澄清
无。
