---
status: accepted
updated: 2026-12-03
---

# ADR-0010 Tauri IPC 事件流、运行生命周期、密钥边界与跨平台窗口契约

## 背景

[M1 执行计划](../../exec-plans/active/M1-desktop-assistant.md) 第二批底座模块（`T-011` 钥匙串、`T-014`/`T-015` 协议适配、`T-016` SQLite 存储、`T-020` 审批策略）已落地。下一批纵向切片（[T-012](../../specs/T-012-tauri-chat-bridge.md) 与 [T-013](../../specs/T-013-minimal-chat-workbench-ui.md)）需把 `agent-core`（`T-009`）、`provider-anthropic`（`T-010`）与 `KeychainCredentialStore`（`T-011`）接入桌面壳与双栏 UI，达成“能真实对话”里程碑。

事件流传输机制、IPC 参数绑定与 DTO 脱敏边界、会话锁释放与终态顺序、会话历史权威源、最小连接配置入口（在完整设置页 `T-024` 之前闭环）、capability 最小授权，以及 macOS 原生 `Overlay` 交通灯与 Windows 自绘控件的窗口构造机制跨后端与前端并延续至 `T-018`、`T-019`、`T-023`、`T-024`，因此在此冻结契约。

## 决策

### 1. 事件流传输与单轮生命周期（`tauri::ipc::Channel`）

- **单调用绑定流通道**：`send_message` 命令接收 `on_event: tauri::ipc::Channel<ChatStreamEnvelope>` 参数，不采用全局 `app.emit` / `listen` 事件总线。`Channel` 在 Tauri 2.13 中绑定调用方 Webview 回调并自带递增序号保序；超过内联阈值的大载荷走内置 `plugin:__TAURI_CHANNEL__|fetch`（Tauri 2.13 运行时对该内置命令豁免 ACL 校验），无需放开 `core:event:*` 权限。
- **异步启动、锁先释放、再发唯一终态**：
  1. `send_message` 同步前置检查阶段依次校验 `content` 非空、非空 `sessionId` 存在、`CredentialStore::get_secret("anthropic")` 状态（`Ok(None)` 立即拒登 `MISSING_API_KEY`，`Err(_)` 立即拒登 `CREDENTIAL_ERROR`，均不创建空会话、不占锁、不发 `Channel` 事件）及 `RunRegistry` 会话并发锁抢占（重入拒登 `RUN_ALREADY_ACTIVE`）。全部通过后再在 `Storage` 建会话（若需要）、读取连接配置快照并 `tauri::async_runtime::spawn` 后台运行 `AgentRuntime::run_turn_with_sink`，命令本身立即返回 `Ok(StartRunAck { sessionId, runId })`。
  2. `AgentRuntime::execute_turn` 在返回 `Ok(RunResult)` / `Err(CoreError)` 前即调用 `event_sink(&AgentEvent::RunFinished)` 且 `finish_failed` 已将错误扁平为 `String`。因此注入 `run_turn_with_sink` 的 `event_sink` **过滤并跳过 `AgentEvent::RunFinished` 不直接转发**；待 `run_turn_with_sink` 正式返回 `Result<RunResult, CoreError>` 后，后台任务**先释放 `RunRegistry` 会话锁**，再根据返回值映射构造唯一 1 次 `run_finished` 事件发出（`Err(err)` 保留原始 `CoreError`，经 `to_ipc_error(&err)` 产生完整结构化 `error: IpcError`）。
  3. 后台任务持有 RAII Drop Guard：仅当任务因 panic / abort / 意外 unwind 未正常发出终态时，Guard 在 `Drop` 中**先释放 `RunRegistry` 会话锁，再兜底发出唯一 1 次 `run_finished { outcome: "failed", usage: default, error: { code: "INTERNAL_ERROR", ... } }`**。
  4. Tauri 2 中 `Channel` 参数经 `JavaScriptChannelId::channel_on` 构造，Rust `Drop` 会向前端发送 `{ end: true }` 底层清理信号以注销回调，但 JS 业务回调 `onmessage` 本身不会收到结束通知。因此每条事件携带 per-run 从 `0` 单调递增的 `seq: u64` 与 `runId`；前端 `services/chat.ts` 仅处理匹配当前活跃 `runId` 的事件，收到 `run_finished` 后将 `channel.onmessage` 重置为空操作 `() => {}` 并丢弃引用。

### 2. IPC 命令绑定、完整 DTO 定义与密钥脱敏边界

全部应用命令统一置于 `src-tauri/src/commands.rs`（或 `src/commands/`），在 `src-tauri/build.rs` 显式登记。所有输入/输出结构体统一 `#[serde(rename_all = "camelCase")]`；输入结构体同时启用 `#[serde(deny_unknown_fields)]`。前端 `invoke(cmd, args)` 键名严格与下列 Rust 形参名一致：

| 命令 | 权限标识 | Rust 形参签名与前端 `invoke` 键名 | 返回值 |
|---|---|---|---|
| `app_info` | `allow-app-info` | `()`；`invoke("app_info")` | `AppInfo` |
| `get_runtime_status` | `allow-get-runtime-status` | `()`；`invoke("get_runtime_status")` | `RuntimeStatusDto` |
| `save_connection_config` | `allow-save-connection-config` | `(input: SaveConnectionConfigInput)`；`invoke("save_connection_config", { input })` | `Result<RuntimeStatusDto, IpcError>` |
| `send_message` | `allow-send-message` | `(input: SendMessageInput, on_event: Channel<ChatStreamEnvelope>)`；`invoke("send_message", { input, onEvent })` | `Result<StartRunAck, IpcError>` |
| `cancel_run` | `allow-cancel-run` | `(input: CancelRunInput)`；`invoke("cancel_run", { input })` | `Result<CancelRunAck, IpcError>` |

- **DTO 字段精确定义（均 `camelCase`）**：
  - `RuntimeStatusDto`：`{ platform: "macos" | "windows" | "linux", provider: "anthropic", model: string, baseUrl: string, authMode: "api_key" | "bearer", apiKeyConfigured: boolean }`。
  - `SaveConnectionConfigInput`：`{ model: string, baseUrl: string, authMode: "api_key" | "bearer", apiKey?: string | null, clearApiKey?: boolean }`。
  - `SendMessageInput`：`{ sessionId?: string | null, content: string }`；`StartRunAck`：`{ sessionId: string, runId: string }`。
  - `CancelRunInput`：`{ sessionId: string, runId?: string | null }`；`CancelRunAck`：`{ accepted: boolean }`。
  - `IpcError`：`{ code: IpcErrorCode, message: string, retryable: boolean }`，其中 `IpcErrorCode` 在本批固定为 `"INVALID_INPUT" | "MISSING_API_KEY" | "CREDENTIAL_ERROR" | "RUN_ALREADY_ACTIVE" | "PROVIDER_ERROR" | "STORAGE_ERROR" | "INTERNAL_ERROR"`（后续由 [ADR-0012](0012-builtin-tools-session-workspace-and-in-stream-approval.md) 第 5 节新增 `"INVALID_WORKSPACE"`）。
  - `TokenUsageDto`：`{ inputTokens: number, outputTokens: number, cacheReadTokens?: number, cacheCreationTokens?: number, reasoningTokens?: number, totalTokens?: number }`。
  - `ChatStreamEnvelope`：`{ sessionId: string, runId: string, seq: number }` 展平内层 `#[serde(tag = "type", rename_all = "snake_case")]` 枚举：`run_started`、`step_started { stepIndex: u32 }`、`text_delta { stepIndex: u32, blockIndex: u32, delta: string }`、`thinking_delta { stepIndex: u32, blockIndex: u32, delta: string }`、`step_finished { stepIndex: u32 }`、`run_finished { outcome: "completed" | "cancelled" | "max_steps_exceeded" | "failed", usage: TokenUsageDto, error?: IpcError }`（后续由 [ADR-0011](0011-sqlite-persistence-and-trace-timeline-contract.md) 扩展 `tool_call_*`/`redacted_thinking`，由 [ADR-0012](0012-builtin-tools-session-workspace-and-in-stream-approval.md) 扩展 `approval_requested`/`approval_resolved`）。
- **连接配置与凭据边界（衔接 `T-024`）**：
  - 非敏感配置默认采用 `AnthropicConfig::default()` 与模型 `"claude-sonnet-4-5"`，同目录临时文件写后 `rename` 原子落盘至 `app_config_dir/connection.json`（测试支持路径注入）。`baseUrl` 仅允许 `http://` 或 `https://`、须含有效 host，严禁内嵌 `user:pass@` 凭据段，违者报 `INVALID_INPUT`。
  - `SaveConnectionConfigInput.apiKey`：省略/`null` 保留既有密钥；传入 `""` 或纯空白报 `INVALID_INPUT`（前端留空时不传该键）；非空 `apiKey` 与 `clearApiKey: true` 同时传入报 `INVALID_INPUT`。非空密钥立即转入 `SecretString`（结构体手写 `Debug` 输出 `[REDACTED]`）存入 `KeychainCredentialStore("anthropic")`；`clearApiKey: true` 调用 `delete_secret("anthropic")`。前端 `localStorage` 仅存主题偏好，严禁存密钥。
- **`AgentEvent` 脱敏投影与错误二次擦除**：映射期彻底剥离 `Thinking.opaque`（`signature`）、`RedactedThinking.opaque` 与 `ModelCompleted` 整包；`to_ipc_error` 在 `provider-anthropic` / `keychain.rs` 之上再次擦除 `sk-`、`Bearer `、`x-api-key`、`authorization` 等模式。

### 3. 会话历史权威源、多轮流转与并发取消

- **后端 `Storage` 为唯一权威源**：`T-012` 在 `src-tauri/` 实现 `InMemoryStorage: agent_core::Storage` 注入 `AgentRuntime::with_storage`；`T-018` 直接替换为 `SqliteStorage` 并新增列表/加载命令，对话主链路不变。前端只传可选 `sessionId` 与本轮 `content`，使 `Thinking.opaque` 留在 Rust 供同会话多轮回传。
- **并发与取消**：`RunRegistry` 按 `session_id` 互斥至多 1 个活跃运行，不同会话互不阻塞。`cancel_run` 对不存在或已结束的运行幂等返回 `{ accepted: false }`；点击“新建会话”时前端先发 `cancel_run` 再本地重置 `activeSessionId = null` 并过滤旧 `runId` 事件。每轮按当前配置快照创建 `AnthropicProvider::with_client`（共享 `reqwest::Client`）与 `AgentRuntime`。

### 4. Capability 最小授权

`src-tauri/capabilities/` 目录内**仅允许存在 `default.json`**，绑定 `"windows": ["main"]`，仅显式列出 6 项窗口控制权限（`core:window:allow-{start-dragging,minimize,toggle-maximize,internal-toggle-maximize,is-maximized,close}`）与最小应用命令权限（本批 5 项后续分别由 [ADR-0011](0011-sqlite-persistence-and-trace-timeline-contract.md) 扩至 9 项、由 [ADR-0012](0012-builtin-tools-session-workspace-and-in-stream-approval.md) 扩至 11 项及 `"dialog:allow-open"`），严禁 `core:default`、`core:event:*`、`"dialog:default"` 或任意通配权限。

### 5. 跨平台无边框窗口（macOS `Overlay` vs Windows 自绘）与运行时检测

- `src-tauri/tauri.conf.json` 保留唯一主窗口配置（`label: "main"`、`decorations: false`），新增 `"create": false`；`src-tauri/src/lib.rs` 的 `.setup` 用 `WebviewWindowBuilder::from_config` 创建窗口，`#[cfg(target_os = "macos")]` 追加 `.decorations(true).title_bar_style(tauri::TitleBarStyle::Overlay).hidden_title(true)`，Windows/Linux 维持 `decorations: false`。
- Tauri 2 初始化脚本注入 `window.isTauri = true` 与 `window.__TAURI_INTERNALS__`；前端统一以 `isTauri() && Boolean(window.__TAURI_INTERNALS__)` 判定桌面运行时，结合 `get_runtime_status().platform` 切换布局：macOS 隐藏右上三键，且左栏顶部（未收折时）与右栏顶部导航条（左栏收折后）均预留左侧 `72px` 安全距；右栏顶部 `.surface-glass` 导航条空白与标题区同样挂接 `data-tauri-drag-region`，保证左栏收折后仍可拖动与双击最大化。

### 6. 前端分层、最小设置与状态保留

前端遵守 [ADR-0003](0003-layering-enforcement.md) 与 [ADR-0006](0006-ui-design-system-and-harness.md)。`activeSessionId`、消息列表与流式增量由顶层常驻状态持有，切换“设置”视图不得卸载或清空既有对话转录；`AppInfoPanel` 由 `src/app/` 经 slot 传入设置视图。`T-013` 流式文本先按段落换行安全渲染。

## 备选方案与放弃原因

- **用 `app.emit` / `listen`**：需授予 `core:event:*`，作用域为全局总线且缺少自动序号重排与单调用绑定。
- **把 `AgentEvent::RunFinished` 直接经 `event_sink` 转发**：会在 `RunRegistry` 解锁前通知前端引发并发误报，且 `RunOutcome::Failed { error: String }` 已丢失 `CoreError` 结构化错误码与 `retryable`。
- **由前端传入历史消息**：暴露或丢失 `Thinking.opaque`，并在 `T-018` 接入 SQLite 时迫使修改 `send_message` 入参契约。
- **使用 `tauri.macos.conf.json`**：RFC 7396 数组整表替换迫使重复整段窗口尺寸配置；创建后再 `set_decorations` 无法调用仅在 Builder 提供的 `hidden_title`。
- **`send_message` 阻塞等待整轮结束**：调用方流式途中拿不到 `runId`，且与流内终态形成双终点竞态。

## 后果（好的和坏的）

- **好**：锁先释放后发终态杜绝连续发送竞态，结构化 `IpcError` 与全链路脱敏边界清晰，`T-018`/`T-019`/`T-024` 无需破坏既有契约。
- **坏**：`T-018` 前会话仅驻留内存，重启不保留历史（密钥与 `connection.json` 保留）；需在 `tests/` 维护与前端 `types/chat.ts` 同步的 IPC 契约测试。

## 如何机械地守住这个决策

- `src-tauri/tests/config_contract.rs`：枚举遍历 `src-tauri/capabilities/*.json` 断言仅存 `default.json`；校验 `windows: ["main"]`、无 `core:default`/`core:event:*`、全部 5 个命令已在 `build.rs` 与 capability 一一对应、`tauri.conf.json` 主窗口 `create: false`、`decorations: false` 且无顶层 `version`。
- `src-tauri/tests/`：新增 IPC 契约测试锁住全部 5 个命令入参键名与 `camelCase`/tag 序列化；基于 `mock_builder()` + `generate_context!()` 执行 ACL 负向测试；基于本地 `TcpListener` + 内存 `KeychainDriver` 覆验锁先释放顺序、唯一 `run_finished` 兜底、URL/密钥校验与 `Thinking.opaque` 隔离。
- `src-tauri/tests/layering.rs` 与前端 `eslint.config.js`、`src/test/`、`e2e/smoke.spec.ts` 锁住前后端分层、主题与对话状态保留、`localStorage` 零密钥及双端窗口表现。
- [T-012](../../specs/T-012-tauri-chat-bridge.md) 与 [T-013](../../specs/T-013-minimal-chat-workbench-ui.md) 验收通过后将本 ADR 状态改为 `accepted`。
