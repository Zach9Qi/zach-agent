---
status: done
updated: 2026-12-10
task: T-078
---

# T-078：后端共享 HTTP/SSE Mock 夹具、5 个巨型集成测试拆解与移除测试入口 `too_many_lines` 豁免

## 目标

在不改变任何后端生产代码、不丢失任何测试场景、不弱化任何断言、不删除既有测试文件的前提下，抽取后端测试共享 HTTP/SSE Mock 夹具，将 5 个千行级后端集成测试拆解为高内聚的子域模块，并将工作区集成测试中所有超过 150 行阈值的“多幕剧”测试函数拆分为聚焦单一场景的短测试，彻底移除 `crates/*/tests/` 与 `src-tauri/tests/` 中的 `allow(clippy::too_many_lines)`。

## 范围

- **含**：
  - **抽取共享 HTTP/SSE Mock 与流捕获夹具**（不改动任何 `Cargo.toml` 或生产依赖图）：
    - 新建 `crates/agent-runtime/tests/common/http_mock.rs`（经 `common/mod.rs` 导出），统一收敛 `providers_and_policy`、`chat_bridge`、`approval_workspace`、`context_budget` 重复的 `TcpListener` HTTP/SSE 服务器、请求录制器、三协议 SSE 构造器与流捕获辅助。
    - 新建 `src-tauri/tests/common/http_mock.rs`（经 `common/mod.rs` 导出），统一收敛 `chat_bridge`、`context_budget`、`ipc_contract` 重复的本地 HTTP/SSE Mock 样板。
  - **拆解 5 个巨型集成测试文件**（保留原有顶层文件名作为极薄 `mod ...;` 子模块入口，零测试文件删除，不触碰 `harness/test-waivers.json`；各子文件控制在 ≤ 650～800 行内聚规模）：
    - `crates/agent-runtime/tests/providers_and_policy.rs` → `providers_and_policy/*.rs`
    - `src-tauri/tests/ipc_contract.rs` → `ipc_contract/*.rs`
    - `crates/agent-runtime/tests/chat_bridge.rs` → `chat_bridge/*.rs`
    - `crates/agent-runtime/tests/approval_workspace.rs` → `approval_workspace/*.rs`
    - `src-tauri/tests/workspace_layering.rs` → `workspace_layering/*.rs`
  - **拆短全仓集成测试超 150 行函数并清零 `too_many_lines` 豁免**：
    - 移除 `crates/agent-runtime/tests/integration.rs`、`src-tauri/tests/integration.rs` 顶部一刀切 `#![allow(clippy::too_many_lines)]` 与 `src-tauri/tests/ipc_contract.rs` 残留函数级豁免，拆分其下全部超 150 行测试函数（含 `context_budget.rs`、`stream_redact.rs`、`src-tauri/tests/{chat_bridge,context_budget}.rs`）。
    - 同步排查并清零其余 `crates/*/tests/` 集成测试文件（`agent-core/tests/{ir_capability,react_loop}.rs`、`provider-openai-responses/tests/http_stream.rs`、`storage-sqlite/tests/storage_sqlite.rs`）中残留的 `#![allow(clippy::too_many_lines)]` 及其超 150 行函数。
- **不含**：
  - 不修改任何后端生产代码（`crates/*/src/`、`src-tauri/src/`）与 `Cargo.toml`。
  - 不修改任何前端文件（`src/`、`e2e/`）、`eslint.config.js` 或 `harness/` 下任何配置文件与守卫脚本。
  - 不跳过任何测试、不删除任何既有测试文件、不删减覆盖场景。

## 行为规格

1. **场景与断言零回归**：
   - 给定拆分前的全部后端测试套件（基线 `cargo test --workspace` 共 619 个用例通过，0 失败，0 忽略），拆分后的 `cargo test --workspace` 总通过用例数须 `>= 619`，0 失败，0 忽略。
   - 每个由多幕剧拆出的短测试独立准备状态并完整保留原步骤的所有协议、脱敏、并发、边界、权限与错误码断言，不在用例间引入隐式顺序耦合。
2. **文件与函数体量收敛**：
   - 5 个目标巨型测试文件顶层保留为仅含模块声明的薄入口，拆出的子域文件职责单一、行数控制在目标上限（≤ 650～800 行）内。
   - `crates/agent-runtime/tests/integration.rs`、`src-tauri/tests/integration.rs` 及整个工作区 `crates/*/tests/` 与 `src-tauri/tests/` 不再存在 `allow(clippy::too_many_lines)`，且全仓 `cargo clippy --workspace --all-targets -- -D warnings` 零警告通过。
3. **测试基础设施与门禁边界**：
   - `src-tauri/tests/workspace_layering` 守卫继续确认 `src-tauri/tests/` 共享单份 `common/rust_lexer.rs`，且全部依赖闭包/反复制/G-12 守卫全绿。
   - `python harness/bin/hx.py gate`（变更域为 `rust`）全量通过，`hx check tests` 无删文件报错。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `crates/*/tests/` 与 `src-tauri/tests/` 零 `allow(clippy::too_many_lines)`，全仓 `clippy` 严格零警告 | `cargo clippy --workspace --all-targets -- -D warnings` |
| A2 | 全仓后端测试全部通过，总用例数 `>= 619`（不低于拆分前基线），0 失败、0 忽略 | `cargo test --workspace` |
| A3 | 5 个目标测试文件均保留原文件名为薄入口并拆入同名子目录，各子文件结构内聚且行数达标，HTTP/SSE Mock 复用 `common/http_mock.rs` | 静态核查目录、行数与 `git diff --name-status main..HEAD` |
| A4 | 仅触及允许范围（后端测试与本任务文档），零测试文件删除，本地门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点

- 遵循 [testing-strategy.md](../quality/testing-strategy.md) 第 4 节“短测 + 共享夹具”原则与 [arch-and-harness-remediation.md](../exec-plans/completed/arch-and-harness-remediation.md) Wave 3 · PR-09 约定。
- **保留顶层文件名作薄入口**：`integration.rs` 通过 `mod providers_and_policy;` 等挂载原文件；Rust 2024 允许 `tests/<name>.rs` 直接声明子模块对应 `tests/<name>/*.rs`，既保持单二进制快速链接，又实现零文件删除与零 `test-waivers.json` 冲突。
- **拆分粒度**：多幕剧测试按独立行为/契约切片拆为多个 `#[test]` / `#[tokio::test]` 函数，共享的请求/夹具构造与通用断言抽入同目录 `support.rs` 或 `common/http_mock.rs`。

## 待澄清

- 无。
