---
status: done
updated: 2026-12-12
task: T-107
---

# T-107 终端 awaiting_input 事件下沉、watcher/attach 生命周期收口与 display_ansi 单级截断统一

## 目标
将交互终端 `awaiting_input` 静默阈值监测彻底下沉至 `terminal-pty` 泵线程事件驱动推送，消除 `agent-runtime` 周期轮询与 `terminal_watch_status`/`terminal_attach` 任务泄漏风险，并将 `display_ansi` 与 UTF-8/SGR 边界安全截断统一收敛为保留尾部最新输出的单级真相源。

## 范围
- 做：
  1. `crates/terminal-pty/src/session/{mod.rs, io.rs}`：在 PTY 泵线程基于 `raw_rx.recv_timeout(...)` 监测 `CommandState::Running` 静默满 `AWAITING_INPUT_IDLE_THRESHOLD`（3s），持锁二次确认后主动向 `registry_tx` 广播 `TerminalRegistryEvent::Updated { session }`，并在新输出到达或状态离开 `Running` 时复位标记；同步删除 `crates/agent-runtime/src/runtime/pty_ops.rs` 中的 `running_awaiting` 影子表、`needs_awaiting_input_poll`、`poll_awaiting_input_transitions` 及 1s 定时轮询分支。
  2. `crates/agent-runtime/src/runtime/{state.rs, pty_ops.rs}`：为 `terminal_watch_status` 维护可替换的单代活跃 watcher 取消源，新订阅到来时先取消上一代 watcher 并同时监听全局关闭取消令牌；为 `terminal_attach` 后台转发任务接入全局关闭取消令牌监听，确保运行时关闭时立即干净退出。
  3. `crates/terminal-pty/src/{screen.rs, lib.rs}` 与 `crates/tool-terminal/src/{output.rs, pty_exec.rs}`：在 `terminal-pty` 导出单一真相源的 UTF-8/SGR 安全前缀与尾部截断原语（`truncate_utf8_prefix_preserving_sgr`、`truncate_utf8_suffix_preserving_sgr`、`truncate_display_tail_utf8`）；`VirtualScreen::read_sanitized_dual_full_plain` 对 `display_ansi` 仅做同源防绕过脱敏而不预截断；`tool-terminal/src/output.rs` 复用 `terminal-pty` 原语执行单级 64 KiB 尾部保留截断，`spawn_delta_forwarder` 复用前缀安全截断原语。
- 不做：
  - 不修改前端代码、`harness/`、`provider-*`、`storage-sqlite` 及 IPC DTO 字段契约。
  - 不改变 `terminal-pty` `#![forbid(unsafe_code)]` 与零策略/存储/桌面壳依赖约束。

## 行为规格
1. **`awaiting_input` 事件下沉与零轮询**：
   - 给定交互终端进入 `CommandState::Running`，当连续静默时长达到 `AWAITING_INPUT_IDLE_THRESHOLD` 且尚未关闭时，那么 `terminal-pty` 泵线程在持锁二次确认后仅主动广播 1 次 `TerminalRegistryEvent::Updated { session }`（`awaiting_input == true`）。
   - 给定上述会话已广播 `awaiting_input == true`，当新显示输出到达时，那么立即复位 `awaiting_input_notified` 并广播 `Updated`（`awaiting_input == false`），且后续再次静默满阈值时可重新触发；当状态离开 `Running` 或会话关闭后，静默不再触发 `awaiting_input` 广播。
   - 给定 `agent-runtime` 的 `run_registry_watcher`，当运行期间仅有普通注册表广播或 `Lagged` 时，那么仅做纯事件转发与 `Lagged` 自愈，不再维护影子运行表或 1s 定时轮询器。
2. **`terminal_watch_status` 与 `terminal_attach` 生命周期收口**：
   - 给定已存在活跃 `terminal_watch_status` watcher，当再次调用 `terminal_watch_status` 时，那么先取消上一代 watcher，使其立即退出、释放旧 `TerminalRegistrySink` 引用且不再转发后续事件，仅新 watcher 接收后续事件。
   - 给定已通过 `terminal_attach` 派生终端输出转发任务，当触发全局关闭取消信号（`shutdown_terminals` / 运行时 Drop）时，那么转发任务立即中止并释放 `TerminalStreamSink` 引用。
3. **`display_ansi` 单级尾部保留与 SGR 截断统一**：
   - 给定 `VirtualScreen::read_sanitized_dual_full_plain` 提取超过 64 KiB 的彩色屏幕内容，那么 `plain` 与 `display_ansi` 均仅执行同源凭据脱敏而不做预截断。
   - 给定 `format_pty_display_text` 接收超过 `MAX_DISPLAY_BYTES`（或指定上限）的彩色输出，那么严格保留尾部最新输出、字节数不超过上限、保留合法完整 SGR 序列且无半截 `ESC [` 或被切裂参数残留；同时不误伤单行普通正文（如 `"123ms"`）或将带尾换行的超长末行误裁为空。
   - 给定 `spawn_delta_forwarder` 对单块实时流式输出做预算封顶，那么复用 `terminal_pty::truncate_utf8_prefix_preserving_sgr`，沿 UTF-8 与 SGR 边界安全截取前缀。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `terminal-pty` 泵线程 `awaiting_input` 静默推送、复位、关闭防护与 SGR 前/后缀截断原语单测全绿 | `cargo test -p terminal-pty` |
| A2 | `tool-terminal` 单级 `display_ansi` 尾部保留与流式前缀 SGR 截断测试全绿 | `cargo test -p tool-terminal` |
| A3 | `agent-runtime` watcher 替换防堆积、attach 取消退出与 `Lagged` 自愈测试全绿 | `cargo test -p agent-runtime --lib runtime::pty_ops` 与 `cargo test -p agent-runtime --test integration terminal_orchestration::` |
| A4 | 全量本地门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点
- `crates/terminal-pty/src/session/{mod.rs, io.rs}`：在 `SessionState` 引入 `awaiting_input_notified: bool`，在 `TerminalSession` 引入可测试的 `awaiting_input_threshold: Duration`，将泵循环抽为 `run_pump_loop` 以支持无 shell 内存通道快速单测。
- `crates/agent-runtime/src/runtime/{state.rs, pty_ops.rs}`：在 `RuntimeOrchestrator` 用单锁 `TerminalWatchCancellation { global, active_watcher }` 原子维护全局取消与单代 watcher 替换取消，锁外执行 `.cancel()` 防重入死锁；`run_attach_forwarder` 通过 `biased` `tokio::select!` 同时监听 `shutdown.cancelled()` 与 `rx.recv()`。
- `crates/terminal-pty/src/screen.rs` 与 `crates/tool-terminal/src/{output.rs, pty_exec.rs}`：收敛 SGR 边界安全校验（`is_complete_leading_sgr` + `advance_past_split_sgr`）至 `screen.rs` 并由 `terminal-pty` 根目录导出。

## 待澄清
无。
