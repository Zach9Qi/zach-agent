---
status: proposed
updated: 2026-12-01
---

# ADR-0007 协议无关 IR、插件 SPI 与微内核依赖边界

## 背景

M1 执行计划（[M1-desktop-assistant](../../exec-plans/active/M1-desktop-assistant.md)）要求支持三大模型协议（Anthropic Messages、OpenAI Chat Completions、OpenAI Responses），同时把单 Agent 循环封装在独立微内核 `crates/agent-core` 中，供桌面端（`src-tauri`）、后续 CLI 与无头服务端共用（见 [vision](../../product/vision.md) 与 [架构总览](../overview.md)）。

如果先在内核里夹带某一家协议的线格式或 HTTP/SQLite/运行时库，后续接入其余协议与桌面凭据/存储插件时会同时返工内核、适配器与数据库 Schema。因此在 [T-008](../../specs/T-008-ir-and-spi.md) 先冻结协议无关中间表示（IR）、插件 SPI、凭据与错误契约，以及 `agent-core` 的机械依赖边界。

## 决策

### 1. 协议无关 IR（`crates/agent-core/src/ir.rs`）

- **请求与消息**：`ModelRequest` 顶层携带 `model: String`、`system: Option<String>`、`messages: Vec<Message>`、`tools: Vec<ToolDefinition>`、`max_tokens: Option<u32>`、`temperature: Option<f32>`、`stop_sequences: Vec<String>`、`reasoning: Option<ReasoningConfig>`。`Message` 含 `role: Role`（`User` / `Assistant` / `Tool`）与 `content: Vec<ContentBlock>`。
- **内容块（`ContentBlock`）**：
  - `Text { text: String }`
  - `Image { source: ImageSource }`，其中 `ImageSource` 为 `Base64 { media_type: String, data: String }` 或 `Url { url: String }`
  - `ToolUse { id: String, name: String, input: serde_json::Value }`
  - `ToolResult { tool_use_id: String, content: Vec<ToolResultContent>, is_error: bool }`，其中 `ToolResultContent` 为 `Text(String)` 或 `Image(ImageSource)`
  - `Thinking { text: String, opaque: Option<ReasoningOpaque> }`
  - `RedactedThinking { opaque: ReasoningOpaque }`
  - `ReasoningOpaque { protocol: ProtocolKind, payload: String, item_id: Option<String> }` 显式标注源协议（`AnthropicMessages` / `OpenAiChatCompletions` / `OpenAiResponses`），用于存储、展示与回传鉴权。
- **工具定义（`ToolDefinition`）**：`name: String`、`description: String`、`input_schema: serde_json::Value`、`strict: Option<bool>`。
- **停止原因（`StopReason`）**：`EndTurn`、`ToolUse`、`MaxTokens`、`StopSequence`、`ContentFilter`、`PauseTurn`、`ContextWindowExceeded`、`Other(String)`。
- **Token 用量（`TokenUsage`）**：`input_tokens: u64`、`output_tokens: u64`、`cache_read_tokens: Option<u64>`、`cache_creation_tokens: Option<u64>`、`reasoning_tokens: Option<u64>`、`total_tokens: Option<u64>`。统一语义口径：`input_tokens` 为总输入 token（含缓存命中/写入），`output_tokens` 为总输出 token（含推理 token）。因此 Anthropic 适配器把 `raw.input_tokens + cache_read + cache_creation` 归一化为 `input_tokens`，保证三协议在 Trace 与时间轴统计口径一致。
- **流式增量与完整快照**：
  - `ModelStreamEvent`：`MessageStart { response_id, model, usage }`、`BlockStart { index, kind }`（`Text` / `Thinking` / `RedactedThinking { opaque }` / `ToolUse { id, name }`）、`BlockDelta { index, delta }`（`Text` / `Thinking` / `ThinkingOpaque(ReasoningOpaque)` / `ToolInputJson`）、`BlockStop { index }`、`MessageDelta { stop_reason, usage }`、`MessageStop`。
  - `ModelResponse`：`id: Option<String>`、`model: Option<String>`、`content: Vec<ContentBlock>`、`stop_reason: StopReason`、`usage: TokenUsage`。对没有显式块边界的协议（Chat Completions），由适配器在首次增量与结束时合成 `BlockStart`/`BlockStop`；[T-009](../../specs/T-009-react-loop.md) 通过 `ResponseAccumulator` 把事件流折叠为 `ModelResponse`。

### 2. 三协议字段对照表与跨协议降级规则

| IR 概念 | Anthropic Messages（`/v1/messages`） | OpenAI Chat Completions（`/v1/chat/completions`） | OpenAI Responses（`/v1/responses`） | 跨协议降级与边界规则 |
|---|---|---|---|---|
| `system` | 顶层 `system` 字段 | `messages[0]`（`role: "developer"` 或 `"system"`） | 顶层 `instructions`（或 `developer` item） | 空 `None` 不发送 |
| `Role::User` / `Assistant` | `role: "user" \| "assistant"` | `role: "user" \| "assistant"` | `type: "message"`, `role` 同左 | Anthropic 合并连续同角色 |
| `Role::Tool` | 并入 `user` 轮的 `tool_result` 块 | 拆成多条 `role: "tool"` 消息 | 拆成多条 `function_call_output` item | Anthropic 保持数组批量携带 |
| `Text` | `{"type":"text","text"}` | `content` 字符串或 `text` part | `input_text`（入）/ `output_text`（出） | 出入方向按角色选对应类型 |
| `Image` | `image.source`（`base64` / `url`） | `image_url.url`（base64 转 data URI） | `input_image.image_url` | 非多模态工具结果见下行 |
| `ToolDefinition` | `{name, description, input_schema}` | `{type:"function", function:{..., parameters, strict}}` | `{type:"function", name, description, parameters, strict}` | Anthropic 忽略 `strict` |
| `ToolUse` | `{"type":"tool_use","id","name","input"}` | `assistant.tool_calls[i]`（`arguments` 为 JSON 串） | `function_call` item（`call_id` 对应 IR `id`） | 入参在解码期校验/解析为 `Value` |
| `ToolResult` | `tool_result`（支持 text + image） | `role:"tool"`, `tool_call_id`, `content` | `function_call_output`（`call_id`, `output`） | Chat Completions 把 `Image` 降级为 `[image omitted: media_type]` |
| `Thinking` + 载荷 | `thinking` + `signature`（`signature_delta` 拼装） | 仅兼容网关流式读取 `reasoning_content`；出站不回传 | `reasoning` item（`id`, `summary`, `encrypted_content`） | 异协议或无签名块在请求编码期丢弃 |
| `RedactedThinking` | `redacted_thinking` + `data` | 无对应输入结构 | `reasoning` 空 summary + `encrypted_content` | 异协议在请求编码期丢弃；本地 Trace 保留 |
| `StopReason` | `end_turn` / `tool_use` / `max_tokens` / `stop_sequence` / `refusal` / `pause_turn` / `model_context_window_exceeded` | `stop` / `tool_calls` / `length` / `content_filter` | `completed`（含 `function_call` 则为 `ToolUse`）/ `incomplete`（`max_output_tokens` \| `content_filter`） | 未知值收敛为 `Other(String)` |
| `TokenUsage` | `input_tokens` + `cache_read_input_tokens` + `cache_creation_input_tokens`，`output_tokens` | `prompt_tokens`、`prompt_tokens_details.cached_tokens`、`completion_tokens_details.reasoning_tokens` | `input_tokens`、`input_tokens_details.cached_tokens`、`output_tokens_details.reasoning_tokens` | `input_tokens` 均归一化为总输入 token |
| 流式事件 | `message_start` / `content_block_*` / `message_delta` / `message_stop` | `choices[0].delta`（按 `tool_calls[i].index` 聚合） | `response.output_item.*` / `response.*.delta` / `response.completed` | 均由适配器规范化为 `ModelStreamEvent` |

**不透明推理载荷的切换模型规则**：
1. 本地会话存储（`Storage`）与步骤时间轴保留原始 `Thinking` 与 `RedactedThinking`，不因切换模型修改历史记录。
2. 适配器在编码出站请求时，只允许透传 `opaque.protocol == 本适配器协议` 的 `Thinking` 与 `RedactedThinking`。
3. 目标协议不匹配、`Thinking.opaque` 为 `None`（Anthropic 拒绝无签名 thinking 块）或目标为 Chat Completions 时，请求编码期直接丢弃该 `Thinking`/`RedactedThinking` 块，不降级成伪 `assistant` 普通文本，避免 API 400 拒绝或污染后续推理。

### 3. 插件 SPI、凭据接口与统一错误

- **异步抽象**：根工作区采用 Rust Edition 2024、`rust-version = "1.97"`、`unsafe_code = "forbid"`、`missing_debug_implementations = "warn"`。运行时需要以 `Arc<dyn Trait>` 动态持有异构插件，因此全部异步 SPI trait 必须对象安全（dyn-compatible）：统一使用 `pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;` 与 `pub type BoxStream<'a, T> = Pin<Box<dyn futures_core::Stream<Item = T> + Send + 'a>>;`。容器结构体手写 `Debug`，避免强迫插件实现 `Debug`。
- **六个 SPI trait（均要求 `Send + Sync`）**：
  - `ModelProvider`：`id(&self)`、`protocol(&self)`、`stream(&self, request, cancel) -> BoxFuture<Result<ModelStream, CoreError>>`。
  - `Tool`：`definition(&self) -> ToolDefinition`、`execute(&self, call: ToolCallContext, cancel) -> BoxFuture<Result<ToolOutput, CoreError>>`。
  - `Storage`：会话创建/读取/列表、消息追加/加载、Trace 记录追加/加载（服务 T-016 / T-017）。
  - `Context`：`prepare(&self, input: ContextInput) -> BoxFuture<Result<PreparedContext, CoreError>>`（服务 T-025 上下文裁剪与 M3 摘要）。
  - `Hook`：`before_model`、`before_tool`（返回 `ToolHookDecision`: `Allow | RequireApproval { reason, risk_level } | Deny { reason }`，服务 T-020 与 M2 插件）、`after_tool`、`on_event`。
  - `CredentialStore`：`get_secret` / `set_secret` / `delete_secret`，读写 `SecretString`（`Debug`/`Display` 固定打印 `[REDACTED]`，`Drop` 内以纯安全 Rust `Vec::fill(0)` 清零，不衍生 `Serialize`），服务 T-011 系统钥匙串。
  - `overview.md` 中的 `Retriever` 留待 M3 本地混合 RAG 时新增，不在 M1 提前定义。
- **取消与审批原语**：`CancelSource` / `CancelToken` 基于 `std::sync::atomic::AtomicBool` + `Mutex<Vec<Waker>>` 实现（零 `unsafe`、零 `tokio`）；`ApprovalHandler`（处理 `Approve | Deny { reason }`）挂接 `Hook::before_tool` 的 `RequireApproval`，未配置 `ApprovalHandler` 时默认失败关闭（拒绝执行）。
- **统一错误 `CoreError`**：按分类区分 `Provider { code, message, retryable, status_code }`、`Tool`、`Storage`、`Context`、`Credential`、`InvalidInput`、`PolicyDenied`、`Cancelled`、`MaxStepsExceeded`、`Internal`，统一实现 `std::error::Error + Send + Sync + Debug + Display`。

### 4. `agent-core` 依赖边界

- **允许进入 `agent-core` `[dependencies]`**：`serde`（`derive`）、`serde_json`（工具 Schema/参数与持久化直接复用）、`futures-core`（零传递依赖的纯 `Stream` trait）。`[dev-dependencies]` 仅允许不带 I/O 运行时的轻量测试驱动（现有 `toml`；T-009 可选 `futures-executor` 或纯 `std::task::Wake` 辅助）。
- **严禁进入 `agent-core` 传递依赖闭包**：
  - 桌面壳与 UI：`zach-agent`、`tauri*`、`wry`、`tao`；
  - 异步运行时与网络反应堆：`tokio*`、`async-std`、`smol`、`async-io`、`mio`；
  - HTTP / TLS 客户端：`reqwest`、`hyper*`、`ureq`、`surf`、`isahc`、`awc`、`h2`、`rustls`、`native-tls`；
  - 数据库与存储引擎：`rusqlite`、`libsqlite3-sys`、`sqlx*`、`diesel*`、`sea-orm*`、`sled`、`rocksdb`；
  - 系统凭据库：`keyring`。

## 备选方案与放弃原因

- **保持 `agent-core` 零依赖并自建 `JsonValue` 枚举**：每次跨插件、持久化或 Tauri DTO 边界都要手写递归转换，无法直接 `#[derive(Serialize, Deserialize)]`，收益为负。
- **使用原生 `async fn` in trait（RPITIT）或 `async-trait` 宏**：RPITIT 无法做 `dyn ModelProvider`/`dyn Tool` 动态分发；`async-trait` 额外引入过程宏编译成本，而展开结果等价于 `BoxFuture`。
- **在 `agent-core` 中直接依赖 `tokio` / `tokio-util`**：会把重型运行时锁死在微内核里，违反 [架构总览](../overview.md) 约束，且 `Cargo.lock` 超集检查不区分普通依赖与开发依赖。
- **跨协议切换模型时把旧 `Thinking` 改成普通 `Text`**：会让新模型误把历史推理文本当作自身正式回答，破坏多轮行为；保留在本地 Trace 而在出站请求中丢弃更稳妥。
- **`ModelProvider` 同时提供非流式 `complete()` 与 `stream()`**：两套路径容易出现字段映射分叉，统一走流式事件并由 `ResponseAccumulator` 收敛即可覆盖测试桩与真实适配器。

## 后果（好的和坏的）

- **好**：T-009 循环、T-010/T-014/T-015 三协议适配、T-011 钥匙串、T-016 SQLite 存储基于冻结契约可并行推进；`agent-core` 保持编译迅速且可脱离网络与桌面壳运行。
- **坏**：切换模型协议时新模型看不到上一家模型产生的推理链（人类在本地时间轴仍可见）；`BoxFuture` 动态调用每次有一小块堆分配，相对于网络与工具 I/O 可忽略。

## 如何机械地守住这个决策

- 扩展 `crates/agent-core/tests/manifest.rs` 与 `crates/agent-core/tests/layering.rs`：把第 4 节全部禁止 crate 加入 `Cargo.toml`、`Cargo.lock` 传递闭包及源码路径检查，并附故意违规测试样例确保拦截生效。
- 新增 `crates/agent-core/tests/ir_capability.rs`：构造并序列化往返上表每一行 IR 能力，同时锁定 `SecretString` 脱敏与 `CancelToken` 唤醒语义。
- [T-008](../../specs/T-008-ir-and-spi.md) 验收通过后将本 ADR 状态改为 `accepted`。
