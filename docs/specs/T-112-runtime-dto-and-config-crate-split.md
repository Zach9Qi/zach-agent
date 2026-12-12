---
status: done
updated: 2026-12-12
task: T-112
---

# T-112 拆解 `agent-runtime` 为 `runtime-dto`、`runtime-config` 与独立 `TerminalOrchestrator`

## 目标
将 `crates/agent-runtime` 中混杂的纯 IPC DTO、静态配置/目录/计费与 PTY 终端编排按严格无环、零网络零异步边界拆离，使跨端契约层与配置层可独立编译复用，并为 `T-114` 的 `ts-rs` 契约生成建立极轻底座（见 [ADR-0029](../architecture/adr/0029-runtime-crate-split-frontend-state-and-ts-codegen.md) 第 1 节）。

## 范围
- 前置依赖：须在 [T-108](T-108-approval-core-and-ipc-redesign.md) 合并入 `main` 后实施（确保按 `ADR-0028` 新版极简 `policy.json` 与 `agent-core::ShellKind` 边界拆解）。
- 做：
  1. **下沉模型与路径前缀纯原语至 `crates/agent-core/`**：将无网络、无异步的 `MAX_MODEL_ID_CHARS`、`normalize_model_id`（来自 `provider-common`）与 `DEFAULT_API_PATH_PREFIX = "/v1"`（来自 `provider-openai-chat`）下沉至 `agent-core` 并由原 crate 重导出，彻底消除 `runtime-config` 对含 `tokio`/`reqwest` 的 `provider-common`/`provider-*` 依赖。
  2. **新增 `crates/runtime-dto/`**：迁入原 `crates/agent-runtime/src/dto/*` 全部跨端传输类型与 `IpcError`（不新增任何非 IPC 后端内部枚举）；生产依赖严格限定为 `agent-core`、`security-redact`、`serde`、`serde_json`，配置 `[lints] workspace = true` 与 `#![forbid(unsafe_code)]`；将耦合外部 crate 的转换（`AuthModeDto <-> AuthMode`、`command-guard::ShellSyntax`、`terminal-pty::*` 及未随 `ShellKind` 迁入 `agent-core` 时的 `TerminalShellPreferenceDto::display_name`）迁入 `crates/agent-runtime/src/dto_convert/` 自由函数；保留 `dto/{compaction,stream}.rs` 与 `agent-runtime/src/runtime/progress.rs` 共用的 `non_blank_model`、`project_message_start_usage`、`project_partial_usage` 在 `crates/runtime-dto` 内并由 `pub(crate)` 放宽为 `pub`；在 `crates/agent-runtime/src/lib.rs` 同时保留 `pub use runtime_dto as dto;` 与原有顶层符号 `pub use runtime_dto::{...};`。
  3. **新增 `crates/runtime-config/`**：迁入 `config_store.rs`、`model_refs.rs`、`model_overrides.rs`、`model_catalog.rs`（含计费与迁入 `crates/runtime-config/data/model-catalog.generated.json` 的内嵌目录快照）、`provider_config.rs`、`provider_presets.rs`（纯数据预设注册表与 `ResolvedConnection`，后端内部枚举 `OpenAiChatSystemRole` 定义于 `crates/runtime-config` 内而不进入 `runtime-dto`，`DEFAULT_API_PATH_PREFIX` 从 `agent_core` 导入）、`policy_config/`（`ADR-0028` 落地后的三文件模块，内置 `DEFAULT_PROTECTED_PATHS` 断开原 `policy_config <-> approval` 环，并复用零依赖纯同步原语 `command-guard::extract_safe_command_prefix` 执行持久化命令前缀二次核验）与 `settings_config.rs`；生产依赖仅限 `runtime-dto`、`agent-core`、`workspace-sandbox`、`command-guard`、`url`、`serde`、`serde_json`，严禁 `provider-common`、`provider-*`、`tokio`、`reqwest`、`terminal-pty`、`approval-policy`、`tool-*`、`storage-sqlite`、`tauri*`。
  4. **适配器构造器与 `TerminalOrchestrator` 收口**：在 `crates/agent-runtime/src/runtime/provider_builders.rs` 收口 `to_{anthropic,openai_chat,openai_responses}_config` 构造器（完成 `runtime_config::OpenAiChatSystemRole -> provider_openai_chat::SystemRole` 与 `dto_convert` 映射）；将 `pty_ops.rs` 与 `state.rs` 的终端专属状态（`shell_probe`、`pty`、`TerminalWatchCancellation`）收口为独立可构造的 `TerminalOrchestrator`，`ChatRuntime` 组合持有并薄转发，`terminal_ops.rs` 留在组合层协调 `settings` 写锁与 `SessionTrust` 失效。
  5. **同步守卫、脚本、路由与架构总览**：更新根 `Cargo.toml`、`scripts/sync-model-catalog.ts:35-41` 与 `scripts/sync-model-catalog.test.ts`（快照与预设路径指向 `crates/runtime-config/`）、`src-tauri/tests/workspace_layering/{dep_closures,support,anti_copy_and_guards}.rs`（新增 `FORBIDDEN_RUNTIME_DTO_DEPS` / `FORBIDDEN_RUNTIME_CONFIG_DEPS` 与新 crate 源码扫描、将 `MAX_MODEL_ID_CHARS` 与 `DEFAULT_API_PATH_PREFIX` 均纳入 `agent-core` 唯一常量守卫）、`src-tauri/tests/layering.rs:757-905`（指向 `crates/agent-runtime/src/runtime/provider_builders.rs`）、`harness/bin/ci_scope.py` 与 `harness/tests/test_ci_scope.py`（跨端路径更新至 `crates/runtime-dto/src/` 与 `crates/runtime-config/src/{provider_presets,model_catalog}.rs`）、`src/test/ipc-golden-contract.test.ts` DTO 扫描根目录，以及 `docs/architecture/overview.md` 的 Rust 目录与 Crate 级依赖边界。
- 不做：
  - 不引入 `ts-rs` 依赖或修改 `src/types/ipc-*.ts` 契约结构（归 `T-114`）。
  - 不改动前端生产代码 `src/{app,features,services,shared,lib}/` 与 `eslint.config.js`（归 `T-113`）。
  - 不修改任何运行期语义、IPC 线协议或 SQLite Schema。

## 行为规格
1. **严格同步无网络依赖闭包**：
   - 给定 `Cargo.lock` 与工作区全部 `Cargo.toml`，当运行 `workspace_layering` 依赖闭包测试时，那么 `runtime-dto` 的传递依赖闭包零 `command-guard`/`workspace-sandbox`/`tokio`/`reqwest`/`provider-common`/`provider-*`/`terminal-pty`/`approval-policy`/`tool-*`/`storage-sqlite`/`tauri*`，`runtime-config` 的传递依赖闭包零 `tokio`/`reqwest`/`provider-common`/`provider-*`/`terminal-pty`/`approval-policy`/`tool-*`/`storage-sqlite`/`tauri*`（仅依赖零外部依赖的 `command-guard`/`workspace-sandbox` 纯同步原语），`agent-runtime` 仍零 `tauri*`/`keyring`/`storage-sqlite`。
2. **目录同步、契约与运行期零回归**：
   - 给定全部既有 Rust 测试、`bun run catalog:check` 与前端跨端契约测试，当完成拆解后运行时，那么 36 项 Tauri 命令、黄金线协议、DTO 双向扫描、内嵌模型目录快照检查与 `test_ci_scope.py` 均零回归通过。
3. **`TerminalOrchestrator` 独立可构造**：
   - 给定注入 `ShellProbe` 与 `PtyManager` 的 `TerminalOrchestrator`，当脱离完整 `ChatRuntime` 独立创建会话、监听状态与触发关闭取消时，那么终端生命周期与 `awaiting_input` 事件行为与组合运行态完全一致。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `runtime-dto` 与 `runtime-config` 独立编译测试全绿且依赖闭包/防复制守卫锁定边界 | `cargo test -p runtime-dto -p runtime-config` 与 `cargo test -p zach-agent --test integration workspace_layering` |
| A2 | `agent-runtime`、`src-tauri` 全部集成/分层测试与 `TerminalOrchestrator` 单测全绿 | `cargo test --workspace` |
| A3 | 模型目录快照检查、跨端 DTO 扫描与 `ci_scope` 回归全绿 | `bun run catalog:check`、`bun run test -- src/test/ipc-golden-contract.test.ts scripts/sync-model-catalog.test.ts` 与 `python -m unittest harness/tests/test_ci_scope.py` |
| A4 | 完整本地门禁全绿（含 Clippy、arch 与文档检查） | `python harness/bin/hx.py gate` |

## 设计要点
- 落地前需核对 `T-108` 合入后的 `dto/`、`policy_config.rs` 与 `agent-core::ShellKind` 最终符号；`provider_presets.rs` 移除 `to_*_config` 后完全只依赖 `runtime-dto`、`agent-core` 与 `url`，自然断开对 3 个协议适配器的耦合。
- 与 `T-113` 处于 Wave 1 并行窗口：二者生产代码 0 重叠，仅在 `harness/bin/ci_scope.py`、`harness/tests/test_ci_scope.py` 与 `docs/architecture/overview.md` 存在互不相交的局部行更新，合并时按先后顺序轻松合并。

## 待澄清
无。
