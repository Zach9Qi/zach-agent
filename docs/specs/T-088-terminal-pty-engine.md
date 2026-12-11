---
status: done
updated: 2026-12-11
task: T-088
---

# T-088 独立 PTY 引擎与抗伪造 OSC 633（`crates/terminal-pty/`）

## 目标
落地零上层依赖且 `#![forbid(unsafe_code)]` 的跨平台真 PTY 引擎 `crates/terminal-pty/`，提供多会话托管、按角色区分的脱敏环境、5 种 shell 抗伪造 OSC 633 命令边界解析、精确白名单转义过滤与 Rust 侧 `CSI 6 n` 代答、`seq` 原子快照、虚拟屏纯文本脱敏以及 Windows ConPTY / Unix 零孤儿进程树回收，为后续运行时编排与内置终端界面打牢安全底座。

## 范围
- 做：
  - 新建 `crates/terminal-pty/`（`[lints] workspace = true`、首行 `#![forbid(unsafe_code)]`），引入 `portable-pty` 与 `vt100`，仅依赖 `agent-core`、`command-guard`、`security-redact` 及必要基础库；严禁生产依赖闭包包含 `approval-policy`、`tool-fs`、`tool-terminal`、`tauri*`、`wry`、`tao`、`zach-agent`、`storage-sqlite`、`rusqlite`、`keyring`、`agent-runtime`、`reqwest`、`hyper`。
  - 在 `src-tauri/tests/workspace_layering/dep_closures.rs` 与 `support.rs` 新增 `terminal-pty` 独立禁依闭包守卫、`[lints] workspace = true` 与 `#![forbid(unsafe_code)]` 校验及对应负向检出测试。
  - 将 `crates/tool-terminal/` 的 shell 探测模块（`ShellKind`/`ShellPreference`/`ResolvedShell`/`ShellProbe` 等）与敏感环境变量键判定原语 `is_sensitive_env_key` 下沉至 `crates/terminal-pty/` 作为唯一真相源，`tool-terminal` 改为依赖 `terminal-pty` 并重导出以保持零破坏与零重复。
  - 实现 `env::build_pty_env`：按 `TerminalRole { User, Agent }` 区分环境变量——两者均剔除敏感密钥键并注入 `TERM=xterm-256color`、`COLORTERM=truecolor`（不再注入 `CI=true`/`TERM=dumb`/`NO_COLOR=1`），但 `PAGER=cat` 与 `GIT_TERMINAL_PROMPT=0` 仅注入 `Agent` 终端，`User` 终端保留原生分页器与 git 交互配置；构造 PTY 启动命令前强制 `env_clear()` 防宿主敏感变量泄露。
  - 实现流式转义序列白名单过滤器 `OutputSanitizer`：精确放行 C0 安全子集（`\r`/`\n`/`\b`/`\t`/`\x07`）、SGR 与标准 CSI、显式枚举 DEC 私有模式（`?25h/l`、`?1049h/l`、`?47h/l`、`?2004h/l`、`?1h/l`、`?7h/l`）及基础 ESC（`ESC 7`/`8`/`M`/`=`/`>`）；剥离 OSC 52、OSC 0/1/2、DCS/APC/PM/SOS 与白名单外序列；OSC 8 超链接默认关闭，开启时仅允许 `http://` 与 `https://`、严禁 `file://`；拦截 `CSI 6 n` 由 Rust 侧按 `vt100` 当前坐标有界代答 `ESC[<row>;<col>R`；抽取并剥离 OSC 633 序列；屏蔽 UTF-8 编码的 C1 控制码并设单序列长度上限防 OOM。
  - 实现 5 种 shell（`pwsh`、`Windows PowerShell 5.1`、`Git Bash`、`bash`、`zsh`）内置初始化脚本与抗伪造 OSC 633 状态机：`Agent` 终端不加载用户 rc、提供 Oh My Zsh 风格提示符（`➜ <basename> `）与单次密码学随机 `nonce`（存 shell 私有非导出变量，结束后立即清除且不暴露给模型输出），仅匹配当前 `nonce` 的 `633;D` 并结合前景进程组状态确认回到 `Idle`；`User` 终端加载用户配置后追加 OSC 633 钩子；不支持 OSC 633 的 shell 或进入全屏备用缓冲区时将 `cwd` 标为 `Untrusted` 并降级可见帧读取。
  - 实现多会话 `PtyManager`、`16 ms / 8 KiB` 读流合批、同锁内 `seq` 原子快照与 `attach` 订阅（`replay_ansi` 经 `vt100::Screen::contents_formatted()` 再过白名单）、`vt100`（`4_000` 行回滚）纯文本提取（上限 `64 KiB` UTF-8 安全截断 + `security_redact::redact_text` 脱敏）、单次写键上限 `16 KiB` 且不落盘，以及 Windows ConPTY + `win32job`（`KILL_ON_JOB_CLOSE`）+ `taskkill /T /F` 与 Unix 进程组 `SIGTERM -> 200ms -> SIGKILL` 零孤儿清理。
- 不做：
  - 不改造 `ChatRuntime`、不新增 Tauri IPC 命令、不改动 `capabilities/default.json` 或 `config_contract.rs`（归属后续运行时与 IPC 批次，见 [执行计划](../exec-plans/completed/three-column-workbench-and-pty-terminal.md)）。
  - 不改写 `terminal_exec` 工具切换至 PTY 执行，也不新增 `terminal_list`/`terminal_read`/`terminal_read_user`/`terminal_interrupt` 工具（归属后续 Agent 工具批次）。
  - 不改动任何前端代码与样式 Token。

## 行为规格
1. **依赖边界与零 `unsafe` 守卫**：给定 `crates/terminal-pty/Cargo.toml` 与源码，当执行 `workspace_layering` 测试时，那么生产依赖闭包严格不含任何禁依 crate，`[lints] workspace = true`、首行 `#![forbid(unsafe_code)]` 与 G-12 锁中毒集中封装守卫全部通过；负向测试构造引入 `approval-policy`/`tool-terminal`/`tauri`/`storage-sqlite`/`agent-runtime`/`reqwest` 时必须检出。
2. **角色环境变量隔离与脱敏**：给定包含 `ANTHROPIC_API_KEY`、`GITHUB_TOKEN`、`AWS_SECRET_ACCESS_KEY`、`CI=true`、`NO_COLOR=1`、`PAGER=less`、`GIT_TERMINAL_PROMPT=1` 的宿主环境，当分别为 `Agent` 与 `User` 角色构造 PTY 环境时，那么两者均完全剔除敏感密钥键并设置 `TERM=xterm-256color`、`COLORTERM=truecolor` 且不含 `CI`/`NO_COLOR`；`Agent` 强制写入 `PAGER=cat` 与 `GIT_TERMINAL_PROMPT=0`，而 `User` 保留原有 `PAGER=less` 与 `GIT_TERMINAL_PROMPT=1`。
3. **转义白名单、跨包防绕过与 `CSI 6 n` 代答**：给定按任意字节分片输入的终端字节流，当经过 `OutputSanitizer` 时，那么 C0 白名单、SGR、标准 CSI、6 组 DEC 私有模式与基础 ESC 完整保留；OSC 52、OSC 0/1/2、DCS/APC/PM、UTF-8 C1 与未列出的 CSI/私有模式全部剥离；OSC 8 默认剥离，开启后仅放行 `http://`/`https://` 与闭合串并拒绝 `file://`/`javascript:`；`CSI 6 n` 被剥离且触发有界代答 `ESC[<row>;<col>R`；未闭合超长序列超过上限时自动丢弃回到常态不耗尽内存。
4. **抗伪造 OSC 633 与降级策略**：给定运行中的 `Agent` PTY 命令（持有当前单次 `nonce`），当子进程主动向输出打印伪造的 `\x1b]633;A\x07`、`\x1b]633;D;0\x07` 或错误 `nonce` 的 `\x1b]633;D;0;fake\x07` 时，那么会话保持 `Running` 态不误判空闲，且外部子进程无法从环境变量读取 `nonce`；仅当 shell 自身在命令结束后发射匹配当前 `nonce` 的 `633;D;<exitCode>;<nonce>`（Unix 同时确认前景进程组回到 shell）才转回 `Idle` 并立即清除 `nonce`；全屏备用缓冲区或不支持 OSC 633 的 shell 将 `cwd_trust` 标记为 `Untrusted`。
5. **原子 `seq` 快照与虚拟屏脱敏**：给定正在高频输出彩色内容与 `\r` 进度条的 PTY 会话，当并发调用 `attach` 订阅时，那么快照 `replay_ansi` 经过转义白名单且后续推送的每条 `TerminalStreamEvent` 均严格满足 `event.seq > snapshot.seq` 且单调递增；调用纯文本读取提取模型/审计轨输出时，全部转义码被剥离、`\r` 原地覆写折叠、敏感凭据 100% 替换为 `[REDACTED]`、`nonce` 零残留且严格不超过 `64 KiB` UTF-8 合法边界。
6. **多会话管理与 Windows/Unix 零孤儿清理**：给定在真实 shell（Windows 实测 `pwsh`、`Windows PowerShell 5.1`、`Git Bash`；Unix 实测 `bash`/`sh`）下启动后台孙进程或长时间运行命令的 PTY 会话，当触发中断、超时后关闭、关闭单会话或 `shutdown_all` 时，那么 ConPTY/PTY 句柄关闭不死锁、全部后代子进程均被终止回收（零孤儿残留），且 `Agent` 终端在忙碌态拒绝并发派发新命令、每会话上限 4 个。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `terminal-pty` 独立禁依闭包、零 `unsafe`、`[lints] workspace = true`、G-12 守卫及负向检出全绿 | `cargo test -p zach-agent --test integration workspace_layering` |
| A2 | 环境变量角色隔离、转义白名单（含跨片与 OSC 8 `file://` 拦截）、`CSI 6 n` 代答、OSC 633 抗伪造、`seq` 原子快照与 `vt100` 脱敏单测全绿 | `cargo test -p terminal-pty --lib` |
| A3 | 真实 PTY 跨 shell（Windows 覆盖 `pwsh`、`Windows PowerShell 5.1`、`Git Bash`）执行、持久 `cwd` 同步、伪造 `633;D` 防御与零孤儿进程树回收集成测试全绿 | `cargo test -p terminal-pty --test pty_integration` |
| A4 | `tool-terminal` 复用下沉的 `shell` 与 `is_sensitive_env_key` 后全部既有单测与集成测试零回归 | `cargo test -p tool-terminal` |
| A5 | 全仓 Rust 门禁（fmt、all-targets clippy、prod clippy、全 workspace 测试与 `hx check`）全绿 | `python harness/bin/hx.py gate` |

## 设计要点
- 架构依据：[ADR-0026](../architecture/adr/0026-three-column-workbench-and-pty-terminal.md) 第 2 节与第 3 节、[ADR-0022](../architecture/adr/0022-terminal-shell-selection-and-syntax-scoped-approval.md)、[执行计划](../exec-plans/completed/three-column-workbench-and-pty-terminal.md)。
- 零 `unsafe` 的 Windows Job Object 绑定：`portable-pty` 0.9 的 `Child::as_raw_handle()` 直接返回 `Option<RawHandle>`，与 `win32job::Job::assign_process(handle as isize)` 配合即可在 `#![forbid(unsafe_code)]` 下实现 `KILL_ON_JOB_CLOSE`；清理时严格按“终止进程树（`taskkill /T /F` -> drop `Job` -> `killer.kill()`）-> 关闭输入管道 -> 在后台读线程持续排空状态下 drop `MasterPty` 触发 `ClosePseudoConsole` -> 回收子进程与读线程”顺序执行，消除 ConPTY 关柄死锁。
- 抗伪造与零泄露 `nonce`：`Agent` 命令通过内建包装函数（PowerShell 使用点源 `. __zach_exec` 保留全局持久变量与 `cwd`，POSIX shell 使用 `eval` 保留当前 shell 状态）将 128-bit `getrandom` 随机 `nonce` 写入非导出 shell 私有变量并在 `prompt`/`PROMPT_COMMAND`/`precmd` 发射 `633;D;<exitCode>;<nonce>` 后立即清除；派发命令至 `633;C;<nonce>` 间的内部调度回显静默屏蔽并替换为干净命令展示，辅以纯文本抽取期 `nonce` 擦除纵深兜底。
- 同步原语统一：全部内部互斥锁与清理错误统一调用 `agent_core::{lock_unpoisoned, ignore_cleanup_err}`，满足 G-12 守卫与生产目标 `-D clippy::let_underscore_must_use`。

## 待澄清
无。
