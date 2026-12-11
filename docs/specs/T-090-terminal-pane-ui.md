---
status: done
updated: 2026-12-11
task: T-090
---

# T-090 前端右栏真终端 UI 与亮/暗双模式 macOS Zsh 风格主题

## 目标
在右侧按需展开工作面板中交付基于 `@xterm/xterm` 的多标签真终端界面与跟随应用主题的亮/暗双模式 macOS / Oh My Zsh 风格配色，使用户可在桌面端直接查看、创建、交互与管理终端会话，并在浏览器预览态下克制降级且零 IPC 调用。

## 范围
- 做：
  - 引入 `@xterm/xterm` 与 `@xterm/addon-fit`（选用原生 DOM 渲染器，全本地资源打包兼容 `default-src 'self'` CSP，避免 WebGL 上下文丢失与无头环境回退抖动），按需加载 `@xterm/xterm/css/xterm.css`。
  - 在 `src/styles.css` 的 `:root`、`@media (prefers-color-scheme: dark) :root:not([data-theme="light"])`、`:root[data-theme="dark"]` 三块中同步新增配对的 `--terminal-bg`、`--terminal-fg`、`--terminal-cursor`、`--terminal-selection` 与 `--terminal-ansi-0`～`--terminal-ansi-15` 语义变量（并在 `@theme` 映射 `--color-terminal-bg` / `--color-terminal-fg` 供终端视口背景与前景语义类消费）；在 `src/test/design-tokens.test.ts` 补充终端亮/暗双模式对比度与配对断言。
  - 新增 `src/features/terminal/`（与 `right-pane`/`chat`/`settings`/`window-chrome` 严格零互导）：
    - `terminal-theme.ts`：以显式变量名读取全部 20 个终端 CSS 变量构建 `ITheme`，监听 `html[data-theme]` 与 `prefers-color-scheme` 实时热更新已有 xterm 实例主题。
    - `terminal-input-filter.ts`：拦截 xterm 查询序列（DSR/DA/DECRQM/OSC 颜色查询）并过滤 `onData` 出口中的自动应答载荷，确保不向 `terminal_write_input` 回注自动查询响应，仅透传真实用户输入与控制键；提供超过 16 KiB 的 UTF-8 安全分片与 `Ctrl/Cmd + J` 快捷键识别。
    - `terminal-view-model.ts`：终端注册表增量归并、按当前会话隔离视角过滤、活跃呼吸点计算与标签标题派生。
    - `XtermViewport.tsx`：`@xterm/xterm` + `FitAddon` 真终端视口，接入 `terminal_attach`（`onSnapshot` 重置并写入 `replayAnsi`、`onEvent` 增量写入与退出提示、`AbortController` 卸载清理）、`ResizeObserver` 可见态节流同步 `cols/rows`、键盘焦点隔离（`Escape`/`Ctrl+C`/方向键交由终端不冒泡误触发全局停止，放行 `Ctrl/Cmd + J` 切换右栏）与清屏支持。
    - `TerminalHeader.tsx` 与 `TerminalPane.tsx`：接入 `RightPane` 36px 面板头的多标签栏（角色标识 `Agent`/`用户`、shell 图标、目录标题、运行中呼吸点/待交互点/已退出态、关闭按钮、清屏与新建按钮）及浏览器预览空态。
  - 新增 `src/app/hooks/use-terminal-sessions.ts` 并在 `src/app/hooks/use-workbench-controller.ts` 与 `src/app/App.tsx` 注册生产态 `"terminal"` 右栏模块：桌面态消费 `terminal_watch_status` 同步标签与驱动 `TitleBar` 6px 呼吸点（`hasActivity`）；冷启动默认收起右栏且不主动调用 `terminal_create`；首次展开右栏且当前视角无终端时自动创建首个 `User` 终端（后续手动关闭全部标签后展示引导空态，不自动重建）；保留开发态 `?rightPanePreview=1|multi` 供多模块保活验收。
  - 在 `src/test/tauri-mock-core.ts` 与 `e2e/tauri-mock.ts` 补齐 7 项终端命令与双 `Channel` Mock；更新 `src/app/App.test.tsx` 与 `e2e/smoke.spec.ts` 覆盖默认右栏开关、真终端多标签交互、焦点隔离、浏览器预览空态及亮/暗双模式视觉截图验收。
- 不做：
  - 不修改任何 Rust 后端代码、审批策略或 Agent 工具集（归属并行的 Agent 终端工具阶段，见 [执行计划](../exec-plans/completed/three-column-workbench-and-pty-terminal.md)）。
  - 不实现对话时间轴 `terminal_exec` 卡片与「在终端中查看/接管」双向跳转（归属后续时间轴联动与收尾阶段）。
  - 不在当前批次修改 `docs/design/tokens.md` / `docs/design/patterns.md` / `docs/product/vision.md`（归属收尾阶段统一同步）。

## 行为规格
1. **亮/暗双模式终端 Token 与实时同步**：给定应用在亮色与暗色主题（含强制 `data-theme` 与跟随系统 `prefers-color-scheme`）之间切换，当 `XtermViewport` 已挂载时，那么终端底色、前景、光标、选区与 ANSI 16 色立即从 `getComputedStyle(document.documentElement)` 重新求值并同步更新到 xterm 实例；亮色采用浅石板底 + 深色高对比 ANSI，暗色采用冷暗石板底 + 亮色高对比 ANSI，两套模式下 `--terminal-fg` 与可读 ANSI 前景在 `--terminal-bg` 上对比度均 ≥ 4.5:1。
2. **冷启动零回归与按需展开**：给定生产态已注册 `"terminal"` 模块，当应用冷启动进入 `/` 时，那么 `TitleBar` 展示右栏开关按钮，右栏默认收起，桌面态仅订阅 `terminal_watch_status` 而不调用 `terminal_create`；当用户首次展开右栏（桌面态）且初始状态就绪后当前视角无任何终端时，自动调用一次 `terminal_create`（绑定当前会话与当前工作区，空白新会话 `sessionId: null`）启动首个 `User` 终端；当用户手动关闭最后一个标签时，展示克制空态与「新建终端」入口，不强行自动重建。
3. **会话隔离与顶栏呼吸点**：给定全量终端列表包含不同会话的 `Agent`/`User` 终端及全局 `User` 终端，当位于会话 `S` 时，右栏仅展示 `sessionId === S` 的 `Agent` 终端与 `sessionId === S` 或 `sessionId === undefined` 的 `User` 终端；切换会话立即切换可见标签集合且后台终端保持挂载不中断；只要当前可见终端中存在 `commandState.kind === "running"` 或 `awaitingInput === true`，`TitleBar` 右栏开关即点亮 6px 青瓷松石呼吸点。
4. **防自动查询应答回注 stdin**：给定 PTY 输出流包含终端查询序列（如 DSR `CSI 6 n`、DA `CSI c` / `CSI > c`、OSC 10/11 查询），当 `XtermViewport` 渲染并解析输出时，那么 xterm 不得向 `terminal_write_input` 发送任何自动查询应答；用户真实键入的普通字符、中文、粘贴文本与控制键（`Enter`、`Ctrl+C`、`Backspace`、`Escape`、方向键）正常透传。
5. **键盘焦点隔离与 `Ctrl/Cmd + J` 放行**：给定对话正在流式生成（或压缩进行中）且键盘焦点位于终端视口内，当用户按下 `Escape`、`Ctrl+C` 或方向键时，按键交由终端处理且不冒泡触发全局对话停止或侧栏快捷操作；当按下 `Ctrl/Cmd + J` 时，xterm 不向 PTY 写入字符并放行事件正常切换右栏收起/展开。
6. **可见态 `ResizeObserver` 与 `FitAddon` 节流**：给定终端位于后台标签、右栏收起或切入设置页时（`!active || viewportRect === null`），那么不执行 `fit()` 也不调用 `terminal_resize`；仅在前台可见且容器尺寸非零、计算得到的 `cols/rows` 大于 0 且相对上次已同步尺寸发生变化时，节流调用 `terminal_resize`。
7. **浏览器预览态克制降级**：给定缺少 Tauri 运行时（`!isTauriDesktop()`），当展开右栏终端面板时，那么展示克制空态提示，禁用新建/清屏操作，且零调用任何 Tauri 终端命令。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 终端语义 Token 三块配对、对比度断言、输入过滤、视图模型、Hook 与组件交互单测全绿 | `bun run test` |
| A2 | 分层零互导（`terminal` 与 `right-pane`/`chat`/`settings`/`window-chrome` 零互导）、零死导出、零孤儿 CSS 变量与 `design-guard` 全绿 | `bun run lint` |
| A3 | 全项目 TS 类型检查与生产构建打包成功（本地打包无外链资源） | `bun run build` |
| A4 | 默认 `/` 右栏开关与冷启动收起、真终端新建/切换/清屏/关闭、焦点隔离、浏览器预览空态及 T-087 布局不变量 E2E 全绿 | `bun run test:e2e -- e2e/smoke.spec.ts` |
| A5 | 全量门禁通过，并核验 `E2E_SCREENSHOTS=1` 亮/暗双模式终端截图符合 `docs/design/anti-patterns.md` 第 2 节无视觉违例 | `python harness/bin/hx.py gate` |

## 设计要点
- 架构依据：[ADR-0026](../architecture/adr/0026-three-column-workbench-and-pty-terminal.md) 第 1、3、5 节与 5 项已拍板默认值、[执行计划](../exec-plans/completed/three-column-workbench-and-pty-terminal.md)。
- 渲染器选型：采用 `@xterm/xterm` 默认 DOM 渲染器配合 `@xterm/addon-fit`，不引入 `@xterm/addon-webgl`，确保在 Tauri WebView2/WKWebView、Playwright 无头 Chromium 与 Vitest jsdom 下稳定一致，无 WebGL 上下文丢失与次像素字体模糊问题，且完全满足 `default-src 'self'` CSP。
- CSS 变量防孤儿与防内联样式：`--terminal-bg`、`--terminal-fg` 在 `@theme` 映射为 `--color-terminal-bg` / `--color-terminal-fg` 供终端容器语义类 `bg-terminal-bg text-terminal-fg` 消费；全部 20 个终端变量名在 `src/features/terminal/terminal-theme.ts` 以显式字符串字面量声明并读取，满足 `frontend-hygiene.test.ts` 与 `design-guard` 零豁免通过。
- 多标签保活策略：`TerminalPane` 为当前活跃会话集内已存活终端保持 `XtermViewport` 挂载（非当前标签以 `hidden` + `inert` 挂起 `active=false`），切换标签或切会话返回时不重复重连 `terminal_attach`，关闭标签收到 `closed` 事件后卸载并中止 `AbortController`、释放 `Terminal` 实例。

## 待澄清
无。
