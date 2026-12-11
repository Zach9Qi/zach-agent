---
status: accepted
updated: 2026-12-11
---

# ADR-0026 左中右三栏工作台、可扩展右侧面板与真 PTY 内置终端契约

演进 [ADR-0006](0006-ui-design-system-and-harness.md)、[ADR-0010](0010-tauri-ipc-streaming-and-window-shell.md)、[ADR-0012](0012-builtin-tools-session-workspace-and-in-stream-approval.md)、[ADR-0015](0015-streaming-tool-output-channel.md)、[ADR-0022](0022-terminal-shell-selection-and-syntax-scoped-approval.md) 与 [ADR-0024](0024-headless-agent-runtime-and-turn-outcomes.md)；配套分阶段实施计划与愿景同步清单见 [执行计划](../../exec-plans/completed/three-column-workbench-and-pty-terminal.md)。

## 背景

1. **现有终端受限于非 TTY 管道与整行缓冲**：`crates/tool-terminal/` 当前以 `Stdio::piped()` 启动一次性子进程并注入 `CI=true`、`TERM=dumb`、`NO_COLOR=1`（[ADR-0012](0012-builtin-tools-session-workspace-and-in-stream-approval.md) 第 2 节），叠加 50 ms 合批与宿主行缓冲脱敏（[ADR-0015](0015-streaming-tool-output-channel.md) 第 4～5 节），导致工具关闭彩色与原地刷新进度条、无法保留持久环境或后台进程、人类无法在运行中直接交互输入（`y/n`、密码、`Ctrl+C`）。
2. **现有双栏壳层缺少承载互动工具面的固定空间**：[patterns.md](../../design/patterns.md) 第 1 节与 [vision.md](../../product/vision.md) 原定“左栏导航 + 右栏对话画布”通顶双栏，需演进为可按需展开的右侧工作区，统一承接内置终端及后续内置浏览器、预览面板（全部落地后同步修订 [vision.md](../../product/vision.md) 与 [patterns.md](../../design/patterns.md)）。
3. **人类已明确的核心产品诉求（2026-12-11）**：
   - 将主工作台升级为**左 / 中 / 右三栏**，右侧按需展开，统一承载内置终端与后续内置浏览器等交互面；
   - 内置终端做到与真实系统终端一致的输入输出体验（真 PTY、持续会话、彩色与原地刷新、人机协作），Agent 可按安全边界读取和操作内置终端；
   - 终端界面采用 macOS / Oh My Zsh 风格（跟随应用主题切换亮/暗终端面：亮色主题用高对比浅色终端面、暗色主题用冷暗石板终端面，配清爽提示符与等宽排版），同时遵守本仓 Quiet Precision 设计系统与安全基线。

## 决策

### 1. 统一底座顶栏、等高独立嵌面与双停靠可扩展工作区

- **统一 `40px` 底座顶栏与窗口控制守恒**：窗口外框与顶栏统一使用 `bg-surface-sidebar`，顶栏位于所有工作嵌面之外，使左导航、中对话与右侧/底部工作面板站在同一水平起点，彻底消除主顶栏与面板头叠层错位及重复收起按钮：
  - **Windows / Linux**：最小化/最大化/关闭三键（`44×40px`）恒定在统一顶栏最右端贴角 `0px` 热区，工作面板展开/收起、拖拽调宽调高与切入设置页均零跳动。
  - **macOS**：原生 `Overlay` 交通灯恒嵌在统一顶栏左上角，左侧固定预留 `72px` 安全距（侧栏展开/收折及设置页一致）。
  - **顶栏布局**：左端（展开态定宽 `220px` 与左栏对齐）放品牌徽标与侧栏收折/展开开关；中部放会话标题与已绑定工作区微标签；右侧放**唯一**工作面板开关（`Ctrl/Cmd + J`，随停靠方位切 `PanelRight` / `PanelBottom` 并附活跃 6px 呼吸点，无模块时不渲染入口）；最右侧为 Windows/Linux 三键。
- **等高嵌面几何、右侧/底部双停靠与零溢出钳位**：
  - 记窗口宽 `W`、高 `V`、左栏宽 `L = sidebarOpen ? 220 : 0`、统一顶栏高 `40px`、外缝 `G = 6px`、嵌面间拖拽缝 `P = 8px`、中栏硬下限 `M_min = 420px` / `M_h_min = 240px`、右停靠硬下限 `R_min = 320px`、底停靠硬下限 `B_min = 160px`。
  - 统一顶栏下方为左栏与嵌面工作舞台 `[data-workbench-stage]`：主对话嵌面 `[data-canvas-sheet]`（`rounded-sm bg-surface-canvas shadow-sheet`）内嵌唯一对话纵向滚动容器 `[data-canvas-scroll]`；嵌面间以 `8px` 底座缝隙作为拖拽手柄（`role="separator"`，悬停/聚焦/拖动点亮居中 `2px` `bg-accent` 细条，支持指针拖动、键盘微调与双击复位）；工作面板 `[data-right-pane]`（独立 `rounded-sm shadow-sheet` 嵌面）冷启动默认**收起**，支持**右侧并排**与**底部宽幅**一键切换并持久化方位、偏好宽（默认 `480px`）与偏好高（默认 `260px`）。
  - **动态二次钳位**：右停靠可用宽 `S = W - (sidebarOpen ? 220 + 6 : 12)`，渲染宽按 `clamp(preferredWidth, min(320, upper), min(floor(S * 0.65), S - 420 - 8))`；底停靠可用高 `H = V - 40 - 6`，渲染高按 `clamp(preferredHeight, min(160, upper), min(floor(H * 0.60), H - 240 - 8))`。
  - **窄屏双向互斥（仅右停靠，阈值 `W < 1320px`）**：右停靠三栏仅在 `W >= 1320px` 并存；当 `dock === "right"` 且 `W < 1320px` 时左栏与右栏严格互斥：① 展开右栏或从底停靠切回右停靠时自动收折左栏；② 右栏已展开且窗口拖窄跨过 `1320px` 时自动收折左栏；③ `W < 1320px` 且右栏展开态下点击顶栏「展开侧栏」时自动互斥收起右栏。**底部停靠在任意窗宽（含 `880 × 560`）下均与左栏和平并存**，严格保证整窗与 `[data-canvas-sheet]` 零横向溢出且 Windows 关闭键贴角 `<= 0.5px`。
- **设置页隐藏保活与可扩展模块注册表**：
  - 对话主工作台与工作面板在切入设置页时以 `hidden` + `inert` 常驻隐藏挂载，**绝不卸载 `@xterm/xterm` 实例或断开终端 `Channel`**，返回对话页立即恢复原展开态与连接。
  - 前端在 `src/types/ui-navigation.ts` 定义统一模块标识 `RightPaneModuleId` 与停靠方位 `WorkbenchPaneDock`（首期启用 `"terminal"`，接口预留 `"browser"` / `"preview"` 扩展位）；面板顶部设 `36px` 与主体同底色的一体化面板头，仅当模块 `>= 2` 时渲染模块切换段，最右仅放停靠方位切换钮（不重复渲染收起按钮）。

### 2. 独立 PTY 引擎与跨平台 Shell Integration（`crates/terminal-pty/`）

- **Crate 边界**：新建 `crates/terminal-pty/`（`[lints] workspace = true`、`#![forbid(unsafe_code)]`），供 `agent-runtime` 与 `tool-terminal` 共同依赖；**生产依赖闭包严禁包含** `approval-policy`、`tool-fs`、`tool-terminal`、`tauri*`、`wry`、`tao`、`zach-agent`、`storage-sqlite`、`rusqlite`、`keyring`、`agent-runtime`、`reqwest`（对齐 `G-01` 依赖闭环守卫）。
- **跨平台 PTY 托管**：引入 `portable-pty` 封装 Windows ConPTY 与 Unix `openpty`/`forkpty`，由 `PtyManager` 集中管理多实例 `TerminalSession`：
  - 元数据：`terminal_id`、`session_id: Option<String>`（`Agent` 终端必填，`User` 终端可绑定会话或为全局 `None`）、`role: TerminalRole { User, Agent }`、`shell: ResolvedShell`、`cwd: PathBuf`（随 OSC 633 同步更新并记录可信度）、`cols: u16`、`rows: u16`、`command_state: Idle | Running { command_id, nonce, started_at_ms } | Exited(i32)`。
  - **环境变量按角色区分**：`Agent` 与 `User` 终端均复用 [ADR-0022](0022-terminal-shell-selection-and-syntax-scoped-approval.md) 的 shell 探测与 `build_sanitized_env` 敏感键剔除，并注入 `TERM=xterm-256color`、`COLORTERM=truecolor`（不再注入 `CI=true`/`TERM=dumb`/`NO_COLOR=1`）；但 `PAGER=cat` 与 `GIT_TERMINAL_PROMPT=0` **仅注入 `role: Agent` 托管终端**，`role: User` 保留用户原生分页器与 git 交互认证体验。
  - **进程树与 ConPTY 清理**：沿用 Windows Job Object（`KILL_ON_JOB_CLOSE`）+ `taskkill /T /F` 与 Unix 进程组 `SIGTERM -> 200ms -> SIGKILL`；显式控制 ConPTY 伪控制台句柄关闭与排空顺序，保证取消、关闭标签、删会话与退出时无 `conhost.exe` 或孙进程残留。
- **虚拟屏与抗伪造 OSC 633 Shell Integration**：
  - 每个 `TerminalSession` 内嵌 `vt100` 虚拟终端状态机（回滚上限 `4_000` 行）与 **OSC 633 命令边界解析器**（`633;A/B` Prompt 起止、`633;C` 命令开始、`633;D;<exitCode>;<nonce>` 命令结束与退出码、`633;E;<cmd>` 命令行、`633;P;Cwd=<path>` 工作目录变更）。
  - **抗子进程伪造边界**：宿主在 `Agent` 终端执行每条命令前生成单次随机 `nonce`（存于 shell 私有变量且在发送结束后立即清除，不暴露给模型输出），仅校验匹配当前 `nonce` 的 `633;D` 并结合前景进程组状态确认回到 `Idle`，防止子进程自行打印 `\x1b]633;A\x07` 伪造空闲状态。
  - 为 `pwsh`、`Windows PowerShell 5.1`、`Git Bash`、`bash`、`zsh` 提供内置初始化脚本：`Agent` 终端不加载用户 rc，注入 OSC 633 钩子与 Oh My Zsh 风格提示符（`➜ <basename> `）；`User` 终端加载用户配置后追加 OSC 633 钩子；无法发射 OSC 633 的 shell 或全屏 TUI 自动降级为虚拟屏可见帧读取（且将 `cwd` 标记为不可信）。

### 3. 双轨流传输、转义序列白名单与脱敏边界

- **展示轨（面向前端 `xterm.js`）与 `seq` 原子订阅**：
  - PTY 读线程每 `16 ms` 或满 `8 KiB` 合批写入会话状态。每个 `TerminalSession` 在同一互斥锁内递增单调 `seq: u64`、推进 `vt100` 并向已挂载订阅者广播 `TerminalStreamEvent { seq, ... }`；`terminal_attach` 在同一锁内登记 `Channel` 并截取 `TerminalSnapshotDto { terminalId, seq, cols, rows, replayAnsi }`，随后严格仅转发 `event.seq > snapshot.seq` 的事件，彻底消除并发丢字节与重复回放。
  - `replayAnsi` 由 Rust 侧 `vt100::Screen::contents_formatted()` 生成并过同一转义白名单（保留色彩与布局）；实时展示轨按已拍板方案走逐字低延迟渲染以保障彩色与原地进度条，模型与 Trace 轨由 `vt100` 纯文本统一脱敏。
- **转义序列安全白名单与 Rust 侧 `CSI 6 n` 代答**：
  - Rust 侧过滤后再发前端，精确放行：① C0 安全子集（`\r` 原地进度刷新、`\n`、`\b` 退格、`\t`、`\x07`）；② SGR（色彩/字形）与标准 CSI（光标移动、清屏/清行、滚动区）；③ 显式枚举的 DEC 私有模式 CSI（`?25h/l` 光标显隐、`?1049h/l` 与 `?47h/l` 全屏 TUI 备用缓冲区、`?2004h/l` 括号粘贴、`?1h/l` 应用光标键、`?7h/l` 自动换行）；④ 基础非 CSI ESC（`ESC 7`/`8` 保存恢复光标、`ESC M` 逆向换行、`ESC =`/`>`）。
  - **显式剥离**：OSC 52（剪贴板读写）、OSC 0/1/2（窗口标题操控）、DCS/APC/PM 私有指令及白名单外序列；**OSC 8 超链接默认关闭，即使开启也仅允许 `http://` 与 `https://`，严禁 `file://`**（与 `src-tauri/capabilities/default.json` 及 `config_contract.rs` 的 `opener` 最小权限严格一致）。
  - **禁用前端自动回注 + Rust 代答 DSR**：前端 `xterm.js` 禁用任何终端查询响应自动写回 stdin；Rust 侧拦截 `CSI 6 n`（光标位置查询）并按 `vt100` 当前坐标有界代答 `ESC[<row>;<col>R`，消除 `bash`/`zsh`/`PSReadLine`/`vim` 启动等待卡顿且零前端按键注入面。
- **模型与审计轨（零泄露）**：
  - 发给模型的 `ToolOutput`、写入 SQLite Trace 的出参以及终端读取工具的返回值，均由 `vt100` 提取纯文本（剥离全部转义码、折叠 `\r` 原地覆写，上限 `64 KiB` UTF-8 安全截断）并统一经 `security_redact::redact_text` 脱敏。
  - **人类敏感击键隔离**：前端敲入 PTY 的原始字节直写 PTY master，严禁落盘、严禁写进 Trace、严禁回传模型；密码输入（`ECHO` off）亦不会留存在 `vt100` 屏幕中。

### 4. Agent 终端工具集演进、审批边界与 IPC 契约

- **审批红线与持久 `cwd` 二次校验（防绕过、防忙碌注入、守 `G-01`/`G-11`）**：
  - **持久 `cwd` 重评**：当 `terminal_exec` 省略 `cwd` 复用持久 `Agent` PTY 时，宿主在进入无状态 `ApprovalPolicyEngine::evaluate` 之前，必须将目标 PTY 当前可信规范化 `cwd` 投影为有效 `cwd` 送入路径与禁用模式复检（命中 `OutsideWorkspace` 或 `denied_path_patterns` 按既有规则升格高危或拒绝）；若持久 PTY 的 `cwd` 不可信/未就绪，按 `Unresolvable` 高危处理或强制重置回 `workspace_root`，彻底堵死 `cd ..` / `cd secrets` 后省略 `cwd` 绕过沙箱。
  - **忙碌 PTY 绝对禁写**：目标 `Agent` PTY 处于 `Running` 态时，严禁写入新命令——显式传入忙碌 `terminal_id` 直接返回业务错误；省略 `terminal_id` 时自动分配新空闲 `Agent` PTY（每会话上限 4 个）。
  - **自由写键人类独占**：`terminal_write_input` 仅作为人类前端 Tauri command 暴露，Agent 侧绝不注册任意 stdin 写入工具。
  - **按安全语义拆分工具名（保持 `ApprovalPolicyEngine` 无状态与零硬编码）**：为避免在无状态引擎或 `SessionApprovalHook` 里按 `terminal_id` 查 `PtyManager` 违反 `G-01`/`G-11`，将读取拆为独立工具并统一登记至 `BuiltinToolDefaultsDto` / `CONTROLLED_BUILTIN_TOOLS`：
    1. `terminal_exec`（演进）：入参 `command`、`cwd?`、`timeout_ms?`、`terminal_id?`、`background?: bool`。执行期硬校验 `session_id == 当前会话 && role == Agent`（传入 `User` 或跨会话 `terminal_id` 一律拒）；通过带 `nonce` 的 OSC 633 精确等待完成；`background: true` 或超时未退出时保持运行并返回 `ToolOutput { is_error: false }`，约定状态头 `running: terminal_id=<id>\n<脱敏后的当前屏幕纯文本>`（同步扩展 `src/features/chat/timeline/terminal-output.ts` 解析，并继续复用 [ADR-0015](0015-streaming-tool-output-channel.md) `ToolOutputDelta` 驱动时间轴紧凑预览）。
    2. `terminal_list`（新增，只读、`ToolPolicyMetadata::pure(SessionAlwaysScope::ToolName)`，默认 `WorkspaceBoundary::Any` 放行）：仅返回当前会话的 `Agent` 终端及当前会话关联/全局 `User` 终端元数据，严禁暴露其他对话会话终端。
    3. `terminal_read`（新增，只读、`ToolPolicyMetadata::pure(SessionAlwaysScope::ToolName)`，默认 `WorkspaceBoundary::Any` 放行）：入参 `terminal_id`、`lines?`（默认 `80`，上限 `400`），执行期硬校验仅允许读取 `session_id == 当前会话 && role == Agent` 终端，返回 `vt100` 脱敏纯文本与运行态。
    4. `terminal_read_user`（新增，只读、`ToolPolicyMetadata::pure(SessionAlwaysScope::Disabled)`，默认 `Ask` 且**禁止升级为会话“始终允许”**）：入参同上，执行期硬校验仅允许读取当前会话关联或全局 `User` 终端（禁跨其他会话），返回脱敏纯文本。
    5. `terminal_interrupt`（新增、`ToolPolicyMetadata::pure(SessionAlwaysScope::ToolName)`，登记至 `CONTROLLED_BUILTIN_TOOLS`，`BuiltinToolDefaultsDto` 默认 `WorkspaceBoundary::Any` 放行）：入参 `terminal_id`、`force?: bool`，仅允许中断 `session_id == 当前会话 && role == Agent` 终端，严禁中断 `User` 或跨会话终端。
- **无头运行时生命周期与 IPC 契约（演进 [ADR-0024](0024-headless-agent-runtime-and-turn-outcomes.md)）**：
  - `ChatRuntime` 持有 `Arc<PtyManager>`，显式覆盖四类生命周期：① `rewind_session` 在文件还原前终止当前会话全部活跃 `Agent` PTY（防后台进程与文件快照回滚竞态写盘）；② `delete_session` 终止该会话全部 `Agent` PTY，并将绑定该会话的 `User` PTY 解绑为全局（`session_id = None`）不强杀用户进程；③ `set_session_workspace` 变更后后续 `Agent` 命令切换/新建目标工作区 PTY；④ `src-tauri/src/lib.rs` 注册 `RunEvent::Exit` 显式调用 `PtyManager::shutdown_all()`。
  - 新增 7 项 Tauri IPC 命令（同步登记 `capabilities/default.json`、`config_contract.rs` 与双端黄金契约；继续遵守 [ADR-0010](0010-tauri-ipc-streaming-and-window-shell.md) 禁用全局 `core:event:*`）：
    - `terminal_create(TerminalCreateInput { sessionId?, cwd? }) -> TerminalSessionDto`（前端固定仅创建 `role: User`，服务端强校验 `cwd` 有效且无 `\0`）
    - `terminal_attach(TerminalAttachInput { terminalId }, onData: Channel<TerminalStreamEvent>) -> TerminalSnapshotDto`
    - `terminal_watch_status(onStatus: Channel<TerminalRegistryEvent>) -> Vec<TerminalSessionDto>`（推送终端创建、状态/目录变化、疑似待交互与退出事件，驱动顶栏 6px 指示点与多标签实时同步）
    - `terminal_write_input(TerminalWriteInput { terminalId, data }) -> ()`（人类 UI 独占，单次写入限 `16 KiB`）
    - `terminal_resize(TerminalResizeInput { terminalId, cols, rows }) -> ()`
    - `terminal_close(TerminalCloseInput { terminalId }) -> ()`
    - `terminal_list_sessions(TerminalListInput { sessionId? }) -> Vec<TerminalSessionDto>`
  - 对话流事件 `ChatStreamEvent` 新增 `ToolTerminalBound { stepIndex, toolUseId, terminalId }`，使运行中 `terminal_exec` 卡片立刻绑定对应终端以支持「在终端中查看/接管」。

### 5. 前端内置终端 UI、macOS Zsh 风格视觉与后续浏览器预留

- **终端渲染与语义 Token**：前端引入 `@xterm/xterm` 与 `@xterm/addon-fit`（按需 `@xterm/addon-webgl` 带 Canvas/DOM 自动回退），全本地资源打包兼容 `default-src 'self'` CSP。在 `src/styles.css` 新增配对的 `--terminal-bg` / `--terminal-fg` / `--terminal-cursor` / `--terminal-selection` 与 `--terminal-ansi-0..15` 变量（同步写入亮色与两份暗色块，受 `design-tokens.test.ts` 与 `frontend-hygiene.test.ts` 锁定），跟随应用主题呈现浅色/暗色双态 macOS Oh My Zsh 风格（亮色主题采用浅色石板底 + 深色高对比 ANSI 配色，暗色主题采用冷暗石板底 + 亮色高对比 ANSI 配色），采用 `"SF Mono", "JetBrains Mono", "Cascadia Mono", ui-monospace, Menlo, Consolas, monospace`（`13px` / `1.5` 行高）。
- **交互与时间轴联动**：右栏支持多标签、新建/清屏/关闭、`ResizeObserver` 同步 `cols/rows`；焦点在 `xterm.js` 内时优先向终端投递 `Ctrl+C`、`Escape` 与方向键，不误触发对话停止；时间轴 `terminal_exec` 卡片改用 `useLayoutEffect` 贴底并支持一键「在终端中查看/接管」聚焦对应标签；浏览器预览模式（`!isTauriDesktop()`）展示克制空态，不调用 Tauri 命令。
- **未来内置浏览器扩展契约**：`src/features/right-pane/`、`src/features/terminal/` 与 `src/features/chat/` 严格零互导（由 `src/app/` 组装插槽）；右栏内容视口容器通过 `ResizeObserver` 暴露稳定 `DOMRect`，供后续内置浏览器以 **Tauri 2 原生子 Webview（`tauri::WebviewBuilder`）** 挂载外部页面，无需放宽主窗口 CSP 嵌入 `<iframe>`；模块切换保持“后台保活 / 前台挂起”。

## 备选方案与放弃原因

- **保留普通管道仅优化前端**：无法启用真 TTY 彩色/原地进度、持久环境与人工交互输入。
- **三栏各自独立顶栏并动态搬迁 Windows 三键**：展开/收起与拖拽宽会导致三键移位且与右栏面板头拥挤；改为中右共享 `44px` 顶栏。
- **单工具 `terminal_read` 在审批引擎内查 `PtyManager` 区分角色**：破坏 `ApprovalPolicyEngine` 无状态契约并违反 `G-01`/`G-11`；拆为 `terminal_read`（仅 `Agent`）与 `terminal_read_user`（仅 `User`、禁 `always`）彻底解耦。
- **主窗口放宽 CSP 用 `<iframe>` 承接内置浏览器**：多数网页拒绝被嵌且弱化主窗口安全边界；改由右栏几何坐标挂载 Tauri 2 原生子 Webview。

## 后果（好的和坏的）

- **好的**：终端输入输出体验与系统终端一致；右栏一次性提供可扩展的三栏工作台骨架，后续接入浏览器不改顶层壳与窗口三键物理；Agent 读写与操控终端全链路守住工作区沙箱、忙碌禁写、跨会话隔离与脱敏底线。
- **坏的**：新增 `portable-pty`、`vt100` 与 `@xterm/xterm` 依赖，跨平台 ConPTY 集成与 5 种 shell OSC 633 维护成本上升；PTY 天然合并 `stdout`/`stderr`；工具清单新增 4 项工具需同步更新策略默认配置与双端黄金契约。

## 如何机械地守住这个决策

- **依赖与零 `unsafe` 守卫**：`src-tauri/tests/workspace_layering/dep_closures.rs` 的 `workspace_base_and_tool_crate_prod_closures_are_clean` 新增 `terminal-pty` 独立禁依闭包断言（含 `approval-policy`/`tool-*`/`tauri*`/`wry`/`tao`/`zach-agent`/`storage-sqlite`/`rusqlite`/`keyring`/`agent-runtime`/`reqwest`），并校验 `lints.workspace = true` 与 `#![forbid(unsafe_code)]`；`eslint.config.js` 锁定 `right-pane`/`terminal`/`chat` 零互导。
- **安全与协议守卫**：`crates/terminal-pty` 单测与集成测试锁死 C0/DEC 私有模式放行矩阵、OSC 52 剥离、Rust `CSI 6 n` 代答、带 `nonce` 的 OSC 633 抗伪造、`vt100` 脱敏输出与 Windows/Unix 进程树零孤儿清理；`src-tauri/tests/config_contract.rs` 锁死新增 7 项 IPC 命令最小权限与 OSC 8 白名单不得包含 `opener` 未授权协议（禁 `file://`）；`agent-runtime` 测试锁死持久 `cwd` 沙箱重评、忙碌 PTY 禁写、跨会话/跨角色拒绝、`terminal_read_user` 禁 `always` 与 `rewind_session` 终止后台 PTY。
- **布局与视觉守卫**：`e2e/layout-invariants.ts` 锁定整窗与 `[data-canvas-sheet]` 横向溢出及 220px 侧栏宽度；`e2e/smoke.spec.ts` 覆盖 `1440×860`、`1320px` 临界态、`1280×800` 互斥与底部停靠及 `880×560` 窄屏、Windows 三键贴角与切设置页保活；`design-tokens.test.ts` 与 `frontend-hygiene.test.ts` 锁死终端语义 Token 亮暗配对与零死导出。

## 已拍板默认值（2026-12-11）

下列 5 项均已由人类确认定稿，作为 `T-087`～`T-092` 的正式规格依据：

1. **亮色主题下的终端底色**：**跟随应用主题切换**——亮色应用主题下采用浅色终端底面与深色高对比 ANSI 配色，暗色应用主题下采用冷暗石板终端底面与高对比 ANSI 配色（两套语义 Token 均由 `design-tokens.test.ts` 锁死对比度与暗色块同步）。
2. **Agent 读取用户自建终端（`terminal_read_user`）默认权限**：默认 `Ask` 且禁止升级为会话“始终允许”（`SessionAlwaysScope::Disabled`）；读取 Agent 托管终端（`terminal_read`）默认放行。
3. **Agent 运行终端命令时是否自动展开右栏**：默认不强行弹开；顶栏图标亮 6px 呼吸点，点击时间轴或顶栏一键展开，疑似等待人工输入时轻提示引导展开。
4. **终端标签归属策略**：按当前会话隔离 Agent 终端标签（切会话切换视角，后台运行不中断），用户自建终端支持全局常驻或跟随当前工作区。
5. **展示轨实时脱敏策略**：默认逐字低延迟渲染（保障彩色与原地进度条刷新），发模型 `ToolOutput`、终端读取工具与 SQLite Trace 保持 100% 严格脱敏。
