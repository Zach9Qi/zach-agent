---
status: proposed
updated: 2026-12-11
---

# ADR-0026 左中右三栏工作台、可扩展右侧面板与真 PTY 内置终端契约

演进 [ADR-0006](0006-ui-design-system-and-harness.md)、[ADR-0010](0010-tauri-ipc-streaming-and-window-shell.md)、[ADR-0012](0012-builtin-tools-session-workspace-and-in-stream-approval.md)、[ADR-0015](0015-streaming-tool-output-channel.md)、[ADR-0022](0022-terminal-shell-selection-and-syntax-scoped-approval.md) 与 [ADR-0024](0024-headless-agent-runtime-and-turn-outcomes.md)；配套分阶段实施计划见 [执行计划](../../exec-plans/active/three-column-workbench-and-pty-terminal.md)。

## 背景

1. **现有终端体验受限于非 TTY 管道与整行缓冲**：`crates/tool-terminal/` 当前以 `Stdio::piped()` 启动一次性子进程并注入 `CI=true`、`TERM=dumb`、`NO_COLOR=1`（[ADR-0012](0012-builtin-tools-session-workspace-and-in-stream-approval.md) 第 2 节），叠加 50 ms 合批与宿主行缓冲脱敏（[ADR-0015](0015-streaming-tool-output-channel.md) 第 4～5 节），导致工具关闭彩色与原地刷新进度条、无法保留 `cd`/环境或后台进程、人类无法在运行中直接交互输入（如 `y/n`、密码、`Ctrl+C`）。
2. **现有双栏壳层缺少承载互动工具面的固定空间**：[patterns.md](../../design/patterns.md) 第 1 节采用“左栏会话导航 + 右栏对话画布”通顶双栏，缺乏一个与对话流并列、按需展开的右侧工作区来统一承载未来的内置终端、内置浏览器与预览面板。
3. **人类已明确的核心产品诉求（2026-12-11）**：
   - 将主工作台升级为**左 / 中 / 右三栏**，右侧按需展开，统一作为后续内置终端、内置浏览器等交互工具的容器；
   - 内置终端做到与真实系统终端一致的输入输出体验（真 PTY、持续会话、彩色与原地刷新、人机协作），Agent 可以读取和操作内置终端；
   - 终端界面采用 macOS / Oh My Zsh 风格（深冷石板暗底、高对比 ANSI 配色、清爽提示符与等宽排版），同时遵守本仓 Quiet Precision 设计系统与安全基线。

## 决策

### 1. 左/中/右三栏工作台壳层与右侧按需展开工作区

- **通顶结构与窗口控制守恒**：维持“左栏通顶 + 右侧主工作面（`[data-canvas-sheet]`）贴齐窗口上、右、下边缘”的物理骨架，**中栏对话与右栏工作区共享主工作面顶部一条 `44px` 固定 `TitleBar`**。
  - **Windows / Linux**：最小化/最大化/关闭三键恒定在共享 `TitleBar` 最右端贴角热区，右栏展开、收起或拖拽调宽时三键位置零跳动，关闭键悬停红底始终贴紧窗口右上角。
  - **macOS**：原生 `Overlay` 交通灯继续嵌在左栏左上（`72px` 安全距），左栏收折时 `TitleBar` 左侧自动让出 `72px`。
  - **顶栏布局**：左侧维持会话标题与已绑定工作区微标签；`trailing` 插槽放置轻量的「右栏开关」图标按钮（`PanelRight`，悬停提示含快捷键 `Ctrl/Cmd + J`；存在运行中后台终端或待交互终端时附轻量 6px 状态点）；再右侧为 Windows/Linux 三键。
- **顶栏下方的中/右分栏几何**：
  - `TitleBar` 下方为横向 Flex 容器（`flex min-h-0 flex-1 overflow-hidden`）：
    - **中栏（对话区）**：保留唯一对话纵向滚动容器 `[data-canvas-scroll]`（含 `ChatWorkspace` 与贴底输入舱），设置硬下限 `min-w-[420px] flex-1`，确保 `e2e/layout-invariants.ts` 的 `gapBelowComposer` 与 `horizontalOverflow <= 1` 持续成立。
    - **分隔手柄**：右栏展开时渲染 `1px bg-hairline` 显式发丝线配合居中 `6px` 拖拽热区（`role="separator"`、`aria-orientation="vertical"`、支持鼠标拖拽与键盘左右微调、双击复位默认宽），指针悬停或拖动时高亮为 `bg-accent`。
    - **右栏（按需工作面板 `[data-right-pane]`）**：默认**收起**（冷启动保持双栏静谧焦点，现有双栏单测与截图零回归）。展开后默认宽 `460px`（窗口宽的 `36%–45%` 区间钳位），可调范围 `320px` 至主工作面宽度的 `65%`（同时保证中栏不低于 `420px`），用户调整后的宽度持久化于前端本地存储。
  - **窄屏防挤压规则**：默认窗口 `1280 × 800`（最小 `880 × 560`）。当窗口可用宽 `< 1040px` 且用户手动展开右栏时，自动临时收折左栏（`248px`）把空间让给中栏（`>= 420px`）与右栏（`>= 360px`）；在 `880px` 最小窗宽下仍保持零横向溢出。
  - **设置页与会话切换生命周期**：切入全页设置（`view === "settings"`）时暂隐右栏，**严禁销毁运行中的后台 PTY 会话**，返回对话页立即恢复原展开态与终端连接；切回不同对话会话时，右栏按会话维度过滤或高亮该会话关联的终端标签（详见第 2 节）。
- **可扩展模块注册表（面向终端、浏览器与后续预览）**：
  - 前端在 `src/types/ui-navigation.ts` 定义统一右栏模块标识 `RightPaneModuleId`（首期仅启用 `"terminal"`，架构接口预留 `"browser"` 与 `"preview"` 等注册位）。
  - 右栏顶部设独立 `36px` 面板头（`border-b border-hairline`）：仅当已注册且可见模块数 `>= 2` 时才显示左侧模块分段切换（遵守 [patterns.md](../../design/patterns.md) 第 2 节“不放灰置的后续版本占位项”）；首期只有终端时，面板头直接承载终端多标签条与右侧操作钮（新建、清屏、收起右栏）。

### 2. 独立 PTY 引擎与跨平台 Shell Integration（`crates/terminal-pty/`）

- **Crate 边界**：新建 `crates/terminal-pty/`（`[lints] workspace = true`、`#![forbid(unsafe_code)]`），严禁依赖 `tauri*`、`storage-sqlite`、`rusqlite`、`keyring`、`agent-runtime`、`reqwest`；供 `agent-runtime` 与 `tool-terminal` 共同依赖。
- **跨平台 PTY 托管**：引入 `portable-pty` 统一封装 Windows ConPTY 与 Unix `openpty`/`forkpty`，由 `PtyManager` 集中管理多实例 `TerminalSession`：
  - 元数据：`terminal_id`、`session_id: Option<String>`（归属对话会话，允许全局用户终端为 `None`）、`role: TerminalRole { User, Agent }`、`shell: ResolvedShell`、`cwd: PathBuf`、`cols: u16`、`rows: u16`、`status: Running | Exited(i32)`。
  - 复用 [ADR-0022](0022-terminal-shell-selection-and-syntax-scoped-approval.md) 的 `resolve_host_shell` / `ShellPreference` 探测逻辑与 `build_sanitized_env` 敏感环境变量剔除；**移除** PTY 场景下的 `CI=true`、`TERM=dumb`、`NO_COLOR=1`，改为注入 `TERM=xterm-256color`、`COLORTERM=truecolor`、`PAGER=cat`、`GIT_TERMINAL_PROMPT=0`（防分页器与 git 鉴权意外挂死）。
  - 进程树清理：沿用 Windows Job Object（`KILL_ON_JOB_CLOSE`）+ `taskkill /T /F` 与 Unix 进程组 `SIGTERM -> 200ms -> SIGKILL`；显式处理 Windows ConPTY `conhost.exe` 句柄关闭顺序，确保取消、关闭标签、删除会话与应用退出时零孤儿进程。
- **虚拟屏与 OSC 633 Shell Integration**：
  - 每个 `TerminalSession` 内嵌轻量 VT 状态机（`vt100`，默认回滚缓冲 `4_000` 行，内存有界）与 **OSC 633 命令边界解析器**（参考 VS Code 协议：`633;A` Prompt 开始、`633;B` Prompt 结束、`633;C` 命令开始、`633;D;<exitCode>` 命令结束与退出码、`633;E;<cmd>` 命令行、`633;P;Cwd=<path>` 工作目录变更）。
  - 为 `pwsh`、`Windows PowerShell 5.1`、`Git Bash`、`bash`、`zsh` 提供内置极简 Shell Integration 初始化脚本：
    - **Agent 托管终端（`role: Agent`）**：默认不加载用户 rc（保可预期性与安全），注入 OSC 633 钩子与清爽的 Oh My Zsh 风格提示符（`➜ <basename> `，支持按上条退出码变色）。
    - **用户自建终端（`role: User`）**：按平台惯例加载用户登录/交互配置并在最后附加 OSC 633 钩子，用户既可保留自己的 `zsh`/`pwsh` 主题，又可被 Agent 精准定位最近命令边界与 `cwd`。
  - 当某 shell（如回退 `/bin/sh`）或全屏 TUI 无法发射 OSC 633 时，自动降级为“基于空闲静默阈值 + 虚拟屏可见帧”读取，不阻断核心使用。

### 3. 双轨流传输、转义序列白名单与脱敏边界

- **展示轨（低延迟，面向前端 `xterm.js`）**：
  - PTY 读线程每 **16 ms** 或满 **8 KiB** 合批推送字节流（对齐 60 Hz 帧率），单条命令/会话输出受背压与有界缓冲保护，不阻塞 PTY 读取。
  - **转义序列安全白名单过滤**：在 Rust 侧过滤后再下发前端——仅放行 SGR（颜色/字体样式）、基础 CSI（光标移动、清屏、滚动区）与可打印 UTF-8；**一律剥离** OSC 52（剪贴板读写）、OSC 0/2 恶意窗口操控、未白名单化的 OSC 8 超链接（仅可放行 `http/https/file` 或默认关闭）以及会诱导前端自动向 stdin 回注按键的设备查询响应（DA/DSR 回注在前端 `xterm.js` 侧亦禁用）。
  - **实时脱敏与逐字丝滑的边界**：展示轨优先保证真终端逐字/原地进度刷新体验（不做阻塞换行的整行缓存）；同时对完整可见屏幕/模型轨实行 100% 严格脱敏（见下条）。若人类选择“屏幕亦严格零泄露”，可启用行级过滤模式（见“待人类拍板项”）。
- **模型与审计轨（零泄露，面向 LLM 与 SQLite Trace）**：
  - 发给模型的 `ToolOutput`、写入 `TraceEntry` 的工具出参，以及 `terminal_read` 返回的终端快照，一律从 Rust 侧 `vt100` 虚拟屏提取**纯文本**（剥离全部 ANSI 转义码、折叠 `\r` 原地覆写，上限 `64 KiB` UTF-8 安全截断），再经 `security_redact::redact_text` 统一脱敏。
  - **人类敏感击键隔离**：用户通过前端敲入 PTY 的原始输入（如 `sudo` 密码、交互式 token）直写 PTY master，**严禁落盘、严禁写进 Trace、严禁回传模型**；程序关闭终端回显（`ECHO` off）时，虚拟屏本身也不会留存明文。

### 4. Agent 终端工具集演进、审批边界与 IPC 契约

- **审批防线与人机权限隔离（核心不变量）**：
  - Agent 发起命令前继续严格经过 `ApprovalPolicyEngine` + `command-guard`（沿用 [ADR-0022](0022-terminal-shell-selection-and-syntax-scoped-approval.md) 按 `ShellKind` 语法复检、高危基线与安全前缀白名单）。
  - **禁止 Agent 拥有自由写入 stdin 工具**：任意键盘字节写入命令 `terminal_write_input` 仅限前端人类 UI 调用（独立 Tauri command），杜绝模型先通过一条无害命令（如 `python`）拿到审批后再偷偷往 stdin 灌危险指令。
- **Agent 工具集（无头 SPI 层）**：
  1. `terminal_exec`（演进）：入参 `command`、`cwd?`、`timeout_ms?`、`terminal_id?`、`background?: bool`。优先在当前会话的 `Agent` 托管 PTY 中执行（可复用持久 `cwd` 与环境变量）；通过 OSC 633 精确等待命令结束并取退出码；若指定 `background: true` 或命令超时仍在运行（如 dev server / 等待人工输入），**不直接强杀**，而是返回 `status: running` + `terminal_id` + 脱敏后的当前屏幕可见文本，引导用户在右栏接管或由 Agent 后续继续观测。原无 PTY 测试/无头环境保留受控降级或由 `PtyManager` 统一提供。
  2. `terminal_list`（新增，只读、`SessionAlwaysScope::ToolName`）：列出当前会话关联的终端元数据（`terminal_id`、`role`、`shell`、`cwd`、`status`、最近命令摘要），不含敏感输出。
  3. `terminal_read`（新增，只读）：入参 `terminal_id`、`lines?: integer`（默认 `80`，上限 `400`），返回对应终端 `vt100` 虚拟屏最近 N 行脱敏纯文本及运行态。读取 `Agent` 终端可按工作区内只读策略放行；读取 `User` 自建终端默认需经审批（防静默读取用户手工查看的敏感内容）。
  4. `terminal_interrupt`（新增）：入参 `terminal_id`、`force?: bool`，向指定 `Agent` 托管终端发送 `Ctrl+C`（`\x03`）或强杀当前前台进程树；禁止中断 `User` 自建终端。
- **无头运行时与 Tauri IPC 命令（演进 [ADR-0024](0024-headless-agent-runtime-and-turn-outcomes.md)）**：
  - `ChatRuntime` 持有 `Arc<PtyManager>`，在 `delete_session`、应用退出和 `set_session_workspace` 变更时按规则清理或同步托管终端。
  - 新增 6 项 Tauri IPC 命令（同步登记 `capabilities/default.json` 最小权限与黄金契约测试）：
    - `terminal_create(TerminalCreateInput { sessionId?, cwd?, role }) -> TerminalSessionDto`
    - `terminal_attach(TerminalAttachInput { terminalId }, onData: Channel<TerminalStreamEvent>) -> TerminalSnapshotDto`（先下发当前脱敏/过滤后的虚拟屏回放快照，再续接实时字节块与状态变更事件：`data` / `cwd_changed` / `command_state` / `exited`）
    - `terminal_write_input(TerminalWriteInput { terminalId, data }) -> ()`（仅人类 UI 调用，限单次写入上限防滥用）
    - `terminal_resize(TerminalResizeInput { terminalId, cols, rows }) -> ()`
    - `terminal_close(TerminalCloseInput { terminalId }) -> ()`
    - `terminal_list_sessions(TerminalListInput { sessionId? }) -> Vec<TerminalSessionDto>`

### 5. 前端内置终端 UI 与 macOS Zsh 风格视觉规范

- **渲染引擎**：前端引入 `@xterm/xterm` 与 `@xterm/addon-fit`（按需 `@xterm/addon-webgl` 并对 WebGL 上下文丢失自动回退 Canvas/DOM 渲染器）；所有资源本地打包，完全兼容 `src-tauri/tauri.conf.json` 的 `default-src 'self'` CSP。
- **macOS Zsh 风格视觉与语义 Token 约束**：
  - 在 `src/styles.css` 统一新增终端语义变量组（`--terminal-bg`、`--terminal-fg`、`--terminal-cursor`、`--terminal-selection` 与 `--terminal-ansi-0`..`--terminal-ansi-15`），亮色与两份暗色块严格配对（满足 `src/test/design-tokens.test.ts` 与 `frontend-hygiene.test.ts` 零孤儿变量守卫），禁止组件内写散装硬编码色值。
  - 视觉风格还原目标截图：冷暗石板终端底面（`#232632` 左右，与本仓暗色冷石板 `#161920` / `#1D212B` 协调）、高对比柔和 ANSI 配色（翠绿箭头与可执行命令、青色路径、紫蓝目录名、柔和灰白常规文本），默认等宽字体栈 `"SF Mono", "JetBrains Mono", "Cascadia Mono", ui-monospace, Menlo, Consolas, monospace`，`13px` 字号、`1.5` 行高；默认终端视口采用与系统终端一致的暗色精密质感（或在亮色模式下提供柔和苹果 Terminal 浅色配对，见“待人类拍板项”）。
  - **右栏终端交互细节**：
    - 面板头支持多标签切换（标签显示图标、目录/shell 简名、运行中青瓷呼吸点、`Agent` / `用户` 角色区分与悬停关闭钮）、新建用户终端（`+`）、清屏与收起右栏；
    - 键盘快捷键：`Ctrl/Cmd + J` 展开/收起右栏，`Ctrl/Cmd + Shift + '` 新建终端；焦点在 `xterm.js` 内时优先把 `Ctrl+C`、`Escape`、方向键交给终端，避免误触发对话停止快捷键；
    - **与对话时间轴双向联动**：时间轴里的 `terminal_exec` 卡片保留紧凑预览（不再塞双层小滚动盒，高度与贴底改用 `useLayoutEffect` 消除闪跳），并在行尾/展开头提供「在终端中查看」按钮——点击后自动展开右栏并聚焦对应 `terminal_id`，支持直接接管输入或观察后台日志。
    - 浏览器预览模式（`!isTauriDesktop()`）：右栏面板骨架与模块切换可正常预览，终端区域展示克制空态提示，不调用任何 Tauri 命令。

### 6. 右侧工作区面向内置浏览器等后续模块的扩展契约

- 右栏壳层（`src/features/right-pane/`）按模块注册表解耦，仅负责容器宽度、拖拽分隔、模块头与活跃模块切换，严禁耦合具体终端或浏览器业务逻辑（遵守 [ADR-0003](0003-layering-enforcement.md) 前端 `features` 间零互导规则，由 `src/app/` 组装插槽）。
- 为后续内置浏览器预留两个关键架构前提，避免后期返工：
  1. 右栏主视口容器向外暴露稳定 `DOMRect`（`ResizeObserver`），以便未来浏览器采用 **Tauri 2 原生子 Webview（`tauri::WebviewBuilder` 贴合右栏几何边界）** 挂载外部网页，而不必放宽主窗口 CSP 去嵌不安全的 `<iframe src="https://...">`；
  2. 右栏模块状态机支持“后台保活 / 前台挂起”语义（切换 `终端 ↔ 浏览器` 时双方会话与状态均不销毁）。

## 备选方案与放弃原因

- **备选 A：保留普通管道，仅做前端美化与缩减 50 ms 合批**：无法让 `vitest`/`cargo`/`bun` 启用 TTY 色彩与原地进度条，无法支持交互输入与持久 shell，不能满足“和真终端体验一致 + 后续 Agent 操作内置终端”的目标。
- **备选 B：三栏各自独立顶栏，右栏展开时把 Windows 三键动态搬家到右栏**：拖拽宽、展开/收起动画与窄屏切态会导致窗口三键左右跳动，且右栏面板头按钮易与三键冲突；改为中右共享一条 `44px` 顶栏更稳健。
- **备选 C：允许 Agent 直接调用 `terminal_write_input` 向运行中终端灌任意字符**：会绕过 `ApprovalPolicyEngine` 与 `command-guard`（先批无害 REPL 再注入破坏命令）；拆分为“人类独占自由写键 + Agent 受审批命令执行/只读查看/受控中断”守住安全基线。
- **备选 D：主窗口放宽 CSP 用 `<iframe>` 承接未来内置浏览器**：大量站点设 `X-Frame-Options` / `frame-ancestors` 拒绝被嵌，且降低主窗口安全边界；预留容器几何坐标给 Tauri 2 原生子 Webview 更彻底。

## 后果（好的和坏的）

- **好的**：终端输入输出与真实系统终端一致（彩色、原地进度、交互输入、持久环境、后台服务）；右栏一次性建立可扩展的三栏工作台骨架，后续接入内置浏览器无需再改顶层窗口壳与窗口三键物理；Agent 获得读/控内置终端闭环的同时守住审批、脱敏与进程树清理基线。
- **坏的**：引入 `portable-pty`、`vt100`（Rust）与 `@xterm/xterm`、`@xterm/addon-fit`（前端）依赖，包体积与跨平台 ConPTY 测试维护成本上升；PTY 天然合并 `stdout`/`stderr`，不再区分两段独立输出；OSC 633 需覆盖 5 种 shell 并维护无集成降级路径。

## 如何机械地守住这个决策

- **依赖与零 `unsafe` 守卫**：`src-tauri/tests/workspace_layering/` 纳管 `crates/terminal-pty`，断言其 `lints.workspace = true`、`#![forbid(unsafe_code)]`，且传递闭包不含 `tauri*`/`storage-sqlite`/`rusqlite`/`keyring`/`agent-runtime`；`eslint.config.js` `boundaries/*` 锁定 `right-pane`、`terminal`、`chat` 三个 feature 互不导入。
- **布局与视觉守卫**：`e2e/smoke.spec.ts` 与 `e2e/layout-invariants.ts` 扩展三栏展开/收起、`1280×800` 与 `880×560` 视口下 Windows 三键贴角、零横向溢出与输入舱底距不变量；`design-tokens.test.ts`、`frontend-hygiene.test.ts` 与 `design-guard` 锁死终端语义 Token 亮暗配对与零硬编码色值。
- **安全与进程清理守卫**：`crates/terminal-pty` 集成测试覆盖 Windows（pwsh / PS 5.1 / Git Bash）与 Unix（bash / zsh）的 OSC 633 退出码/目录追踪、OSC 52 与控制序列过滤、`vt100` 纯文本脱敏、以及取消/关闭标签后零孤儿进程（含 `conhost.exe`/孙进程）；`src-tauri/tests/{config_contract.rs,ipc_contract/}` 与 `ipc-golden-contract.test.ts` 锁死新增 IPC 命令最小权限与 DTO 契约。

## 待人类拍板项

下列 4 项均给出推荐默认值；新会话开工前可直接沿用推荐值或按人类回复修订并定稿：

1. **亮色主题下的终端底色**：推荐**默认保持冷暗石板终端面（与截图一致，亮/暗应用主题下均清晰耐看）**，还是跟随应用主题切浅色终端面（或提供开关）？
2. **Agent 读取“用户自建终端”的默认权限**：推荐**默认 `Ask`（需要审批）**，读取 Agent 自己开的托管终端默认放行（工作区内）；是否接受？
3. **Agent 运行终端命令时是否自动展开右栏**：推荐**默认不强行弹开（顶栏图标亮呼吸点提示，点击时间轴或顶栏一键展开；当命令疑似等待人工交互输入时再轻提示引导展开）**，还是每次跑终端命令都自动滑出右栏？
4. **终端标签归属策略**：推荐**按当前对话会话隔离关联的 Agent 终端标签（切会话自动切换视角，后台运行不中断），用户自建终端支持全局常驻或跟随当前工作区**；是否符合你的日常使用习惯？
