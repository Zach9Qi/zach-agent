---
status: todo
updated: 2026-12-12
task: T-112
---

# T-112 拆解 `agent-runtime` 为 `runtime-dto`、`runtime-config` 与独立 `TerminalOrchestrator`

## 目标
将 `crates/agent-runtime` 中混杂的纯 IPC DTO、静态配置/目录/计费与 PTY 终端编排按无环依赖边界拆离，使跨端契约层与配置层可独立编译复用，并为 `T-114` 的 `ts-rs` 契约生成建立极轻底座（见 [ADR-0029](../architecture/adr/0029-runtime-crate-split-frontend-state-and-ts-codegen.md) 第 1 节）。

## 范围
- 前置依赖：须在 [T-108](T-108-approval-core-and-ipc-redesign.md) 合并入 `main` 后实施（确保按 `ADR-0028` 新版极简 `policy.json` 与 `agent-core::ShellKind` 边界拆解，不处理即将删除的旧 `CustomPolicyRuleDto` 与 7 工具硬编码）。
- 做：
  1. **新增 `crates/runtime-dto/`**：迁入原 `crates/agent-runtime/src/dto/*` 全部 IPC DTO 与 `IpcError`；生产依赖严格限定为 `agent-core`、`security-redact`、`serde`、`serde_json`，配置 `[lints] workspace = true` 与 `#![forbid(unsafe_code)]`；将耦合 `provider-anthropic`/`command-guard`/`terminal-pty` 的转换逻辑迁入 `crates/agent-runtime/src/dto_convert/`；在 `crates/agent-runtime/src/lib.rs` 保留 `pub use runtime_dto as dto;` 与原有公开导出，保持 `src-tauri` 零破坏。
  2. **新增 `crates/runtime-config/`**：迁入 `config_store.rs`、`model_refs.rs`、`model_overrides.rs`、`model_catalog.rs`（含内嵌 JSON 快照与微美元计费）、`provider_config.rs`、`provider_presets.rs`、`policy_config.rs`（内置 `DEFAULT_PROTECTED_PATHS`，消除原 `policy_config <-> approval` 跨模块环）与 `settings_config.rs`；生产依赖严禁包含 `tokio`、`reqwest`、`terminal-pty`、`approval-policy`、`tool-*`、`storage-sqlite`、`tauri*`。
  3. **抽离 `TerminalOrchestrator`**：在 `crates/agent-runtime/src/runtime/` 中将 `pty_ops.rs` 与 `state.rs` 的终端专属状态（`shell_probe`、`pty`、`TerminalWatchCancellation`）收口为可独立构造的 `TerminalOrchestrator`，`ChatRuntime` 经组合持有并薄委托；`terminal_ops.rs` 保留在组合层协调 `settings` 写锁与 `SessionTrust` 失效。
  4. **更新机械守卫与作用域路由**：同步更新根 `Cargo.toml`、`src-tauri/tests/workspace_layering/{dep_closures,support}.rs`（新增 `FORBIDDEN_RUNTIME_DTO_DEPS` 与 `FORBIDDEN_RUNTIME_CONFIG_DEPS` 断言）、`src-tauri/tests/layering.rs`（更新 `to_*_config` 扫描路径）、`harness/bin/ci_scope.py`（将 `crates/runtime-dto/src/` 与 `crates/runtime-config/src/{provider_presets,model_catalog}.rs` 纳入前端触发域）、`src/test/ipc-golden-contract.test.ts` 与 `scripts/sync-model-catalog.test.ts` 扫描路径。
- 不做：
  - 不引入 `ts-rs` 依赖或修改 `src/types/ipc-*.ts` 契约结构（归 `T-114`）。
  - 不改动前端生产代码 `src/{app,features,services,shared,lib}/`（归 `T-113`，与本任务 Wave 1 并行零代码冲突）。
  - 不修改任何运行期语义、IPC 线协议或 SQLite Schema。

## 行为规格
1. **严格依赖闭包无环**：
   - 给定 `Cargo.lock` 与工作区全部 `Cargo.toml`，当运行 `workspace_layering` 依赖闭包测试时，那么 `runtime-dto` 仅传递依赖 `agent-core`/`security-redact`/`serde`/`serde_json` 及其基础子依赖（零 `tokio`/`reqwest`/`terminal-pty`/`command-guard`/`approval-policy`/`provider-*`/`tool-*`/`tauri*`），`runtime-config` 零 `tokio`/`reqwest`/`terminal-pty`/`approval-policy`/`tool-*`/`storage-sqlite`/`tauri*` 依赖，且 `agent-runtime` 仍保持零 `tauri*`/`keyring`/`storage-sqlite` 边界。
2. **契约与运行期零回归**：
   - 给定全部既有 `agent-runtime`、`src-tauri` 与前端跨端契约测试，当完成 crate 拆解与 `TerminalOrchestrator` 收口后运行测试时，那么全部 36 项 Tauri IPC 命令、黄金 JSON 线协议、66+ DTO 结构体双向扫描及内嵌模型目录预设对齐测试均零回归通过。
3. **`TerminalOrchestrator` 独立可构造**：
   - 给定注入 `ShellProbe` 与 `PtyManager` 的 `TerminalOrchestrator`，当脱离完整 `ChatRuntime` 独立创建会话、监听状态与触发关闭取消时，那么终端生命周期与 `awaiting_input` 事件行为与组合运行态完全一致。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `runtime-dto` 与 `runtime-config` 独立编译测试全绿且依赖闭包守卫锁定边界 | `cargo test -p runtime-dto -p runtime-config` 与 `cargo test -p zach-agent --test integration workspace_layering` |
| A2 | `agent-runtime`、`src-tauri` 全部集成/分层测试与 `TerminalOrchestrator` 单测全绿 | `cargo test --workspace` |
| A3 | 跨端 DTO 扫描与脚本预设对齐在新路径下全绿 | `bun run test -- src/test/ipc-golden-contract.test.ts scripts/sync-model-catalog.test.ts` |
| A4 | 完整本地门禁全绿（含 `ci_scope` 自测、Clippy、arch 与文档检查） | `python harness/bin/hx.py gate` |

## 设计要点
- 落地前需核对 `T-108` 合入后的 `crates/agent-runtime/src/dto/`、`policy_config.rs` 与 `approval/` 最终符号，将新增审批 DTO 全部纳入 `crates/runtime-dto/`，新 `policy_config.rs` 与 `DEFAULT_PROTECTED_PATHS` 归入 `crates/runtime-config/`。
- `crates/agent-runtime/src/lib.rs` 继续 re-export 公共 DTO/配置符号，避免 `src-tauri/src/commands.rs` 与全部集成测试产生无谓大规模 import 改写；新建单测直接面向 `runtime_dto` / `runtime_config` 编写。
- 与 `T-113` 处于同一 Wave 1 并行窗口，严格不修改前端生产源码目录与 `eslint.config.js`。

## 待澄清
无。
