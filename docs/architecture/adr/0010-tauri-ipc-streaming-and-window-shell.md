---
status: proposed
updated: 2026-12-02
---

# ADR-0010 Tauri IPC 事件流、运行生命周期、密钥边界与跨平台窗口契约

## 背景

[M1 执行计划](../../exec-plans/active/M1-desktop-assistant.md) 第二批底座模块（`T-011` 钥匙串、`T-014`/`T-015` 协议适配、`T-016` SQLite 存储、`T-020` 审批策略）已落地。下一批纵向切片（[T-012](../../specs/T-012-tauri-chat-bridge.md) 与 [T-013](../../specs/T-013-minimal-chat-workbench-ui.md)）需把 `agent-core`（`T-009`）、`provider-anthropic`（`T-010`）与 `KeychainCredentialStore`（`T-011`）接入桌面壳与双栏 UI，达成“能真实对话”里程碑。

事件流传输机制、前后端 DTO 与密钥脱敏边界、会话历史权威源及并发取消、最小连接配置入口（在完整设置页 `T-024` 之前闭环）、capability 最小授权，以及 macOS 原生 `Overlay` 交通灯与 Windows 自绘控件的窗口构造机制同时影响后端与前端并延续至 `T-018`、`T-019`、`T-023`、`T-024`，因此在此冻结契约。

## 决策

### 1. 事件流传输与单轮生命周期（`tauri::ipc::Channel`）

- **单调用绑定流通道**：`send_message` 命令接收 `on_event: tauri::ipc::Channel<ChatStreamEnvelope>` 参数，不采用全局 `app.emit` / `listen` 事件总线。`Channel` 在 Tauri 2.13 中绑定调用方 Webview 回调并自带序列化递增序号保序；超过内联阈值的大载荷走内置 `plugin:__TAURI_CHANNEL__|fetch`（Tauri 2.13 运行时对该内置命令豁免 ACL 校验），无需放开 `core:event:*` 权限。
- **异步启动与唯一终态收敛**：
  1. `send_message` 在同步阶段完成入参校验、会话存在性核验、连接配置快照读取与会话级并发锁抢占，通过后即 `tauri::async_runtime::spawn` 后台运行 `AgentRuntime::run_turn_with_sink`，命令本身立即返回 `Ok(StartRunAck { sessionId, runId })`；启动前置校验失败或并发冲突直接由 `invoke` 拒绝返回 `Err(IpcError)`。
  2. 后台任务持有 `Channel` 并在 RAII Guard 保护下运行，确保无论正常完成、取消、超步数、返回 `Err(CoreError)` 还是任务异常中止，释放并发锁的同时**有且仅有 1 次** `run_finished` 事件发出（若 `AgentRuntime` 已发送 `AgentEvent::RunFinished` 则不重复补发）。
  3. Tauri 2 JS 端 `Channel` 不接收 Rust 侧 `Drop` 通知；因此每条事件携带 per-run 从 `0` 单调递增的 `seq: u64` 与 `runId`，前端 `services/chat.ts` 仅处理匹配当前活跃 `runId` 的事件，收到 `run_finished` 时清理回调引用并置空 `onmessage`。

### 2. IPC 命令集合与 DTO / 密钥脱敏契约

全部应用命令统一置于 `src-tauri/src/commands.rs`（或 `src/commands/`），在 `src-tauri/build.rs` 的 `AppManifest::commands` 显式登记，且 DTO 字段统一 `#[serde(rename_all = "camelCase")]`：

| 命令 | 权限标识 | 入参 | 返回 | 说明 |
|---|---|---|---|---|
| `app_info` | `allow-app-info` | 无 | `AppInfo` | 既有只读版本信息 |
| `get_runtime_status` | `allow-get-runtime-status` | 无 | `RuntimeStatus` | 返回宿主机平台、连接配置与 `apiKeyConfigured: bool` |
| `save_connection_config` | `allow-save-connection-config` | `SaveConnectionConfigInput` | `RuntimeStatus` | 保存非敏感连接配置并将可选 `apiKey` 写入/清除于系统钥匙串 |
| `send_message` | `allow-send-message` | `SendMessageInput` + `onEvent` | `StartRunAck` | 校验并抢占会话锁，启动单轮执行并流式推回 `ChatStreamEnvelope` |
| `cancel_run` | `allow-cancel-run` | `CancelRunInput` | `CancelRunAck` | 幂等取消指定会话（可选校验 `runId`）活跃运行 |

- **连接配置与最小凭据闭环（衔接 `T-024`）**：
  - `RuntimeStatus`：`{ platform: "macos" | "windows" | "linux", provider: "anthropic", model: string, baseUrl: string, authMode: "api_key" | "bearer", apiKeyConfigured: bool }`。
  - 非敏感连接配置（`provider`、`model`、合法 `http`/`https` `baseUrl`、`authMode`，默认取 `AnthropicConfig::default()` 与默认模型名 `"claude-sonnet-4-5"`）持久化至应用配置目录 `connection.json`（测试支持注入临时路径）；**结构体与落盘文件严禁包含任何密钥字段**。
  - `SaveConnectionConfigInput`：`{ model: string, baseUrl: string, authMode: AuthModeDto, apiKey?: string, clearApiKey?: bool }`（`apiKey` 非空与 `clearApiKey == true` 互斥）。非空 `apiKey` 在入参后立即转入 `agent_core::SecretString`（手写 `Debug` 输出 `[REDACTED]`），调用 `KeychainCredentialStore::set_secret("anthropic", secret)` 存进系统钥匙串；省略或 `None` 时保留现有钥匙串条目。前端 `localStorage` 仅允许存储外观主题偏好，严禁存密钥或连接敏感参数。`T-024` 完整设置页直接复用该配置与钥匙串键，仅增补多协议与安全策略项。
- **`AgentEvent` 脱敏投影为 `ChatStreamEnvelope`**：
  - 不将 `agent_core::AgentEvent` 裸透传给前端，而是映射为 `{ sessionId, runId, seq, type, ... }`（内层以 `#[serde(tag = "type", rename_all = "snake_case")]` 展开）：
    - `run_started`
    - `step_started { stepIndex }`
    - `text_delta { stepIndex, blockIndex, delta }`
    - `thinking_delta { stepIndex, blockIndex, delta }`
    - `step_finished { stepIndex }`
    - `run_finished { outcome, usage, error? }`（`outcome`: `"completed" | "cancelled" | "max_steps_exceeded" | "failed"`；`usage` 对齐 `TokenUsage` 的 `camelCase` 6 项）
  - 映射期**彻底剥离** `Thinking.opaque`（`signature`）、`RedactedThinking.opaque` 与 `ModelCompleted` 原始整包；`T-019` 需要步骤时间轴细节时再于此枚举追加事件变体。
- **结构化错误与双层脱敏**：所有 `CoreError` 经统一 `to_ipc_error` 转为 `IpcError { code, message, retryable }`（`code` 取 `INVALID_INPUT` / `MISSING_API_KEY` / `CREDENTIAL_ERROR` / `RUN_ALREADY_ACTIVE` / `PROVIDER_ERROR` / `STORAGE_ERROR` / `INTERNAL_ERROR`）。在 `provider-anthropic` 与 `keychain.rs` 既有的脱敏之上，桥接层对返回消息再次执行常见凭据前缀与授权头（`sk-`、`Bearer `、`x-api-key`、`authorization`）模式擦除，保证错误文案永不含明文密钥。

### 3. 会话历史权威源、多轮流转与并发取消

- **后端 `Storage` 为历史唯一权威源**：`T-012` 在 `src-tauri/` 内部实现轻量内存 `InMemoryStorage: agent_core::Storage` 注入 `AgentRuntime::with_storage`；待 `T-018` 时直接替换为 `crates/storage-sqlite` 的 `SqliteStorage` 并新增会话列表/加载只读命令，对话主链路零改动。
- **单会话多轮与新建会话**：前端 `send_message` 只传入 `sessionId?: string | null` 与当前用户文本 `content`，不回传历史消息数组（使 `Thinking.opaque` 等协议载荷始终留在 Rust 侧供同会话下一轮无损回传给模型）。`sessionId` 为空时由后端创建新 `SessionRecord` 并在 `StartRunAck` 返回其 `sessionId`；非空时在 `Storage` 校验存在并续聊。点击左栏“新建会话”时，前端先对活跃运行发送 `cancel_run`，随后本地重置 `activeSessionId = null` 与消息区并过滤过期 `runId` 事件。
- **并发与取消**：`RunRegistry` 按 `session_id` 跟踪至多 1 个活跃 `(run_id, CancelSource)`。同会话已有活跃运行时再次 `send_message` 同步返回 `RUN_ALREADY_ACTIVE`；不同会话在旧运行后台收尾期间互不阻塞。`cancel_run` 对不存在或已结束的运行幂等返回 `{ accepted: false }`；对活跃运行触发 `CancelSource::cancel()` 并返回 `{ accepted: true }`。每次启动运行按当前 `ConnectionConfig` 快照构造 `AnthropicProvider::with_client` 与 `AgentRuntime`（复用共享 `reqwest::Client` 连接池），使修改模型、`baseUrl` 或密钥后下一轮立即生效且不扰动在途请求。

### 4. Capability 最小授权

`src-tauri/capabilities/default.json` 严格锁定 `"windows": ["main"]`，仅显式保留 5 项既有窗口控制权限（`core:window:allow-{start-dragging,minimize,toggle-maximize,internal-toggle-maximize,close}`）与 5 项应用命令权限（`allow-app-info`、`allow-get-runtime-status`、`allow-save-connection-config`、`allow-send-message`、`allow-cancel-run`）。严禁加入 `core:default`、`core:event:*` 或任何命令通配授权。

### 5. 跨平台无边框窗口（macOS `Overlay` vs Windows 自绘）

- **配置单点真相源与创前构建**：`src-tauri/tauri.conf.json` 保留唯一主窗口条目（`label: "main"`、`decorations: false`、`1200x800`、`minWidth: 880`、`minHeight: 560`），新增 `"create": false`；由 `src-tauri/src/lib.rs` 的 `.setup` 读取 `app.config().app.windows[0]` 通过 `tauri::WebviewWindowBuilder::from_config` 创建主窗口：
  - `#[cfg(target_os = "macos")]`：追加 `.decorations(true).title_bar_style(tauri::TitleBarStyle::Overlay).hidden_title(true)`；
  - Windows 与 Linux：维持 `decorations: false`。
- **前端布局适配**：依据 `get_runtime_status().platform`（非 Tauri 运行时识别为浏览器预览模式，首帧可用平台提示消除闪动）：macOS 隐藏右上自绘三键并在左栏顶部拖拽区预留 `72px` 左侧交通灯安全距；Windows 与 Linux 在右栏顶部 `.surface-glass` 导航条最右渲染 3 个极简控件；浏览器预览模式隐藏三键。

### 6. 前端分层、最小设置与流式渲染边界

前端严格遵守 [ADR-0003](0003-layering-enforcement.md)（`types → lib → services → features → app`）与 [ADR-0006](0006-ui-design-system-and-harness.md)。`T-013` 左栏 `设置` 视图直接承载外观切换、Anthropic 最小连接配置及通过 `src/app/` 槽位注入的 `AppInfoPanel`（不打破 `features` 间互斥）。`T-013` 中用户与助手文本以纯文本按段落换行安全渲染，流式期间平滑追加，完整 Markdown AST 与代码高亮留待后续任务增强。

## 备选方案与放弃原因

- **用全局 `app.emit` / `listen` 推送事件**：须引入 `core:event:*` 能力授权，广播作用域覆盖全应用而非单次调用，易遗漏 `unlisten` 且缺乏内置序号重排。
- **由前端传入完整对话历史**：迫使前端感知或丢失 `Thinking.opaque`，且在 `T-018` 接入 `SqliteStorage` 时需破坏性修改 `send_message` 入参。
- **新建 `tauri.macos.conf.json` 覆写窗口**：Tauri 配置合并遵循 RFC 7396 JSON Merge Patch，数组整表替换迫使在平台文件中重复复制整份窗口几何参数；而在创建后调用 `set_decorations` 无法设置 `hidden_title`（Tauri 2.13 仅提供 Builder 方法）。
- **`send_message` 阻塞等待整轮完成再返回**：调用方无法在流式过程中获取后端分配的 `runId`，且 `invoke` 返回值与 `Channel` 的 `run_finished` 会形成双终点状态竞态。
- **在 `T-013` 延后凭据与连接配置至 `T-024`**：将导致用户无法配置 API Key，无法兑现 `T-013` “能对话”里程碑。

## 后果（好的和坏的）

- **好**：前后端以单一事件终态和单向投影 DTO 耦合，密钥与推理签名载荷隔离于 Rust 侧；`T-018` 接 SQLite、`T-019` 扩时间轴、`T-024` 扩完整设置页均只需增量挂载，不改核心 IPC 骨架。
- **坏**：`T-018` 合并前会话历史仅存于内存，应用重启后历史清空（密钥与非敏感连接配置保留）；前端须在 `run_finished` 与 `runId` 比对上做好清理自律。

## 如何机械地守住这个决策

- `src-tauri/tests/config_contract.rs` 校验：`build.rs` 登记命令与 `commands` 模块内 `#[tauri::command]` 集合完全一致；`capabilities/default.json` 限定 `windows: ["main"]`、不含 `core:default`/`core:event:*`、包含全部 5 个应用命令 `allow-*`；`tauri.conf.json` 主窗口 `create: false`、`decorations: false` 且无顶层 `version`。
- `src-tauri/tests/` 基于 `tauri::test::mock_builder()` + `generate_context!()` 执行 ACL 负向测试（非 `"main"` 窗口、远端 Origin、未授权命令一律拒登）及集成测试（本地 `TcpListener` + 内存 `KeychainDriver` 覆盖多轮 `Thinking.opaque` 保留不出 DTO、同会话并发拒绝、幂等取消、唯一 `run_finished` 收敛与密钥脱敏）。
- `src-tauri/tests/layering.rs` 锁定 `commands` 私有可见性与 `keychain.rs` 零文件/零日志；`eslint.config.js`（`boundaries` + `design-guard`）与升级后的 `e2e/smoke.spec.ts` 锁定前端分层、零密钥写 `localStorage` 与双平台窗口表现。
- [T-012](../../specs/T-012-tauri-chat-bridge.md) 与 [T-013](../../specs/T-013-minimal-chat-workbench-ui.md) 验收通过后将本 ADR 状态改为 `accepted`。
