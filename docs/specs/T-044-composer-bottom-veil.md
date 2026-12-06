---
status: done
updated: 2026-12-06
task: T-044
---

# T-044 输入舱底缝正文遮挡

## 目标
长会话上翻看历史时，滚动中的正文不再从悬浮输入舱下方 `16px` 底缝与四边露出被切掉一半的行。

## 背景与现状
- 人类 2026-12-06 报告：输入舱正下方的窄缝里露出半截正文，看起来像渲染错位。
- `ChatWorkspace` 的输入舱容器是 `sticky bottom-4 ... max-w-[680px] px-6 pt-2`，背景透明；主画布滚动容器在最外层 `App.tsx` 上，正文因此直接从输入舱下方与阅读列两侧穿过。落底时表情正常（尾部 `pb-8` 留白），只有“非底部、正在滚动”的中间态露字。
- `patterns.md` 第 6 节只写了“距离窗口底部 `16px`”，没规定这条缝要不要遮住内容；`design-guard` 机械拦截一切 `bg-linear-*` / `bg-gradient-*` / `from-*` / `via-*` / `to-*`，所以遮挡不能就地写渐变类。

## 范围
- 做：
  - `src/styles.css`：新增唯一入口 `@utility composer-fade`，`linear-gradient(to top, var(--surface-canvas) calc(100% - 40px), transparent)`——底部画布实色盖住底缝，顶部 `40px` 渐隐。
  - `src/features/chat/ChatWorkspace.tsx`：输入舱容器改为整宽停靠层（`data-composer-dock`，`sticky bottom-0 z-10 w-full`），内部收 `max-w-[680px] px-6 pt-2 pb-4` 的 `relative` 阅读列；停靠层内铺一层 `data-composer-fade`、`aria-hidden`、`pointer-events-none`、`absolute inset-x-0 -top-8 bottom-0` 的遮挡。
  - 同步 [tokens.md](../design/tokens.md)、[patterns.md](../design/patterns.md) 第 6 节与 [anti-patterns.md](../design/anti-patterns.md) 第 1 节。
  - 补 `e2e/chat-scroll.spec.ts` 亮/暗像素级 E2E 与 `ChatWorkspace.test.tsx` 结构单测。
- 不做：
  - 不改输入舱本体（圆角、焦点环、`shadow-composer`、`16px` 底距、向上自适应高度）。
  - 不做滚动渐隐以外的动效，也不引入第二处渐变。

## 行为规格
- 给定主画布处于非底部、正文正在输入舱下方经过，那么输入舱底边到画布底边的条带像素与“落底静止”时同一条带逐字节一致（不出现正文像素）。
- 给定输入舱下方存在遮挡，那么遮挡层不拦截指针事件（`pointer-events-none`）、不进入无障碍树（`aria-hidden`），且不改变输入舱与画布底边之间 `16px` 的间距。
- 给定正文滚到输入舱上方，那么阅读列顶部约 `40px` 高度内正文渐隐至透明，而非被输入舱硬边切出半行。
- 给定草稿撑高输入舱（`useAutoResizeTextarea` 至 `min(140px, 22vh)`），那么遮挡仍覆盖输入舱下方整条底缝与两侧，不被撑高的输入舱甩在身后。
- 给定回底悬浮按钮可见，那么按钮排在遮挡层之上，不被渐隐削弱。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 停靠层整宽、阅读列收窄、遮挡层存在且 `pointer-events-none` / `aria-hidden` | `bunx vitest run src/features/chat/ChatWorkspace.test.tsx` |
| A2 | 真实 Chromium 亮/暗双模式：非底部滚动中，输入舱下方条带像素与落底静止条带完全一致；产出 `t044-composer-band-{light,dark}.png` | `bunx playwright test e2e/chat-scroll.spec.ts` |
| A3 | 门禁全绿（`design-guard` 零未豁免报错，渐变仍只经 `.composer-fade`） | `python harness/bin/hx.py gate` |

## 设计要点
- 渐变经 `@utility` 收口，与 `.surface-glass` 同一套路：TSX 里只出现语义类名 `composer-fade`，装饰性渐变照旧被门禁拦截。
- 遮挡层的高度写死 `-top-8`，透明度分界用 `calc(100% - 40px)` 而不是百分比：输入舱被草稿撑高时，底缝仍然整条实色，只是渐隐区相对变短。
- 阅读列必须 `relative` 且排在遮挡层之后，否则绝对定位的遮挡会盖住输入舱本身。
- `composer-fade` 用 `var(--surface-canvas)` 而非写死白/黑，自动跟随亮暗主题；主画布背景同为 `bg-surface-canvas`，落底时看不出遮挡层边界。

## 待澄清
无。
