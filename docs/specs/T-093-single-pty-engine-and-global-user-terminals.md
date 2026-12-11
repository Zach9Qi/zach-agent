---
status: done
updated: 2026-12-11
task: T-093
---

# T-093 统一单一 PTY 引擎、一次性 Agent 命令 PTY 与全局用户终端契约

## 目标
全仓终端底层收口为唯一一套 `terminal-pty` 引擎：Agent 执行命令改用按需启动、结束后原子销毁的一次性真 PTY（全路径零进程/ConPTY 残留，提供安全脱敏的 ANSI 展示文本与纯文本双轨）；用户打开的终端改为全局可见，Agent 在任意会话（含未绑定工作区的纯对话）均可按需列举与读取全部人类终端内容。

## 范围
- 做：
  - `crates/terminal-pty/`：
    - 移除持久 `Agent` 交互终端分支（去掉 `TerminalRole`、`session_id` 绑定、`MAX_AGENT_TERMINALS_PER_SESSION`、`find_idle_agent_session`、`run_agent_command`、`close_agent_sessions_for`、`unbind_user_sessions_for`、Agent OSC 633 `nonce` 状态机与 `AgentCommandOutcome`），`PtyManager` 专注托管全局人类交互终端。
    - 新增 `run_ephemeral_command` 一次性真 PTY 命令执行原语：支持 6 种 shell（`pwsh`、`Windows PowerShell 5.1`、`Git Bash`、`bash`、`zsh`、`sh`）直接执行单条命令，零磁盘临时初始化脚本；复用 `build_pty_env`、`OutputSanitizer`（含 Rust `CSI 6 n` 代答）、`VirtualScreen` 与 `PtyProcessHandle`；以 RAII 守卫确保正常退出（同步清扫后台孙进程）、超时强杀、取消（`CancelToken`）与 Future 直接 `Drop`/`abort` 全路径原子销毁进程树与 ConPTY。
    - 增强 `VirtualScreen` 提供 `read_sanitized_display_ansi` 与行级安全 SGR 脱敏：先对纯文本执行 `security_redact::redact_text`，命中敏感词的整行回落为纯文本脱敏结果（防转义码拆分密钥绕过），未命中保留安全 SGR 色彩；同时加固 `TerminalSession::close()` 排空与线程回收。
  - `crates/agent-core/`：
    - `ToolOutput` 新增可选 `display_text: Option<String>`（仅随 `ToolOutput` 进 Trace 与 `ToolCallFinished` 事件供前端展示，严禁写入发给模型的 `ContentBlock::ToolResult`）；`ToolOutput::map_text_and_url` 同步对 `display_text` 脱敏。
    - 移除 `AgentEvent::ToolTerminalBound` 与 `ToolProgress::bind_terminal`。
  - `crates/tool-terminal/`：
    - 彻底删除遗留 `Stdio::piped()` 执行链路（`StreamCollector`、`clixml.rs`、重复 `env.rs`、独立 `process.rs` 进程树守卫）与 `approved_cwd.rs`，`terminal_exec` 统一走 `terminal_pty::run_ephemeral_command`。
    - `terminal_exec` 入参收口为 `command`、`cwd?`、`timeout_ms?`（移除 `terminal_id` 与 `background`），输出同时填充纯文本 `content`（发模型）与安全 SGR `display_text`（前端展示）；运行期经 `ToolOutputDelta` 推送含安全 SGR 的增量输出（行级脱敏）。
    - 内置终端辅助工具从 4 项收敛为 2 项：`terminal_list`（列举全部人类全局终端）与 `terminal_read`（读取指定人类全局终端最近 `lines` 行，默认 80、上限 400，默认 `Allow`、`SessionAlwaysScope::ToolName`）；移除 `terminal_read_user` 与 `terminal_interrupt`。
  - `crates/agent-runtime/` 与 `src-tauri/` 及前端契约同步：
    - 移除 `approval/pty_projection.rs` 与 `ApprovedOmittedCwdStore` 接线；`BuiltinToolDefaultsDto` 与 `CONTROLLED_BUILTIN_TOOLS` 收口为 7 项（4 文件 + 3 终端，全部默认 `Allow`）。
    - 未绑定工作区的纯对话会话亦装配只读 `terminal_list` / `terminal_read` 并受 `PersistentPolicyConfig` 与 `SessionApprovalHook` 管控（`file_*` 与 `terminal_exec` 仍严格要求绑定工作区）；`resolve_session_tool_definitions` 同步计入。
    - `TerminalSessionDto` / `TerminalCreateInput` / `terminal_list_sessions` 移除 `role` 与 `sessionId` 绑定；移除 `ChatStreamEvent::ToolTerminalBound`；`ToolOutputDto` 映射 `displayText?: string`；`LineRedactor` 支持带安全 SGR 行的行级防绕过脱敏。
    - 同步更新 `src-tauri` 守卫（`G-11` 7 项内置工具）、双端黄金契约（`src/test/fixtures/session-ipc-golden.json`、`src/test/ipc-golden-contract.test.ts`、`src-tauri/tests/ipc_contract/`）、前端类型与设置页权限行（确保本 PR 门禁全绿）。
- 不做：
  - 不改造对话时间轴命令展开区的终端样式与轻量 ANSI 渲染器、以及前端终端面板视觉与去联动收尾（归属 `T-094`）。
  - 不向 Agent 注册 `terminal_write_input` 或常驻把终端输出塞进系统提示词。

## 行为规格
1. **单一 PTY 引擎与零残留**：
   - 给定 `terminal_exec` 在受控工作区执行任意命令，当命令正常结束（含派生后台子进程）、超出 `timeout_ms`、收到 `CancelToken` 或执行 Future 被直接 `Drop` 时，那么一次性 PTY 的整棵进程树与 ConPTY 句柄在返回/丢弃时必须被原子终止与释放，不残留子进程或临时初始化目录。
2. **双轨输出与防绕过脱敏**：
   - 给定命令输出包含 ANSI SGR 色彩（如绿/红）与密钥（含密钥被 ANSI 码拆分的恶意样本），那么发给模型的 `ContentBlock::ToolResult` 为无 ANSI 脱敏纯文本；`ToolOutput.display_text` 保留普通行的 SGR 色彩，且命中密钥的行必须整行退回无 SGR 脱敏纯文本，绝不泄露原始密钥。
3. **全局用户终端与按需只读可见**：
   - 给定用户通过 `terminal_create` 启动多个终端，无论 Agent 位于哪个对话会话（含未绑定工作区的纯对话会话），调用 `terminal_list` 均可看到全部人类终端，调用 `terminal_read` 均可读取其脱敏纯文本内容；删除会话或回退会话不影响人类打开的终端；将安全策略中 `terminal_read` 改为 `Ask` 或 `Deny` 时，在已绑定与未绑定工作区会话均严格生效。
4. **工具与契约收口**：
   - 内置受控工具固定为 7 项（`file_read`/`file_list`/`file_write`/`file_edit`/`terminal_exec`/`terminal_list`/`terminal_read`）；`terminal_exec` 拒绝未知参数 `terminal_id`/`background`；Agent 工具清单绝不包含 `terminal_write_input`、`terminal_read_user` 与 `terminal_interrupt`；`G-01`/`G-09`/`G-11` 全绿。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `terminal-pty` 一次性命令执行、超时/取消/Future Drop 零孤儿进程、安全 SGR 防绕过脱敏与全局用户终端测试全绿 | `cargo test -p terminal-pty` |
| A2 | `tool-terminal` 统一走 `terminal-pty` 执行、`display_text` 双轨输出、`terminal_list`/`terminal_read` 集成测试全绿 | `cargo test -p tool-terminal` |
| A3 | `agent-core` 与 `agent-runtime`（含跨会话全局用户终端可见、未绑定工作区只读策略管控、`display_text` 不进模型上下文）测试全绿 | `cargo test -p agent-core; cargo test -p agent-runtime --test integration` |
| A4 | `src-tauri` 分层（`G-01`/`G-11`）、配置契约与双端黄金契约测试全绿 | `cargo test -p zach-agent --test integration` |
| A5 | 全仓门禁（Rust fmt/clippy/test + 前端 lint/typecheck/test + hx check）全绿 | `python harness/bin/hx.py gate` |

## 设计要点
- 架构依据：[ADR-0026](../architecture/adr/0026-three-column-workbench-and-pty-terminal.md) 第 2～5 节与 2026-12-11 二次收口已拍板默认值。
- 单一引擎收口：`crates/terminal-pty/src/ephemeral.rs` 复用 `portable-pty`、`build_pty_env`、`OutputSanitizer`、`VirtualScreen` 与 `PtyProcessHandle` 执行一次性命令，彻底消除 `tool-terminal` 中的第二套管道执行器与 `approved_cwd`/`pty_projection` 复杂度。
- 脱敏防绕过不变量：对每一屏幕行先取纯文本跑 `security_redact::redact_text`，若返回值与原纯文本不同则整行丢弃 SGR 改发脱敏纯文本，确保任何跨转义码拆分的凭据都无法绕过脱敏。
- 未绑定工作区策略装配：无工作区会话仅装配只读 `terminal_list`/`terminal_read` 与其 `ApprovalPolicyEngine` + `SessionApprovalHook`（`canonical_workspace_root` 锚定虚拟作用域键并保持 `G-11` 零硬编码工具名）。

## 待澄清
无。
