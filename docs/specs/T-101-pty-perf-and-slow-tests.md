---
status: done
updated: 2026-12-12
task: T-101
---

# T-101 终端 PTY Windows 退出性能修复与 Rust 慢测压降

## 目标
消除 Windows 下 `terminal-pty` 每次 Agent 命令正常退出与异步 `Drop` 同步拉起 `taskkill.exe` 带来的 ~100–250ms 阻塞延迟，并将全工作区 `cargo test --workspace` 耗时从 ~40.6s 压降至 `<= 15s`。

## 范围
- 做：
  1. 修复 `crates/terminal-pty/src/process.rs`、`ephemeral/io.rs`、`ephemeral/guard.rs`：Windows 绑定 `KILL_ON_JOB_CLOSE` Job Object 成功时，正常退出与异步 `Drop` 直接通过关闭 Job 原子终止子树，不再对已退出 PID 或已绑定 Job 同步调用 `taskkill.exe`（仅在 `job.is_none()` 时回退 `taskkill`，且 `Drop` 不在 Tokio 工作线程执行同步子进程）；核查 `unbounded_channel` 背压与 `pty_ops.rs` 1s 定时轮询。
  2. 优化 `crates/tool-terminal/tests/terminal_integration.rs`（18.26s）与 `crates/terminal-pty/tests/pty_integration.rs`（8.47s）：拆散单函数内 24 次串行 PowerShell 冷启动与 2×5s 串行超时，删除重复命令（如第 1635/1653 行），将与 `terminal-pty` 重复的多余进程树超时测试收口到单一归属层，同时保持零孤儿进程树回收不变量完整受测。
- 不做：
  - 不删减 `terminal-pty` 跨平台零孤儿进程树（超时/取消/Drop/正常退出孙进程）的核心断言。
  - 不处理三协议 Provider 重复测试收敛（归 Session 3）。

## 行为规格
1. **Windows Job Object 快速原子回收**：
   - 给定 Windows 一次性命令 PTY 成功绑定 `KILL_ON_JOB_CLOSE` Job Object，当主进程正常退出或 Future 被取消/Drop 时，那么通过关闭 Job 原子终止全部派生子孙进程且零孤儿残留，同时正常退出与 `Drop` 不同步拉起 `taskkill.exe`。
   - 给定 Job 绑定失败的兜底路径，当终止进程树时，那么仍通过 `taskkill /T /F` 回收。
2. **终端集成测试并行化与去重**：
   - 给定 Windows 与 Unix 宿主环境，当运行 `cargo test --workspace` 时，那么所有核心 PTY/工具契约（退出码、UTF-8、环境脱敏、流式增量、超时/取消/Drop 零孤儿、Git Bash 与 PowerShell 特性）均继续通过，且热构建全工作区测试墙钟耗时 `<= 15s`。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `terminal-pty` 正常退出/超时/取消/Drop 均零孤儿且无同步 `taskkill` 阻塞回归 | `cargo test -p terminal-pty` |
| A2 | `tool-terminal` 与 `agent-runtime` 终端集成契约全绿且热构建全工作区测试 `<= 15s` | `cargo test --workspace` |
| A3 | 全量本地门禁通过 | `python harness/bin/hx.py gate` |

## 设计要点
- `crates/terminal-pty/src/process.rs`、`ephemeral/io.rs`、`ephemeral/guard.rs`、`session/mod.rs`、`manager.rs`。
- `crates/tool-terminal/tests/terminal_integration.rs`、`crates/terminal-pty/tests/pty_integration.rs`。

## 待澄清
无。
