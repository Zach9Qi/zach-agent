---
status: doing
updated: 2026-12-12
task: T-121
---

# T-121 输入舱拆分、`/` 斜杠命令说明菜单与结构化命令输入态

## 目标
用户在对话输入舱键入 `/` 时能直接看到带中文用途说明与可用状态的命令浮层菜单，并通过独立的顶部命令胶囊将命令部分与普通参数输入清晰分层，避免命令文本与普通消息混淆或误把未知斜杠命令发给大模型。

## 范围
- 做：
  1. **前置拆分输入舱**：从 `src/features/chat/ChatWorkspace.tsx` 拆出 `src/features/chat/composer/slash-commands.ts`（零 React/DOM 依赖）、`src/features/chat/composer/SlashCommandMenu.tsx` 与 `src/features/chat/composer/ChatComposer.tsx`，保持 `ChatWorkspace.tsx` 行数远低于 550 行，各组件满足复杂度上限（`useState <= 8`、`useRef <= 8`、`Props <= 15`）。
  2. **斜杠命令注册与 `/` 浮层菜单**：
     - 声明式注册 `/compact`（命令名 `compact`、展示 `/compact`、中文用途说明「压缩较早对话历史为摘要，释放上下文窗口」、可选参数提示 `保留重点（可选）`），并综合桌面运行态、会话消息有无、流式/压缩/加载/工作区保存/权限切换/回退态评估可用性与不可用原因。
     - 输入单段斜杠查询（`/^\/([^\s/]*)$/`）时在输入舱正上方弹出 `shadow-popover` 浮层，接入 `popover-bounds.ts`、`use-dismissible-layer.ts`、`search-query.ts` 与 `option-navigation.ts`，支持双向模糊过滤、键盘导航、悬停/点击选中保持焦点、空结果提示「未找到匹配的命令」、菜单展开时拦截 `Shift+Tab` 防误切权限模式以及切页/忙碌态自动关闭。
  3. **结构化草稿与顶部命令胶囊**：
     - 将每会话草稿由 `Record<string, string>` 升级为 `Record<string, ComposerDraft>`（`{ commandId: SlashCommandId | null; text: string }`），同步更新草稿读写、条件清空与回退回填，维持 `ChatMessageList` 零无谓重渲染性能不变量。
     - 激活命令态后在 `<textarea>` 正上方独立渲染命令顶栏（左侧 `bg-accent-tint` + `border-accent-border` + `text-accent` 等宽胶囊含 `×` 退出钮，右侧 `text-fg-secondary` 简短用途说明），下方 `<textarea>` 仅承载参数并保持原生 `textbox` 角色，支持空参提交与 3 条退出路径（点击 `×`、行首无选区 `Backspace`、菜单关闭且非运行/压缩态 `Escape`）。
     - 严格区分多段路径（如 `/usr/local/bin` 自动退出菜单并按普通消息发送）、未知单段命令（如 `/compcat` 阻断回车与提交）与大小写不敏感空格/粘贴触发（`/compact `、`/COMPACT `、`/compact 保留重点`）。
  4. **单测与集成测试**：按单一归属层新增 `src/features/chat/composer/slash-commands.test.ts` 与输入舱/命令菜单交互测试，并回归压缩、回退、权限模式与列表性能测试。
- 不做：
  - 不新增除 `/compact` 以外的新业务命令与后端 IPC 契约。
  - 不改动上下文指标带与压缩状态 Popover（`ContextStatusPopover.tsx`、`SessionMetricsBar.tsx`）。
  - 不更改 `<textarea>` 原生 `textbox` ARIA 角色，不引入裸模糊、渐变、彩色左竖条或 `design-waiver`。

## 行为规格
1. **斜杠查询与路径边界**：
   - 给定输入舱处于普通态（`commandId === null`）且用户输入满足 `/^\/([^\s/]*)$/`（如 `/`、`/co`、`/压缩`、`/compcat`）；
   - 当输入舱处于前台且非忙碌态时；
   - 那么在输入舱正上方弹出命令菜单并按命令名与中文用途说明大小写不敏感模糊过滤；若无匹配候选则展示中性空态「未找到匹配的命令」；对未命中已注册精确命令的单段斜杠输入（满足 `/^\/[^\s/]*$/`，含 `/`、`/co`、`/comp`、`/摘要`、`/compcat`）一律阻断作为普通消息提交（发送按钮禁用、关闭菜单后回车不发给模型）。
   - 当输入包含第二个 `/`（如 `/usr/local/bin`）时，自动退出命令菜单并允许按普通消息正常发送。
2. **命令菜单交互与键盘优先级**：
   - 给定命令菜单已展开；
   - 当用户按 `ArrowUp` / `ArrowDown` / `Home` / `End` 时，在可用候选项间循环定位并调用 `scrollIntoView({ block: "nearest" })`；
   - 当用户对非精确查询（如 `/` 或 `/co`）按非 IME 合成态 `Enter`、按非 Shift `Tab` 或鼠标点击可用候选项（`onMouseDown` 阻止失焦）时，进入 `{ commandId: "compact", text: "" }` 命令态并保持 `<textarea>` 聚焦，不直接触发无参压缩；
   - 当用户已完整输入已知命令（如 `/compact`）并直接按非 IME 合成态 `Enter` 时，按既有快捷路径提交执行；输入 `/compact `（或 `/COMPACT `）后跟空格或整段粘贴 `/compact 保留接口` 时自动解析进入命令态；
   - 当菜单展开时按 `Shift+Tab`，事件被拦截且不触发权限模式切换；按 `Escape`、点击外部区域或点击输入舱底栏选择器（模型/工作区/权限模式）时优先关闭菜单，不抢占取消生成/压缩且避免双浮层叠加；切离对话页（`active === false`）或进入运行/压缩/保存/回退态时菜单自动关闭且恢复后不意外弹回。
3. **顶部命令胶囊与三条退出路径**：
   - 给定草稿处于命令态（`commandId === "compact"`）；
   - 那么在 `<textarea>` 正上方独立渲染含 `/compact` 与「退出命令」按钮的语义胶囊及右侧用途说明，`<textarea>` 仅承载可选参数且 `placeholder` 切为「输入保留重点（可选），按 Enter 执行压缩」，主提交按钮在命令可用时支持空参数提交且 `aria-label` / `title` 为「执行 /compact」；
   - 当用户点击「退出命令」、在参数区行首无选区（`selectionStart === 0 && selectionEnd === 0`）按 `Backspace`、或在菜单关闭且非运行/压缩态按 `Escape` 时，移除 `commandId` 退回普通态并保留已输入参数文本。
4. **回退回填与草稿清空隔离**：
   - 给定会话执行回退恢复历史提问文本 `restoredPrompt`；
   - 那么草稿回填为 `{ commandId: null, text: restoredPrompt }`，不误进命令态；
   - 给定手动压缩完成后触发 `clearSessionDraftIfMatches`；
   - 那么仅当当前结构化草稿与提交时草稿（`commandId` 与 `text`）完全一致时清空，压缩期间用户改写的草稿不被覆盖；压缩失败时完整保留命令态与参数文本。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `slash-commands.ts` 底层纯单测覆盖查询提取、路径放行、未知命令阻断、大小写与粘贴解析、可用性评估与草稿相等判断 | `bunx vitest run src/features/chat/composer/slash-commands.test.ts` |
| A2 | 输入舱/菜单交互测试及压缩、回退、权限模式、列表性能回归全绿 | `bunx vitest run src/features/chat/ src/app/App.compaction.test.tsx src/app/App.rewind.test.tsx` |
| A3 | 样式仅用 `docs/design/tokens.md` 语义类（命令胶囊采用 `bg-accent-tint`），`design-guard`、`arch-guard`、`boundaries` 与完整 `hx gate` 全绿，亮/暗对比度符合 `anti-patterns.md` 第 2 节与 `design-tokens.test.ts`，且 `ChatWorkspace.tsx` 远低于 550 行 | `python harness/bin/hx.py gate` |
| A4 | 真实 Chromium 冒烟与滚动/几何 E2E 全绿，窄栏与小窗下无横向溢出 | `bun run test:e2e -- e2e/smoke.spec.ts e2e/chat-scroll.spec.ts` |

## 设计要点
- **三模块拆分与复杂度控制**：
  - `src/features/chat/composer/slash-commands.ts`：纯 TypeScript 模块（零 React/DOM 依赖），定义 `SlashCommandId`、`ComposerDraft`、`SLASH_COMMANDS`、过滤与可用性评估、空格/粘贴自动解析及统一提交解析 `resolveComposerSubmission`。
  - `src/features/chat/composer/SlashCommandMenu.tsx`：向上 `shadow-popover` 浮层，复用 `popover-bounds.ts`（`computeAvailablePopoverHeightAbove`、`computePopoverHorizontalBounds`、`observePopoverBounds`）与 `use-dismissible-layer.ts`，以 `role="listbox"` / `role="option"` 与空态 `role="status"` 呈现选项及用途说明。
  - `src/features/chat/composer/ChatComposer.tsx`：承载输入舱表单、命令顶栏、自适应 `<textarea>`（保留原生 `textbox` 角色，不覆写 `role="combobox"`）与底部工具栏，所有 Enter 业务分支均带 `!event.nativeEvent.isComposing` 守卫（H-056）。
  - `src/features/chat/ChatWorkspace.tsx`：保留对话流、停靠层（含唯一生产态 `composer-fade` 遮罩）与错误/提示横幅，组合 `ChatComposer` 与指标带，并维持 `ChatMessageList` 的 `React.memo` 隔离。
- **对比度与设计系统合规**：命令胶囊使用不透明 `bg-accent-tint` 配 `border-accent-border` 与 `text-accent`（亮/暗对比度均通过 WCAG AA ≥ 4.5:1 校验，避免半透明 `bg-accent-soft` 触发 H-060/H-064）；用途说明与不可用原因均使用 `text-fg-secondary`（非 `text-fg-tertiary`）。

## 待澄清
无。
