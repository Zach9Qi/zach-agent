---
status: done
updated: 2026-12-06
task: T-042
---

# T-042 macOS 风格细滚动条与对话贴底跟随

## 目标
滚动条不再是粗重的系统默认样式；对话进行中视图自动跟随最新内容，不再停在第一轮。

## 背景与现状
- 人类 2026-12-06 反馈：滚动条很粗、显得突兀，希望参考现代 macOS 风格；对话过程中希望跟着会话自动滚动。
- 现状 `src/styles.css` 未定义任何滚动条样式，Windows WebView2 显示 17px 系统滚动条；`src/app/App.tsx` 主画布滚动容器没有任何滚动跟随逻辑，`scrollTop` 停在 0。

## 范围
- 做：
  - `src/styles.css` 三个主题块新增 `--scrollbar-thumb`、`--scrollbar-thumb-hover`，全局 `::-webkit-scrollbar-*` 规则：11px 轨道、透明轨道与角落、隐藏箭头、圆角滑块靠 3px 透明边框留白（可见 5px），仅指针悬停滚动区域时显出，悬停/拖动滑块边框收至 2px（可见 7px）并加深。
  - 新增 `src/lib/ui/use-stick-to-bottom.ts`，`App.tsx` 主画布滚动容器接入，`handleSend` 发送时调用 `pinToBottom`。
  - 同步 [tokens.md](../design/tokens.md) 与 [patterns.md](../design/patterns.md) 第 3 节。
  - `src/lib/ui/collapse.tsx` 裁剪层加 `relative`：收折步骤里步头 Token 组的 `sr-only` ↑/↓ 标签（`position: absolute`）原以主画布为包含块，按完整展开高度的静态位置定位，越过 `overflow-hidden` 撑大滚动区；贴底后人类实测输入舱下方出现约 255px 空白（`main` 既有缺陷，贴底前停在顶部看不到）。
  - 新增 `e2e/chat-scroll.spec.ts`；`e2e/step-timeline.spec.ts` 与 `e2e/approval-workspace.spec.ts` 的 `settle` 把被取消的 CSS 过渡视为落定：贴底跟随把步头按钮滚到静止指针下又滚走，悬停变色过渡中途取消，`finished` 以 AbortError 拒绝（改前 T-036 用例在本分支 8 次重复约 2～4 次失败，`main` 上 12/12 通过；改后 16/16 通过）。
- 不做：
  - 标准 `scrollbar-width` / `scrollbar-color`（Chromium 121+ 设置后会忽略 `::-webkit-scrollbar` 伪元素样式）。
  - “回到底部”浮动按钮、平滑滚动动画（流式每帧增长，平滑滚动会与增长互相追赶）。

## 行为规格
- 给定任一可滚动区域，当指针不在其上，那么滑块透明；当指针悬停，那么滑块以 `--scrollbar-thumb` 显出；当悬停或拖动滑块，那么滑块加粗并改用 `--scrollbar-thumb-hover`。
- 给定主画布挂载或 `resetKey`（`activeSessionId ?? new:<viewId>`）变化，那么滚动到底部并进入贴底状态。
- 给定贴底状态（距底 ≤ 32px），当内容区尺寸变化，那么 `scrollTop` 设为 `scrollHeight`。
- 给定用户上翻（`scrollTop` 较最近一次已知位置减小且距底 > 32px），那么解除贴底，后续内容增长不改 `scrollTop`；任何 scroll 事件时距底 ≤ 32px 即恢复。“最近一次已知位置”在每次 scroll 事件和每次程序滚动后更新。
- 给定滚轮 `deltaY < 0` 且主画布 `scrollTop > 0`、目标到主画布之间没有还能上滚的内层可滚元素（`overflow-y: auto|scroll`、`scrollHeight > clientHeight`、`scrollTop > 0`），那么立即暂停贴底并以最近已知位置为基线开 150ms 确认窗口（`WHEEL_SETTLE_MS`，每个新的上滚事件重新计时）；否则（主画布尚未溢出或已在顶部、上滚由实时工具输出等内层区域消费）保持贴底。
- 给定确认窗口内 scroll 事件见到 `scrollTop` 低于基线，那么上翻被确认，窗口结束后保持解除；给定窗口结束时主画布始终不低于基线（手势锁定在内层、内层到顶后的后续事件不带动主画布），那么恢复贴底并补滚到底部。
- 给定 scroll 事件早于 wheel 到达并已确认离开底部，那么该 wheel 不再开确认窗口；给定 wheel 到达时 `scrollTop` 已被合成器更新而 scroll 事件未派发，基线仍取最近已知位置，随后的 scroll 照常确认上翻。主画布卸载或 `pinToBottom`（发送、切换会话）时取消确认窗口。
- 给定暂停窗口内内容收缩把 `scrollTop` 钳到新底部、钳制的 scroll 派发前内容又长高，那么 ResizeObserver 见到恰在底部（距底 ≤ 1px）时把基线下调到该位置，迟到的 scroll 不被确认为上翻，窗口结束后恢复贴底；离底较远的位置不下调基线。
- 给定贴底状态，当内容收缩使 `scrollTop` 被钳制、钳制的 scroll 事件派发前内容又长高，那么仍保持贴底。
- 给定贴底状态，当内容已长高后才派发上一次程序滚动的 scroll 事件（距底 > 32px 但 `scrollTop` 未减小），那么仍保持贴底。
- 给定用户在翻看历史时发送消息，那么立即回到底部并恢复贴底。
- 给定运行环境没有 `ResizeObserver`，那么不抛错，挂载与切换会话时仍贴底。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 贴底跟随 26 条行为用例（含设置页返回后重挂、滚动事件晚于内容增长、收缩钳制后再增长（贴底态与暂停态）、内层滚动区与未溢出时的滚轮、手势锁定恢复、scroll 与 wheel 到达顺序、发送与卸载取消确认窗口） | `bunx vitest run src/lib/ui/use-stick-to-bottom.test.tsx` |
| A2 | 滚动条 Token 三主题配对、规则引用语义变量、无标准 `scrollbar-width/color` | `bunx vitest run src/test/design-tokens.test.ts` |
| A3 | 真实 Chromium 亮/暗：打开长会话落底、上翻后发送回底、流式跟随、上翻停驻、滚回恢复；指针在实时终端输出区内上滚只滚内层、主画布继续跟随（CDP 合成滚轮无法稳定复现手势锁定，该路径由 A1 单测约束），产出 `t042-follow-hover-{light,dark}.png`（无头模式隐藏滚动条，滑块外观需 `--headed` 核对） | `bunx playwright test e2e/chat-scroll.spec.ts` |
| A5 | 含 10 个已完成步骤的历史回合收起后滚到底，输入舱距视口底 ≤ 20px（修复前 277px）；收折裁剪层为定位上下文 | `bunx playwright test e2e/chat-scroll.spec.ts -g 收起的历史步骤`、`bunx vitest run src/lib/ui/collapse.test.tsx` |
| A4 | 门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点
- 贴底状态存在 ref 而非 state，滚动与尺寸回调不触发重渲染。
- 解除贴底只看 `scrollTop` 减小而非距底距离：浏览器在下一帧滚动步骤才派发程序滚动的 scroll 事件，彼时新内容已排版，按距离判断会在“上翻后发送”时误解除（e2e 首跑实测停在距底 204px）。
- 监听挂在回调 ref 上并返回 React 19 ref 清理函数：切入设置页时主画布卸载即解绑，返回后重新挂载时重绑并贴底。
- `ResizeObserver` 观察 `<main>`（对话内容 + 悬浮输入舱），覆盖流式正文、步骤展开收起、审批卡出现、输入框自增高。

## 待澄清
无。
