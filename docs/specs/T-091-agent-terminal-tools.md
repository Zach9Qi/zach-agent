---
status: done
updated: 2026-12-11
task: T-091
---

# T-091 Agent 读写与操控内置终端闭环

## 目标
打通 Agent 在受控工作区会话中经真 PTY 执行命令、复用持久会话环境与后台保活、只读列举与观测终端以及安全中断的完整工具闭环，并全程守住持久 `cwd` 沙箱重评、忙碌 PTY 禁写、跨会话/跨角色隔离、`terminal_read_user` 默认 `Ask` 且禁升级“始终允许”、`vt100` 100% 脱敏以及 `G-01`/`G-11` 分层边界。

## 范围
- 做：
  - 演进 `crates/tool-terminal/` 的 `terminal_exec` 接入 `Arc<PtyManager>`：支持可选 `terminal_id` 与 `background` 入参；按当前会话与本轮 `ShellKind` 复用空闲 `Agent` PTY 或自动新建（上限 4 个）；执行期硬校验 `session_id == 当前会话 && role == Agent` 且严禁向忙碌（`Running`）或已退出（`Exited`）PTY 写入；通过 `progress.bind_terminal` 下发 `ToolTerminalBound` 并通过剥离 ANSI 后的 `ToolOutputDelta` 驱动时间轴实时预览；`background: true` 或超时保活不杀进程树，返回 `ToolOutput { is_error: false }` 与 `running: terminal_id=<id>\n<脱敏纯文本>`；取消（`CancelToken`）返回 `Err(CoreError::Cancelled)` 并向 PTY 发送安全中断。
  - 在 `crates/tool-terminal/` 按安全语义拆分新增 4 项内置终端工具：
    - `terminal_list`（`ToolPolicyMetadata::pure(SessionAlwaysScope::ToolName)`）：仅返回当前会话 `Agent` 终端及当前会话关联/全局 `User` 终端元数据，严禁泄露其他对话会话终端或 `nonce`。
    - `terminal_read`（`ToolPolicyMetadata::pure(SessionAlwaysScope::ToolName)`）：入参 `terminal_id`、`lines?`（默认 80、上限 400），硬校验仅读 `session_id == 当前会话 && role == Agent` 终端，返回 `vt100` 脱敏纯文本与运行态。
    - `terminal_read_user`（`ToolPolicyMetadata::pure(SessionAlwaysScope::Disabled)`）：入参同上，默认 `Ask` 且严禁升级为会话“始终允许”；硬校验仅读当前会话关联或全局 `User` 终端，严禁跨会话读取或读取 `Agent` 终端。
    - `terminal_interrupt`（`ToolPolicyMetadata::pure(SessionAlwaysScope::ToolName)`）：入参 `terminal_id`、`force?: bool`，硬校验仅允许中断当前会话 `Agent` 终端，严禁中断 `User` 或跨会话终端。
  - 在 `crates/terminal-pty/` 补充按 `(session_id, ShellKind)` 确定性查找空闲 `Agent` PTY、按存活态统计 Agent 上限及超时/取消后释放 `delta_tx` 的轻量辅助方法（保持 `#![forbid(unsafe_code)]` 与零上层依赖）。
  - 在 `crates/agent-runtime/` 落盘持久 `cwd` 投影审批与 9 项内置受控工具策略契约：
    - `SessionApprovalHook` 与 `resolve_approval` 基于 `ToolPolicyMetadata.command_args` 声明式元数据（零硬编码工具名，守住 `G-01`/`G-11`）在省略 `cwd` 复用持久 `Agent` PTY 时将目标 PTY 的 `Verified` `cwd` 投影至无状态 `ApprovalPolicyEngine::evaluate` 重评工作区越界与 `denied_path_patterns`；若目标 PTY `cwd_trust == Untrusted` 且处于全屏备用缓冲区，升格 `High` 风险审批；普通 `Untrusted` 态在执行期强制重置 `cwd` 回 `workspace_root`。
    - 扩展 `BuiltinToolDefaultsDto`（9 项：`terminal_read_user` 默认 `Ask`，`terminal_list`/`terminal_read`/`terminal_interrupt` 默认 `Allow`）与 `CONTROLLED_BUILTIN_TOOLS`（9 项），`append_builtin_tool_default_rules` 统一以 `WorkspaceBoundary::Any` 映射 5 项终端工具；`ChatRuntime` 装配工作区工具与估算上下文工具定义时注入 `Arc<PtyManager>`，绝不向 Agent 注册 `terminal_write_input`。
  - 扩展 `src-tauri/tests/layering.rs` 与 `src-tauri/tests/workspace_layering/support.rs` 的 `G-11` 内置工具硬编码守卫覆盖全部 9 项内置工具；同步前端策略类型、设置页权限行、设置搜索索引与双端黄金契约（`src/types/ipc-policy.ts`、`src/shared/builtin-tools.ts`、`src/features/settings/`、`src/test/fixtures/session-ipc-golden.json`、`src/test/ipc-golden-contract.test.ts`、`src-tauri/tests/ipc_contract/golden_domains.rs`）。
- 不做：
  - 不实现前端右栏 `@xterm/xterm` 终端界面与终端样式 Token（归属阶段 4 前端右栏终端 UI 批次，见 [执行计划](../exec-plans/completed/three-column-workbench-and-pty-terminal.md)）。
  - 不改造对话时间轴 `terminal-output.ts` 运行态卡片呈现与「在终端中查看/接管」交互（归属阶段 6 时间轴联动批次）。
  - 不向 Agent 注册任何自由写键（`terminal_write_input`）工具。

## 行为规格
1. **持久 `cwd` 沙箱重评与不可信 `cwd` 防逃逸**：
   - 给定 `terminal_exec` 默认 `Allow` 且会话中持久 `Agent` PTY 已通过前序命令 `cd ..` 迁至工作区外目录，当后续 `terminal_exec` 省略 `cwd` 复用该 PTY 时，那么宿主在进入无状态 `ApprovalPolicyEngine` 前将 PTY 当前 `cwd` 投影为有效 `cwd`，引擎必须升格 `RequireApproval { risk_level: High }` 击穿工具级 `Allow` 且 `resolve_approval(Always)` 必须拒绝。
   - 给定持久 `Agent` PTY 已迁入命中 `denied_path_patterns` 的目录（如 `secrets/`），当后续 `terminal_exec` 省略 `cwd` 复用该 PTY 时，那么策略引擎与工具纵深防御双层无条件 `Deny`。
   - 给定持久 `Agent` PTY 的 `cwd_trust == Untrusted`（如 `/bin/sh`），当后续 `terminal_exec` 省略 `cwd` 时，执行期强制重置目录回 `workspace_root` 再运行命令，彻底阻断借不可信 `cwd` 留驻区外或禁用目录。
2. **忙碌 PTY 绝对禁写与自动分配上限**：
   - 给定目标 `Agent` PTY 正处于 `Running` 态，当显式传入该 `terminal_id` 调用 `terminal_exec` 时，必须返回 `is_error: true` 业务错误且不向 PTY 写入新字节；当省略 `terminal_id` 时，自动新建另一空闲 `Agent` PTY 执行；同一会话活跃 `Agent` PTY 超过 4 个时返回 `is_error: true` 限额提示。
3. **后台执行、超时保活、`ToolTerminalBound` 与取消**：
   - 给定长耗时命令以 `background: true` 或超出 `timeout_ms` 运行，那么工具在派发前发出 `ToolTerminalBound { terminal_id }`，到期后保持 PTY 进程继续运行并返回 `ToolOutput { is_error: false }` 且文本首行严格匹配 `running: terminal_id=<id>`，输出经 `vt100` 剥离转义码与 `security-redact` 100% 脱敏；执行中取消（`CancelToken`）发送中断并返回 `Err(CoreError::Cancelled)`；执行 `rewind_session` 在文件还原前终止本会话全部后台 `Agent` PTY。
4. **语义拆工具、跨会话/跨角色隔离与权限红线**：
   - `terminal_list` 仅返回本会话 `Agent` 终端与本会话/全局 `User` 终端，严禁暴露其他会话终端。
   - `terminal_read` 仅允许读取本会话 `Agent` 终端（传入 `User` 或跨会话 ID 返回 `is_error: true`），`lines` 默认 80、上限 400，输出 100% 脱敏且不含内部 `nonce`。
   - `terminal_read_user` 默认策略为 `Ask` 且 `SessionAlwaysScope::Disabled`（`resolve_approval(Always)` 必须返回 `INVALID_INPUT`），仅允许读取本会话关联或全局 `User` 终端（传入 `Agent` 或他会话 `User` ID 返回 `is_error: true`），输出 100% 脱敏。
   - `terminal_interrupt` 仅允许中断本会话 `Agent` 终端（`force = false` 发 Ctrl+C，`force = true` 强杀并关闭），传入 `User` 或跨会话 ID 返回 `is_error: true`。
   - Agent 工具清单绝不包含 `terminal_write_input`。
5. **分层与双端契约守恒**：
   - `G-01`（`approval-policy`/`tool-terminal`/`terminal-pty` 依赖闭包）、`G-11`（`approval-policy` 与 `agent-runtime/src/approval/` 除 `append_builtin_tool_default_rules` 外零硬编码 9 项内置工具名）、`G-09` 双端黄金契约与前端安全策略配置全绿。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `tool-terminal` PTY 执行、后台/超时保活、忙碌禁写、持久 `cwd` 重置与 4 项新增终端工具的隔离/脱敏/限行集成测试全绿 | `cargo test -p tool-terminal` |
| A2 | `agent-runtime` 持久 `cwd` 沙箱重评（`cd ..` 升格高危、`cd secrets` 硬拒）、`terminal_read_user` 禁 `always`、`rewind_session` 终止后台 PTY、取消与无 `terminal_write_input` 集成测试全绿 | `cargo test -p agent-runtime --test integration` |
| A3 | `src-tauri` `G-01`/`G-11` 9 项内置工具硬编码守卫与 Rust 黄金契约测试全绿 | `cargo test -p zach-agent --test integration` |
| A4 | 前端安全策略 DTO、设置页权限行、G-09 黄金契约与全量前端单测全绿 | `bun run test` |
| A5 | 全仓门禁（Rust fmt/clippy/prod-clippy/workspace test + 前端 lint/typecheck/test + hx check）全绿 | `python harness/bin/hx.py gate` |

## 设计要点
- 架构依据：[ADR-0026](../architecture/adr/0026-three-column-workbench-and-pty-terminal.md) 第 4 节、[ADR-0020](../architecture/adr/0020-architecture-boundaries-and-primitives-extraction.md)、[ADR-0022](../architecture/adr/0022-terminal-shell-selection-and-syntax-scoped-approval.md)、[执行计划](../exec-plans/completed/three-column-workbench-and-pty-terminal.md)。
- 零硬编码 `cwd` 投影：`SessionApprovalHook` 与 `resolve_approval` 共享 `project_call_with_pty_cwd`，完全依赖 `ToolPolicyMetadata.command_args` 的 `optional_cwd_key` 识别需要持久 `cwd` 投影的命令工具，不引用任何工具名字面量或常量，天然通过 `G-11` 守卫。
- 安全 `chdir` 包装：在持久 PTY 复用且需要切换目录（显式传入不同 `cwd` 或 `cwd_trust == Untrusted` 强制重置回 `workspace_root`）时，PowerShell 使用单引号字面量 `Set-Location -LiteralPath '...' -ErrorAction Stop`，POSIX shell 使用 `if cd -- '...'; then ... else false; fi`，避免子 shell 丢失持久环境并杜绝目录切换失败后在错误目录继续执行。
- 独立模块拆分：在 `crates/tool-terminal/src/` 下拆分 `pty_exec.rs` 与 `aux_tools.rs`，控制单文件体量远低于 650 行上限并符合 `clippy::too_many_lines`。

## 待澄清
无。
