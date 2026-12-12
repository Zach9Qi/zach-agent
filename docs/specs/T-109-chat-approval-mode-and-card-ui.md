---
status: done
updated: 2026-12-12
task: T-109
---

# T-109 对话输入舱权限模式切换与流内审批卡交互升级

> 依赖 [T-108](T-108-approval-core-and-ipc-redesign.md) 合并，并与 [T-110](T-110-settings-security-policy-redesign.md) 并行推进。设计规范引自 [tokens.md](../design/tokens.md)、[anti-patterns.md](../design/anti-patterns.md) 与 [patterns.md](../design/patterns.md)。

## 目标
在对话输入舱工具行交付按会话切换的三档 `ApprovalModeSwitcher`（含快捷键与 `read_only` 克制提示），并完整升级 `ApprovalCard` 的具象记住作用域（本会话 / 本工作区）与拒绝附带反馈交互，同时保持与设置页任务严格的并行文件隔离。

## 范围与并行文件边界
- **允许修改（严格排他）**：
  - `src/features/chat/**`（如新建 `composer/ApprovalModeSwitcher.tsx`、`ChatWorkspace.tsx`、`approval/ApprovalCard.tsx` 及对应 Vitest 单测）
  - `src/app/hooks/**`（如 `use-session-approval-mode.ts`、`use-workbench-controller.ts`、`use-chat-stream-runner.ts`、`use-session-approvals.ts`、`session-helpers.ts` 及 hook 单测）
  - `src/dev/design-specimen/ApprovalCard.tsx`、`src/dev/design-specimen/Composer.tsx`、`src/dev/design-specimen/Conversation.tsx`（同步移除旧 `risk` 属性与高风险琥珀态样本，补充新版审批卡与输入舱模式胶囊展示）
  - `e2e/approval-workspace.spec.ts`、`e2e/step-timeline-live.spec.ts`、`e2e/screenshot.test.ts`（若调整审批卡视觉锚点用例标题，同步对齐该断言）
- **严禁触碰（防与 `T-110` 及基础契约层冲突）**：
  - 严禁修改 `src/features/settings/**`
  - 严禁修改 `src/app/App.tsx`、`src/types/**`、`src/services/**`、`e2e/tauri-mock.ts`、`e2e/settings-providers-policy.spec.ts`、`e2e/smoke.spec.ts`、`crates/**`、`src-tauri/**`

## 行为规格
1. **输入舱 `ApprovalModeSwitcher`**：
   - 在 `ChatWorkspace` 底部工具行左侧（`ModelSwitcher` / `WorkspacePicker` 同列）展示三档胶囊切换器：`仅查看`（`read_only`）、`标准协作`（`auto_edit`）、`完全自主`（`full_auto`），沿用 `shadow-popover` 浮层与 `useDismissibleLayer` / `observePopoverBounds` 自适应定位，仅使用语义 Token 类（`bg-surface-subtle` / `bg-surface-raised` / `border-hairline` / `text-fg` / `text-fg-secondary` / `text-warning` / `text-accent`），不硬编码色值或像素尺寸。
   - **快捷键与状态联动**：仅当焦点位于**消息输入文本框（`<textarea>`）内**且非中文 IME 合成态、非运行/压缩中、无弹窗开启时，按 `Shift+Tab` 循环切换三档（在文本框外与其它控件上保留浏览器/桌面标准 `Shift+Tab` 反向焦点遍历，不破坏无障碍）；空白未建会话切换模式仅改本地待发状态并在首条 `send_message` 随 `approvalMode` 落库，已有会话切换即时调用 `set_session_approval_mode` 更新 SQLite 并同步 `SessionSummaryDto`；切到 `read_only` 时展示克制的单行只读状态提示（无横幅堆叠与口号文案）。
2. **`ApprovalCard` 升级交互**：
   - 移除一切 `RiskLevel` / `高风险` 标签与 `bg-warning-soft` 分级分支，保持 `overflow-hidden rounded-md border border-border-strong bg-surface-raised shadow-card` 统一抬升确认样式（禁左侧彩色竖条）。
   - 完整无截断展示目标路径、命令或编辑 Diff；`rememberOptions.length > 0` 时展示后端下发的 `option.label` 具象记住操作，提供「本会话允许」与（仅当 `workspaceRoot !== null` 时可用）「本工作区持久允许」两种作用域；`rememberOptions.length === 0` 时仅渲染「拒绝」与「允许本次」。
   - 支持「拒绝」附带给模型的纠正反馈输入（打开卡时默认焦点仍落「拒绝」，支持直接拒绝或输入原因提交 `Deny { feedback }`），并在确认授权/拒绝后按既有退场规则收敛时间轴。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 输入舱模式切换器、空白/已存会话模式同步、`Shift+Tab` 快捷键、`read_only` 克制提示与 `ApprovalCard`（有/无 `rememberOptions`、双作用域、`workspaceRoot === null` 禁用工作区记住、拒绝反馈）单测全绿 | `bun run test -- src/features/chat src/app/hooks` |
| A2 | 对话审批模式切换、会话/工作区记住闭环、复杂命令无记住选项与时间轴审批卡流式 E2E 全绿 | `bun run test:e2e -- e2e/approval-workspace.spec.ts e2e/step-timeline-live.spec.ts` |
| A3 | 设计系统守卫（禁硬编码色值、禁原生控件违规、禁 `anti-patterns.md` 禁止模式）与全仓门禁全绿 | `bun run test -- src/test/design-guard.test.ts ; python harness/bin/hx.py gate --base main` |
| A4 | 亮/暗双模式核对 `docs/design/anti-patterns.md` 第 2 节（输入舱模式胶囊/浮层、`仅查看` 提示及新版审批卡的对比度、防遮挡与无裁剪） | 内置浏览器亮/暗双模式核查（或设 `E2E_SCREENSHOTS=1` 跑 `bun run test:e2e -- e2e/approval-workspace.spec.ts`） |

## 待澄清
无（核心设计决策已全部拍板，见 [ADR-0028](../architecture/adr/0028-approval-mode-guardrails-and-trust-redesign.md)）。
