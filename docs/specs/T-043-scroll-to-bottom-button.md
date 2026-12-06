---
status: done
updated: 2026-12-06
task: T-043
---

# T-043 对话流快速回到底部悬浮按钮

## 目标
用户在长会话中向上翻看历史时，输入舱上方居中出现悬浮回底按钮，点击一步落底并恢复贴底跟随；当前会话正在运行时，按钮切换为带柔和呼吸的双下箭头图标以提示底部仍有新内容流入。

## 背景与现状
- T-042 落地了主画布贴底跟随（`useStickToBottom`），并在“不做”中明确未含“回到底部”浮动按钮。
- 人类 2026-12-06 反馈：不在底部时希望在当前基础上增加类似截图的居中圆形快速回底按钮，运行中换用不同图标；确认运行态采用 `ChevronsDown` + `animate-breathe`（柔和呼吸明暗，无旋转或弹跳）。
- 现状 `useStickToBottom` 只在 ref 内维护 `pinnedRef`，不向视图暴露当前是否在底部；`ChatWorkspace` 粘性输入舱上方无悬浮按钮。

## 范围
- 做：
  - `src/lib/ui/use-stick-to-bottom.ts`：`StickToBottom` 新增 `isAtBottom: boolean`（仅在布尔状态变化时触发重渲染，连续滚动零多余重渲染），同步观察滚动容器与内容区尺寸变化；滚轮 150ms 暂停确认窗口内不提前切为 `false`，避免内层可滚区手势锁定或收缩钳制竞态引起按钮闪烁。
  - `src/features/chat/ChatWorkspace.tsx` 与 `src/app/App.tsx`：在粘性输入舱容器上方居中（`absolute inset-x-0 bottom-full mb-1`、零文档流占位）渲染 `32×32px` 圆形悬浮按钮（外层 `bg-surface-raised shadow-composer rounded-full`，内层 `<Button variant="plain" className="size-8 rounded-full active:bg-fill-active">`）。仅当存在对话记录或待展示审批卡且 `!isAtBottom` 时渲染；静止态展示 `ArrowDown`（`16px`，`aria-label="回到底部"`），当前会话运行中（`isStreaming`）切换为 `ChevronsDown` + `animate-breathe`（`16px`，`aria-label="回到底部（正在生成）"`）；点击触发 `pinToBottom` 立即落底并恢复贴底跟随。
  - 同步 [tokens.md](../design/tokens.md)（`shadow-composer`、`animate-breathe` 使用范围）、[anti-patterns.md](../design/anti-patterns.md) 第 1 节与 [patterns.md](../design/patterns.md) 第 3、6 节。
  - 补全 `src/lib/ui/use-stick-to-bottom.test.tsx`、`src/features/chat/ChatWorkspace.test.tsx` 单测与 `e2e/chat-scroll.spec.ts` 亮/暗双模式 E2E 及截图验收。
- 不做：
  - 平滑滚动动画（沿用 T-042 取舍，避免流式增长与平滑滚动互相追赶）。
  - 未读消息计数徽章或文字胶囊。

## 行为规格
- 给定初始挂载、切换会话（`resetKey` 变化）、设置页返回重挂、短会话未溢出或空会话，那么 `isAtBottom` 为 `true`，回底按钮不渲染。
- 给定长会话用户向上滚动使距底超过 `32px`（拖动滚动条、键盘翻页或主画布滚轮确认上移），那么 `isAtBottom` 变为 `false`，回底按钮居中悬浮于输入舱正上方（与输入舱水平中线对齐、底边位于输入舱顶边之上、不改变输入舱下方留白）。
- 给定滚轮向上触发 `150ms` 暂停确认窗口但主画布未真正低于基线（内层滚动区手势锁定或收缩钳制下调基线），那么 `isAtBottom` 保持 `true`，按钮不闪烁；窗口到期若主画布确低于基线且距底 > `32px`，那么 `isAtBottom` 切为 `false`。
- 给定主画布已离开底部（`isAtBottom === false`），当用户手动滚回距底 ≤ `32px`（同时清除任何残留的滚轮暂停窗口基线）、内容收折或窗口变高使距底 ≤ `32px`、发送新消息、或点击回底按钮，那么 `isAtBottom` 变为 `true`，按钮隐藏；点击回底按钮同时立即落底并恢复后续内容增长的自动贴底跟随。
- 给定主画布已处于解除跟随态（`!pinned` 且无待确认滚轮窗口），当内容收折使距底暂时 ≤ `32px` 后又有新内容增长超过 `32px`，那么按钮先隐藏再重现，且不破坏已解除跟随的阅读位置。
- 给定当前会话静止（`!isStreaming`）且按钮可见，那么按钮展示静态 `ArrowDown` 图标（无 `animate-breathe`），无障碍名称与 `title` 为“回到底部”。
- 给定当前会话运行中（`isStreaming`）且按钮可见，那么按钮展示带 `animate-breathe` 的 `ChevronsDown` 图标，无障碍名称与 `title` 为“回到底部（正在生成）”；运行结束而用户仍未回到底部时，按钮保持可见并切回静态 `ArrowDown`。
- 给定模型选择或工作区选择弹层打开，那么弹层（`z-20`）叠在回底按钮之上，按钮不遮挡弹层也不阻断左右两侧文本选择（外层 `pointer-events-none`）。
- 给定 `prefers-reduced-motion: reduce`，那么运行态 `ChevronsDown` 图标自动停止呼吸动画但保留双下箭头形态。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `useStickToBottom` 的 `isAtBottom` 状态机与边界单测（确认上翻、滚回恢复、点击回底、切换会话与重挂重置、滚轮暂停/手势锁定/收缩钳制不误闪、收折与容器变高隐藏、解除跟随后再增长重现、连续滚动不重复触发渲染） | `bunx vitest run src/lib/ui/use-stick-to-bottom.test.tsx` |
| A2 | `ChatWorkspace` 回底按钮单测（显隐条件、空会话隐藏、静止态 `ArrowDown` 与运行态 `ChevronsDown` + `animate-breathe`、无障碍名称、点击触发 `onScrollToBottom`、静止与运行态动态切换） | `bunx vitest run src/features/chat/ChatWorkspace.test.tsx` |
| A3 | 真实 Chromium 亮/暗双模式 E2E：长会话落底隐藏、静止上翻显 `ArrowDown` 且居中悬浮于输入舱上方、点击回底隐藏、流式上翻显 `ChevronsDown` + `animate-breathe`、点击回底后继续跟随、流结束后切回 `ArrowDown`、内层终端输出上滚不显按钮、空会话不显按钮、输入舱下方无空白；产出 `t043-scroll-btn-{idle,running}-{light,dark}.png` 并逐图核对 `docs/design/anti-patterns.md` 第 2 节 | `bunx playwright test e2e/chat-scroll.spec.ts` |
| A4 | 门禁全绿（含 `design-guard` 零未豁免报错） | `python harness/bin/hx.py gate` |

## 设计要点
- `isAtBottom` 用 `atBottomRef` 去重后再调用 `setIsAtBottom`，仅在 `true ↔ false` 边界触发 React 更新；所有返回回调（`scrollRef`、`contentRef`、`pinToBottom`）保持引用稳定，状态切换不会重绑 DOM 监听或 `ResizeObserver`。
- `scrollRef` 同时用 `ResizeObserver` 观察滚动容器本身：窗口高度变化时，贴底态保持落底，未贴底态能随视口增高及时收起按钮。
- 按钮使用双层结构：外层 `rounded-full bg-surface-raised shadow-composer` 提供不透明浅/暗浮层底与 1px 发丝环，内层 `<Button variant="plain" className="size-8 rounded-full active:bg-fill-active">` 复用全站 `fill-hover` / `fill-active` 与 `focus-visible:ring-2 focus-visible:ring-accent`，避免悬停时半透明底漏出下方正文。

## 待澄清
无。
