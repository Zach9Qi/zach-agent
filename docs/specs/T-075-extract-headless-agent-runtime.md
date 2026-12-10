---
status: todo
updated: 2026-12-10
task: T-075
---

# T-075：抽离无头 `crates/agent-runtime` 与 `src-tauri` 薄壳回归

## 目标

按 [ADR-0024](../architecture/adr/0024-headless-agent-runtime-and-turn-outcomes.md) 第 1 节，将 `src-tauri/src/` 中约 8,000 行与桌面壳无关的领域子系统（含运行期审批会话记忆与工作区装配）抽离至独立无头 crate `crates/agent-runtime/`，让 `src-tauri/` 回归约 800 行纯桌面薄壳并支持未来独立编译无头 CLI/Server，同时保持全部 25 个 Tauri IPC 命令契约与前端行为零回归。

## 范围

- **含**：
  - **新建无头 crate `crates/agent-runtime/`**：
    - 承接配置与预设（`config_store`、`provider_config`、`provider_presets`、`policy_config`、`settings_config`、`model_refs`）、完整 `dto/`（含从 `commands.rs` 迁入的 `AppInfo`）、`session_projection`、`workspace`、统一模块化的运行期审批子域 `approval/{mod,session,assembly}.rs`（整合原 `src-tauri/src/approval.rs` 中的 `SessionApprovalStore`、`SessionApprovalHook`、`SessionAlwaysGrant`、`validate_always_upgrade`、`is_eligible_for_session_always` 及原 `src-tauri/src/approval/assembly.rs` 中的 `DEFAULT_DENIED_PATH_PATTERNS` 与工作区工具/策略装配，消除两套模块风格混用，并保持 `crates/approval-policy` 仅承载无状态策略评估引擎且零 `tool-terminal`/`dto` 依赖），以及 `runtime/*`（`InMemoryStorage`、`TurnFileSnapshotHook`、`rewind_ops`、`turn_runner`、`profile_ops`、`model_sync`、`model_probe`、`terminal_ops`、`session_ops`、`approval_flow`、`registry`、`progress`）。
    - 新增 `pub trait StreamSink: Send + Sync { fn send(&self, envelope: ChatStreamEnvelope) -> Result<(), String>; }` 替代 `tauri::ipc::Channel<ChatStreamEnvelope>`；用 `url::Url` 与 `tokio::task::{spawn, spawn_blocking, JoinHandle}` 替代原 14 处 `tauri::Url` 与 `tauri::async_runtime`。
    - 拆分 `ChatRuntime`（沿用原名，避免与 `agent_core::AgentRuntime` 撞名）的 20 个扁平字段为 4 个组合式子状态/服务，对外保持全部运行时方法与并发锁语义（先释放槽位与审批锁、再发唯一 1 次 `run_finished`；跨凭据+配置写锁屏障）不变；将原 `src-tauri/src/{approval,provider_config}.rs` 中超 250 行的内联测试一并迁至独立 `tests.rs` 或 `tests/`。
    - 统一跨模块重复小工具：`now_unix_ms`、`duration_to_ms`、`is_first_token_*`、`ToolOutput` 脱敏遍历与 `validate_model`（复用 `provider_common::normalize_model_id`）；删除 `src-tauri/src/stream_redact.rs`，在 `crates/agent-runtime` 中直接以薄类型别名/构造辅助复用 `security_redact::LineRedactor<(String, ToolOutputChannel)>`（保持 `security-redact` 零 `agent-core` 依赖，严守 `G-01`）。
  - **`src-tauri/` 薄壳化与测试/守卫归位**：
    - `src-tauri/src/` 仅保留 `main.rs`、`lib.rs`、`commands.rs`（含约 10 行 `TauriChannelSink` 实现 `StreamSink`、`app_info` 注入 `env!("CARGO_PKG_VERSION")`）、`navigation.rs`、`keychain.rs`。
    - 收窄 `src-tauri/src/lib.rs` 的 `pub use` 暴露面；无头业务集成测试与 `stream_redact` 测试迁入 `crates/agent-runtime/tests/`（同步更新 `stream_redact.rs` 的导入与源码路径校验），桌面壳权限/窗口/ACL 与 Tauri command 接线测试留在 `src-tauri/tests/`。
    - 同步更新 `src-tauri/tests/workspace_layering.rs`（新增 `agent-runtime` 零 `tauri*`/`wry`/`tao`/`keyring`/`storage-sqlite`/`rusqlite` 生产依赖闭包断言）、`src-tauri/tests/layering.rs:965-985`（将 `G-11` 运行期硬编码守卫扫描目标衔接至 `crates/agent-runtime/src/approval/`）、`src/test/ipc-golden-contract.test.ts`（如涉及 Rust DTO 扫描路径）与 `harness/bin/ci_scope.py`（`crates/agent-runtime/src/dto/` 触发 `rust` + `frontend`）。
- **不含**：
  - 不修改 SQLite Schema v5 或 `StepTrace::boundary`（归 [T-076](T-076-schema-v6-turn-outcomes-and-remove-boundary-sentinel.md)）。
  - 不修改任何对外 IPC 命令名、参数形状、错误码或事件信封 JSON 格式。
  - 不改动前端业务组件与 UI 样式。

## 行为规格

1. **无头独立编译与运行**：
   - `cargo check -p agent-runtime` 与 `cargo test -p agent-runtime` 在不启用 `tauri`/`keyring`/`storage-sqlite` 的情况下独立通过，并支持注入自定义 `Arc<dyn StreamSink>`、`Arc<dyn CredentialStore>` 与 `Arc<dyn Storage>` 执行完整多轮对话、审批挂起与三阶段回退。
2. **Tauri 桌面壳行为等价**：
   - 全部 25 个 `#[tauri::command]` 经 `TauriChannelSink` 转发流事件，通道发送失败/前端关闭时的取消与槽位释放行为与迁移前完全一致。
   - `configure_builder` 仍按 `ADR-0010`/`ADR-0021` 在 `.setup` 中从 `app_config_dir` 加载三份配置文件、从 `app_data_dir/zach-agent.sqlite` 打开 `SqliteStorage` 并注入 `KeychainCredentialStore`。
3. **安全与分层不变量**：
   - `crates/agent-runtime` 生产依赖闭包不含任何桌面壳、系统钥匙串或 SQLite 依赖；`crates/approval-policy` 生产依赖闭包不含 `tool-fs`/`tool-terminal`。
   - `src-tauri/src/` 生产代码总量收敛至 ≤ 1,000 行（目标约 800 行），且所有生产文件满足 `hx check arch`（≤ 650 行）。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `crates/agent-runtime` 独立无头编译并通过全部迁移后的运行时、会话审批与流式脱敏测试 | `cargo test -p agent-runtime; cargo test -p approval-policy` |
| A2 | `workspace_layering` 与 `layering` 含正反样例证明能拦住 `agent-runtime` 引入 `tauri`/`keyring`/`storage-sqlite`、`security-redact` 引入 `agent-core`、`approval-policy` 引入 `tool-*` 以及 `agent-runtime/src/approval/` 硬编码内置工具名，且真仓断言全绿 | `cargo test -p zach-agent --test integration layering; cargo test -p zach-agent --test integration workspace_layering` |
| A3 | `src-tauri` 全部桌面壳测试（ACL、窗口导航、keychain、IPC 黄金契约与 command 接线）及前端 `ipc-golden-contract` 全绿 | `cargo test -p zach-agent; bun run test -- src/test/ipc-golden-contract.test.ts` |
| A4 | `src-tauri/src/` 仅保留桌面壳模块（≤ 1,000 生产行），`src-tauri/src/stream_redact.rs` 已删除并由 `agent-runtime` 复用 `security_redact::LineRedactor`，`AppInfo` 归位 `dto/`，`src-tauri/src/lib.rs` 导出面显著收窄 | 静态核查 `src-tauri/src/` + `python harness/bin/hx.py check arch` |
| A5 | 全量本地门禁通过（含 `ci_scope` 对新 DTO 路径的测试） | `python harness/bin/hx.py gate` |

## 设计要点

- 完整边界与 `StreamSink` 签名见 [ADR-0024](../architecture/adr/0024-headless-agent-runtime-and-turn-outcomes.md) 第 1 节。
- **跨端分域联动**：原 `src-tauri/src/dto/` 迁至 `crates/agent-runtime/src/dto/` 后，必须同步更新 `harness/bin/ci_scope.py` 的 `BOTH_RS_FE_UNIT_PREFIXES` 与 `harness/tests/test_ci_scope.py`，确保修改 Rust DTO 依然自动触发前端契约单测。
- **测试文件迁移遵循 `test-waivers.json` 规则**：若需将原 `src-tauri/tests/` 中的无头集成测试文件整文件移动至 `crates/agent-runtime/tests/`，须先在 `crates/agent-runtime/tests/` 保持全部测试用例完整等价迁入，并按 `AGENTS.md` / `test-waivers.json` 流程登记整文件移动说明由人类确认，或在 `src-tauri/tests/` 保留桌面壳子集测试文件（不删文件）。

## 待澄清

- 无。
