---
status: done
updated: 2026-12-02
task: T-012
---

# T-012 Tauri 对话桥接与最小运行时组装

## 目标
在 `src-tauri/` 内将 `agent-core`（[T-009](T-009-react-loop.md)）、`provider-anthropic`（[T-010](T-010-provider-anthropic.md)）与 `KeychainCredentialStore`（[T-011](T-011-keychain-credentials.md)）组装为可执行对话运行时，暴露最小授权的 IPC 命令与 `Channel` 事件流，并实现跨平台无边框窗口构建与全链路密钥/错误脱敏。

## 范围
- **做**：
  - `src-tauri/Cargo.toml`：引入 `provider-anthropic`、`serde_json`、`tokio`（含 `rt`/`sync`/`time`/`macros`）与 `reqwest`（对齐 `crates/provider-anthropic/Cargo.toml`：`default-features = false` 及 `json`、`stream`、`native-tls`、`http2`、`charset`、`system-proxy`）；在 `[dev-dependencies]` 为 `tauri` 开启 `test` 特性，为 `tokio` 补充 `net`、`io-util`、`rt-multi-thread`。
  - 按 [ADR-0010](../architecture/adr/0010-tauri-ipc-streaming-and-window-shell.md) 落地后端模块（保持紧凑，不新建多余抽象 crate）：
    - **非敏感连接配置（`src-tauri/src/config.rs`）**：管理 `provider = "anthropic"`、`model`（非空，默认 `"claude-sonnet-4-5"`）、`base_url`（默认 `DEFAULT_BASE_URL`；仅允许 `http://` 或 `https://`，非空 host，严禁内嵌 `user:pass@` 凭据段）与 `auth_mode`（默认 `ApiKey`）；`connection.json` 须先确保父目录存在，并在**同一父目录下创建临时文件写入后 `rename` 原子替换**（支持测试注入临时目录）；结构体与落盘 JSON 严禁含任何密钥字段。
    - **内存权威存储与运行时驱动（`src-tauri/src/runtime.rs`）**：实现 `InMemoryStorage: agent_core::Storage` 托管会话元数据与完整 IR 历史（含 `Thinking.opaque` 与 `RedactedThinking.opaque`）。实现按 `session_id` 互斥的 `RunRegistry`；向 `run_turn_with_sink` 传入的 `event_sink` **过滤跳过 `AgentEvent::RunFinished`**，待 `run_turn_with_sink` 返回 `Result<RunResult, CoreError>` 后**先释放 `RunRegistry` 会话锁**，再发送唯一 1 次 `run_finished`（`Err(err)` 保留原始 `CoreError` 映射结构化 `IpcError`）；RAII Drop Guard 在 task panic / abort 未发终态时**先释放会话锁再兜底发 1 次 `run_finished(failed)`**。按当次配置快照构造 `AnthropicProvider::with_client` + `AgentRuntime`（复用共享 `reqwest::Client`）。
    - **脱敏 DTO 与错误映射**：`AgentEvent` 投影为 `ChatStreamEnvelope`（`sessionId`、`runId`、per-run 从 `0` 递增 `seq`），彻底剥离 `ReasoningOpaque` 与 `ModelCompleted` 整包；`SaveConnectionConfigInput`（带 `deny_unknown_fields`，手写 `Debug` 输出 `[REDACTED]`）对空串/纯空白 `apiKey` 及 `非空 apiKey + clearApiKey: true` 互斥均报 `INVALID_INPUT`，省略/`null` 则保留既有密钥；`to_ipc_error` 对 `CoreError` 映射 `IpcErrorCode` 并二次擦除 `sk-`/`Bearer `/`x-api-key`/`authorization`。
    - **IPC 入口（`src-tauri/src/commands.rs`）**：保留 `app_info`，按 ADR-0010 第 2 节冻结的形参名与键名新增 `get_runtime_status()`、`save_connection_config(input)`、`send_message(input, on_event)`（同步查验非空文本、会话存在性与 `CredentialStore::get_secret` 后抢占锁，再启动后台流并立即返回 `StartRunAck`）与 `cancel_run(input)`；`src-tauri/src/lib.rs` 私有 `mod commands;` 并逐项 `pub use`。
    - **跨平台窗口构建**：`src-tauri/tauri.conf.json` 主窗口增加 `"create": false`；`lib.rs` 的 `.setup` 通过 `WebviewWindowBuilder::from_config` 创建窗口，`#[cfg(target_os = "macos")]` 追加 `.decorations(true).title_bar_style(TitleBarStyle::Overlay).hidden_title(true)`，Windows/Linux 维持 `decorations: false`。
    - **最小授权与契约守卫**：同步更新 `src-tauri/build.rs`（`AppManifest::commands` 注册全部 5 个命令）与 `src-tauri/capabilities/default.json`（仅允许 `windows: ["main"]` 访问 5 项窗口权限与 5 项应用 `allow-*` 命令）。扩展 `src-tauri/tests/config_contract.rs`：**枚举 `src-tauri/capabilities/*.json` 断言仅存在 `default.json`**，并校验 `build.rs`、`commands`、`capabilities` 与 `tauri.conf.json` 一致性。
  - **测试（无外网、不读写宿主机真实钥匙串或用户配置目录）**：
    - `src-tauri/tests/` 新增 IPC 契约测试（参考 `tests/app_info.rs`），锁定全部 5 个命令 JSON 入参键名、DTO `camelCase` 字段与 `deny_unknown_fields`、`ChatStreamEnvelope` 标签与 `IpcErrorCode` 枚举；
    - 覆盖 URL 校验（拒绝 `file://`/空 host/`user:pass@`）、空串/互斥 `apiKey` 拒绝、`connection.json` 原子写入恢复、多轮 `Thinking.opaque` 保留不出 DTO、同步拒登（缺失密钥 `MISSING_API_KEY`、钥匙串故障 `CREDENTIAL_ERROR`、空输入、同会话并发 `RUN_ALREADY_ACTIVE`）、收到 `run_finished` 后立刻续聊不误报重入、幂等取消、`MaxStepsExceeded` 终态、panic/abort RAII Guard 先解锁后兜底唯一 `run_finished(failed)`、错误脱敏与基于 `mock_builder` + `generate_context!()` 的 ACL 负向测试。
- **不做**：
  - 不修改 `crates/agent-core/`、`crates/provider-anthropic/`、`crates/storage-sqlite/`；
  - 不接入 SQLite（`T-018`）、OpenAI 适配器（`T-024`）、内置工具与审批（`T-021`/`T-022`/`T-023`）或上下文预算（`T-025`）；
  - 不修改前端代码（留给 `T-013`）。

## 行为规格
- 给定首次初始化运行时且内存钥匙串为空，当调用 `get_runtime_status`，那么返回宿主机平台、默认模型 `"claude-sonnet-4-5"`、默认网关及 `apiKeyConfigured: false`，响应不含任何密钥字段。
- 给定调用 `save_connection_config` 传入合法参数与 `apiKey = "sk-ant-secret-1"`，当检查 `get_runtime_status`、`connection.json` 磁盘文件及 `Debug` 输出，那么 `apiKeyConfigured == true` 且文件与返回值中均无 `"sk-ant-secret-1"`；若后续仅改 `model` 且省略/`null` `apiKey`，那么原密钥保留；若传入 `clearApiKey: true`，那么密钥删除且 `apiKeyConfigured == false`。
- 给定向 `save_connection_config` 传入 `""`/纯空白 `apiKey`、同时传入非空 `apiKey` 与 `clearApiKey: true`、非 `http`/`https` 的 `baseUrl`（如 `file:///etc/passwd`）、空 host 或含 `https://user:pass@api.example.com` 内嵌凭据 URL，那么均被同步拒绝返回 `INVALID_INPUT` 且不改写钥匙串与 `connection.json`。
- 给定已配置密钥与本地 `TcpListener` mock server，当 `sessionId = null` 调用 `send_message`，那么立即返回 `StartRunAck { sessionId, runId }` 并在 `Channel` 依序收到 `seq` 从 `0` 连续递增的 `run_started`、`step_started`、`text_delta`、`step_finished`、`run_finished(completed)`（`thinking_delta` 仅含文本、绝不含 `signature`）；携带同一 `sessionId` 发送第 2 句时后端自动向 mock server 回传第 1 轮历史及签名；在前端收到 `run_finished` 的同一微任务立刻发起第 3 轮时不再因并发锁未释放而报 `RUN_ALREADY_ACTIVE`。
- 给定未配置密钥（`get_secret` 返回 `Ok(None)`）、钥匙串硬件/权限报错（`get_secret` 返回 `Err`）、或同一 `session_id` 正在运行中重入 `send_message`，那么 `send_message` 在启动后台任务前同步拒登，分别返回 `MISSING_API_KEY`、`CREDENTIAL_ERROR`、`RUN_ALREADY_ACTIVE`，不新建空会话、不占锁且不向 `Channel` 发送 `run_finished`；给定流式进行中点击取消或 `cancel_run` 作用于不存在/已结束运行，那么分别幂等返回 `{ accepted: true }`（并收敛到单条 `run_finished(cancelled)`）或 `{ accepted: false }`。
- 给定 mock server 返回携带伪造密钥片段的 `401`、流中途断连、`AgentRuntime` 达到 `MaxStepsExceeded`、或后台任务触发 panic / abort 提前退出，那么锁均先于终态释放，且各自仅收到唯一 1 次对应 `run_finished`（`failed` 含脱敏后 `PROVIDER_ERROR`/`INTERNAL_ERROR` 结构，或 `max_steps_exceeded`）。
- 给定构造 `tauri::test::mock_builder` 载入 `generate_context!()`，当使用 `"main"` 窗口本地 Origin 调用已授权的 5 个命令时全部通过；当从非 `"main"` 窗口、远端 Origin 调用命令或任意窗口调用未声明的 `plugin:event|listen` 时均被 `RuntimeAuthority` 拒绝。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `src-tauri` 全部单测与集成测试（配置校验与同目录原子写、并发锁先释放顺序、幂等取消、`MaxStepsExceeded`/panic 兜底、`Thinking.opaque` 隔离、mock HTTP 流与脱敏）通过，无 `#[ignore]` | `cargo test -p zach-agent` |
| A2 | 分层规则、IPC 入参/DTO 契约测试、配置契约（含 `capabilities/*.json` 枚举仅存 `default.json`）与真实 ACL 负向测试通过 | `cargo test -p zach-agent --tests` |
| A3 | 全工作区格式化、clippy、全量单测及 slop/测试完整性/文档门禁通过 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && python harness/bin/hx.py check slop && python harness/bin/hx.py check tests && python harness/bin/hx.py check docs` |

## 设计要点
- 对齐 [ADR-0010](../architecture/adr/0010-tauri-ipc-streaming-and-window-shell.md)。
- 注意 `src-tauri/tests/layering.rs`：`#[tauri::command]` 仅能写在 `src/commands.rs` 或 `src/commands/`，且 `lib.rs` 私有声明 `mod commands;` 并逐项 `pub use`；`src-tauri/src/keychain.rs` 严禁引入 `fs`/`log`/`println`，非敏感 `connection.json` 读写放在 `src-tauri/src/config.rs`。
- `T-018` 到来时只需替换 `InMemoryStorage` 为 `crates/storage-sqlite` 的 `SqliteStorage`，保持 `send_message` 与 `cancel_run` 契约不动。

## 待澄清
（无）
