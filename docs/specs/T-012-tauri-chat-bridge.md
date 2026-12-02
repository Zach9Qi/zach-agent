---
status: todo
updated: 2026-12-02
task: T-012
---

# T-012 Tauri 对话桥接与最小运行时组装

## 目标
在 `src-tauri/` 内将微内核 `agent-core`（[T-009](T-009-react-loop.md)）、`provider-anthropic`（[T-010](T-010-provider-anthropic.md)）与 `KeychainCredentialStore`（[T-011](T-011-keychain-credentials.md)）组装为可执行对话运行时，暴露最小授权的 IPC 命令与 `Channel` 事件流，并实现跨平台无边框窗口构建与全链路密钥/错误脱敏。

## 范围
- **做**：
  - `src-tauri/Cargo.toml`：引入 `provider-anthropic`、`serde_json`、`tokio` 普通依赖；在 `[dev-dependencies]` 为 `tauri` 开启 `test` 特性（复用 `tauri::test::mock_builder` 验证 ACL）。
  - 按 [ADR-0010](../architecture/adr/0010-tauri-ipc-streaming-and-window-shell.md) 落地后端模块（保持紧凑，不新建多余抽象 crate）：
    - **非敏感连接配置（`src-tauri/src/config.rs`）**：管理 `provider = "anthropic"`、`model`（默认 `"claude-sonnet-4-5"`）、合法 `http`/`https` `base_url`（默认 `provider_anthropic::DEFAULT_BASE_URL`）与 `auth_mode`（默认 `ApiKey`），原子写入应用配置目录 `connection.json`（支持测试注入临时路径）；结构体与落盘 JSON 严禁含任何密钥字段。
    - **内存权威存储与运行时管理（`src-tauri/src/runtime.rs`）**：实现 `InMemoryStorage: agent_core::Storage` 托管会话元数据与完整 IR 历史（含 `Thinking.opaque` 与 `RedactedThinking.opaque`）；实现按 `session_id` 互斥的 `RunRegistry`（RAII Guard 自动释放并发锁与句柄，保障每轮有且仅有 1 次 `run_finished` 终态）；按当次连接配置快照组装 `AnthropicProvider::with_client` + `AgentRuntime::new(...).with_storage(...)`（复用共享 `reqwest::Client` 或测试注入客户端）。
    - **脱敏 DTO 与错误映射**：`AgentEvent` 投影为 `ChatStreamEnvelope`（`sessionId`、`runId`、per-run 从 `0` 单调递增 `seq`），彻底剥离 `ReasoningOpaque` 与原始整包；`SaveConnectionConfigInput` 手写 `Debug` 输出 `[REDACTED]`，写入前转入 `SecretString` 交由 `KeychainCredentialStore` 存入 `"anthropic"`；`to_ipc_error` 将 `CoreError` 映射为稳定 `IpcError` 错误码并对残留 `sk-`/`Bearer `/`x-api-key`/`authorization` 执行二次脱敏。
    - **IPC 入口（`src-tauri/src/commands.rs`）**：保留 `app_info`，新增 `get_runtime_status`、`save_connection_config`、`send_message`（接收 `Channel<ChatStreamEnvelope>` 并立即返回 `StartRunAck`）与 `cancel_run`（幂等触发 `CancelSource::cancel()`）；`src-tauri/src/lib.rs` 仅私有 `mod commands;` 并逐项 `pub use`。
    - **跨平台窗口构建**：`src-tauri/tauri.conf.json` 主窗口增加 `"create": false`；`lib.rs` 的 `.setup` 通过 `WebviewWindowBuilder::from_config` 创建窗口，`#[cfg(target_os = "macos")]` 追加 `.decorations(true).title_bar_style(TitleBarStyle::Overlay).hidden_title(true)`，Windows/Linux 维持 `decorations: false`。
    - **最小授权与契约守卫**：同步更新 `src-tauri/build.rs`（`AppManifest::commands` 注册全部 5 个命令）与 `src-tauri/capabilities/default.json`（仅允许 `windows: ["main"]` 访问 5 个窗口控制权限与 5 个应用 `allow-*` 命令，禁 `core:default` 与 `core:event:*`）；扩展 `src-tauri/tests/config_contract.rs` 核对 `build.rs`、`commands`、`capabilities` 与 `tauri.conf.json` 一致性。
  - **测试（无外网、不读写宿主机真实钥匙串或用户配置目录）**：覆盖多轮上下文衔接（含 `Thinking.opaque` 留在 Rust 并回传 mock server 但不出 DTO）、同会话并发拒绝、幂等取消（运行中取消与已结束/无运行不报错）、流式 `seq` 连续与唯一 `run_finished` 兜底、连接配置保存/读取/清除密钥与错误脱敏、以及基于 `mock_builder` + `generate_context!()` 的真实 ACL 负向测试（非 `main` 窗口、远端 Origin、未授权命令均被拒）。
- **不做**：
  - 不修改 `crates/agent-core/`、`crates/provider-anthropic/`、`crates/storage-sqlite/`；
  - 不接入 SQLite（留待 `T-018`）、OpenAI 适配器（`T-024`）、内置工具与审批（`T-021`/`T-022`/`T-023`）或上下文预算（`T-025`）；
  - 不修改前端代码（留给 `T-013`）。

## 行为规格
- 给定首次初始化运行时且内存钥匙串为空，当调用 `get_runtime_status`，那么返回当前平台（`"macos"` / `"windows"` / `"linux"`）、默认模型 `"claude-sonnet-4-5"`、默认网关及 `apiKeyConfigured: false`，响应 JSON 不含任何密钥字段。
- 给定调用 `save_connection_config` 传入非空 `model`、合法 `baseUrl` 与 `apiKey = "sk-ant-secret-1"`，当再次调用 `get_runtime_status` 并检查磁盘配置文件 `connection.json` 与 `Debug` 输出，那么 `apiKeyConfigured == true`，磁盘配置文件与返回值中均不存在 `"sk-ant-secret-1"`；若后续仅修改 `model` 且省略 `apiKey`，那么原钥匙串密钥保留不变；若传入 `clearApiKey: true`（不可与非空 `apiKey` 同时传入），那么钥匙串条目被删除且 `apiKeyConfigured == false`。
- 给定已配置密钥并注入指向本地 `tokio::net::TcpListener` mock server 的运行时，当 `sessionId = null` 调用 `send_message` 发送首句，那么立即返回 `StartRunAck { sessionId, runId }`，并在 `Channel` 依序收到 `seq` 从 `0` 连续递增的 `run_started`、`step_started`、`text_delta`、`step_finished`、`run_finished(completed)`；若模拟流含 `thinking_delta` 与签名 `signature`，那么推送的 DTO 中仅含 `thinking_delta` 文本、绝不含 `signature`；当带上同一 `sessionId` 发送第 2 句，那么发往 mock server 的第 2 次请求自动携带第 1 轮用户/助手消息及完整签名，不要求前端传入历史。
- 给定同一 `session_id` 的第 1 轮运行处于挂起流式输出中，当再次对同一 `session_id` 调用 `send_message`，那么立即同步拒绝返回 `RUN_ALREADY_ACTIVE` 且不打断第 1 轮；当调用 `cancel_run` 触发取消，那么流尽快中断并返回单条 `run_finished(cancelled)`、并发锁随即释放；对已结束或不存在的运行再次调用 `cancel_run`，那么幂等返回 `{ accepted: false }` 不报错。
- 给定缺失密钥调用 `send_message`、或 mock server 返回携带模拟密钥片段的 `401`/断流错误，当收到终态错误或返回 `IpcError`，那么错误码规范（`MISSING_API_KEY` / `PROVIDER_ERROR`），任何错误消息都不含明文密钥，且该轮仅发出 1 次 `run_finished(failed)`。
- 给定构造 `tauri::test::mock_builder` 载入真实 `generate_context!()`，当使用 `"main"` 窗口本地 Origin 调用已授权的 5 个命令时全部通过 ACL；当从非 `"main"` 窗口（如 `"untrusted"`）、远端 Origin（如 `"https://evil.example"`）调用 `send_message` / `save_connection_config` / `cancel_run`，或任意窗口调用未在 capability 声明的 `plugin:event|listen` 时，那么均被 `RuntimeAuthority` 明确拒绝。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `src-tauri` 模块单测与集成测试（配置持久化、并发锁定、幂等取消、多轮 `Thinking.opaque` 隔离、mock HTTP 流与密钥脱敏）通过，无 `#[ignore]` | `cargo test -p zach-agent` |
| A2 | 分层规则、配置契约（`build.rs` / `capabilities/default.json` / `tauri.conf.json`）与真实 ACL 负向测试通过 | `cargo test -p zach-agent --tests` |
| A3 | 全工作区格式化、clippy、全量单测及 slop/测试完整性/文档门禁通过 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && python harness/bin/hx.py check slop && python harness/bin/hx.py check tests && python harness/bin/hx.py check docs` |

## 设计要点
- 所有设计边界对齐 [ADR-0010](../architecture/adr/0010-tauri-ipc-streaming-and-window-shell.md)。
- 注意 `src-tauri/tests/layering.rs` 约束：`#[tauri::command]` 仅能写在 `src/commands.rs` 或 `src/commands/`，且 `lib.rs` 保持私有 `mod commands;` 并逐项 `pub use` 所需测试或公开接口，严禁 `pub use commands::*`。
- `src-tauri/src/keychain.rs` 已存在禁止 `fs`/`log`/`println` 的守卫，非敏感 `connection.json` 读写放在 `src-tauri/src/config.rs`，绝不修改 `keychain.rs` 违背其隔离红线。
- `T-018` 到来时只需替换 `InMemoryStorage` 为 `crates/storage-sqlite` 的 `SqliteStorage`，保持 `send_message` 与 `cancel_run` 契约不动。

## 待澄清
（无）
