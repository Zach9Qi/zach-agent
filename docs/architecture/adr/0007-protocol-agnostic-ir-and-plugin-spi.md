---
status: accepted
updated: 2026-12-04
---

# ADR-0007 协议无关 IR、插件 SPI 与微内核依赖边界

## 背景

M1 执行计划（[M1-desktop-assistant](../../exec-plans/active/M1-desktop-assistant.md)）要求支持三大模型协议（Anthropic Messages、OpenAI Chat Completions、OpenAI Responses），同时把单 Agent 循环封装在独立微内核 `crates/agent-core` 中，供桌面端（`src-tauri`）、后续 CLI 与无头服务端共用（见 [vision](../../product/vision.md) 与 [架构总览](../overview.md)）。

如果先在内核里夹带某一家协议的线格式或 HTTP/SQLite/运行时库，后续接入其余协议与桌面凭据/存储插件时会同时返工内核、适配器与数据库 Schema。因此在 [T-008](../../specs/T-008-ir-and-spi.md) 先冻结协议无关中间表示（IR）、插件 SPI、凭据与错误契约，以及 `agent-core` 的机械依赖边界。

## 决策

### 1. 协议无关 IR（`crates/agent-core/src/ir.rs`）

- **请求与消息**：`ModelRequest` 顶层携带 `model: String`、`system: Option<String>`、`messages: Vec<Message>`、`tools: Vec<ToolDefinition>`、`max_tokens: Option<u32>`、`temperature: Option<f32>`、`stop_sequences: Vec<String>`、`reasoning: Option<ReasoningConfig>`（[ADR-0014](0014-reasoning-effort-and-unbounded-steps.md) 将 `ReasoningConfig` 收敛为 `{ effort: ReasoningEffort }`、`ReasoningEffort` 扩为七值并集并提供 `ProtocolKind::supported_reasoning_efforts()`）。`Message` 含 `role: Role`（`User` / `Assistant` / `Tool`）与 `content: Vec<ContentBlock>`。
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
- **Token 用量（`TokenUsage` 与 `PartialUsage`）**：
  - `TokenUsage`：`input_tokens: u64`、`output_tokens: u64`、`cache_read_tokens: Option<u64>`、`cache_creation_tokens: Option<u64>`、`reasoning_tokens: Option<u64>`、`total_tokens: Option<u64>`。统一语义口径：`input_tokens` 为总输入 token（含缓存命中/写入），`output_tokens` 为总输出 token（含推理 token）。因此 Anthropic 适配器把 `raw.input_tokens + cache_read + cache_creation` 归一化为 `input_tokens`，保证三协议在 Trace 与时间轴统计口径一致。
  - `PartialUsage`：与 `TokenUsage` 同名的 6 个字段均设为 `Option<u64>`，专用于流式分片事件，避免部分上报协议覆盖或翻倍既有计数。
- **流式增量与完整快照**：
  - `ModelStreamEvent`：`MessageStart { response_id: Option<String>, model: Option<String>, usage: Option<PartialUsage> }`、`BlockStart { index, kind }`（`Text` / `Thinking` / `RedactedThinking { opaque }` / `ToolUse { id, name }`）、`BlockDelta { index, delta }`（`Text` / `Thinking` / `ThinkingOpaque(ReasoningOpaque)` / `ToolInputJson`）、`BlockStop { index }`、`MessageDelta { stop_reason: Option<StopReason>, usage: Option<PartialUsage> }`、`MessageStop`。
  - `ModelResponse`：`id: Option<String>`、`model: Option<String>`、`content: Vec<ContentBlock>`、`stop_reason: StopReason`、`usage: TokenUsage`。对没有显式块边界的协议（Chat Completions），由适配器在首次增量与结束时合成 `BlockStart`/`BlockStop`；[T-009](../../specs/T-009-react-loop.md) 通过 `ResponseAccumulator` 把事件流折叠为 `ModelResponse`。
  - **`PartialUsage` 字段级合并规则（冻结）**：`ResponseAccumulator` 维护初始全 `None` 的 `PartialUsage`，每次收到 `MessageStart` 或 `MessageDelta` 携带的 `Some(u)` 时，对 6 个字段逐项按“最新非 `None` 覆盖”（`if u.field.is_some() { acc.field = u.field; }`）合并，绝不盲目相加；收到 `MessageStop` 收敛为 `TokenUsage` 时，`input_tokens` 与 `output_tokens` 以 `unwrap_or(0)` 落定，其余 4 项保持 `Option<u64>`。Anthropic 适配器在 `message_start` 填入归一化 `input_tokens`、缓存读写计数与初始 `output_tokens`，在 `message_delta` 仅填 `output_tokens: Some(..)`（未重发的输入/缓存字段保持 `None`）；OpenAI Chat Completions 开启 `include_usage` 时，倒数第二块可仅填 `stop_reason: Some(..)`、末块可仅填 `usage: Some(..)`，互不冲刷。

### 2. 三协议字段对照表与跨协议降级规则

| IR 概念 | Anthropic Messages（`/v1/messages`） | OpenAI Chat Completions（`/v1/chat/completions`） | OpenAI Responses（`/v1/responses`） | 跨协议降级与边界规则 |
|---|---|---|---|---|
| `system` | 顶层 `system` 字段 | `messages[0]`（`role: "developer"` 或 `"system"`） | 顶层 `instructions`（或 `developer` item） | 空 `None` 不发送 |
| `Role::User` / `Assistant` | `role: "user" \| "assistant"` | `role: "user" \| "assistant"` | `type: "message"`, `role` 同左 | Anthropic 合并连续同角色 |
| `Role::Tool` | 并入 `user` 轮的 `tool_result` 块 | 拆成多条 `role: "tool"` 消息 | 拆成多条 `function_call_output` item | Anthropic 保持数组批量携带 |
| `Text` | `{"type":"text","text"}` | `content` 字符串或 `text` part | `input_text`（入）/ `output_text`（出） | 出入方向按角色选对应类型 |
| `Image` | `image.source`（`base64` / `url`） | `image_url.url`（base64 转 data URI） | `input_image.image_url`（base64 转 data URI） | Chat Completions 与 Responses 均将 Base64 编码为 `data:{media_type};base64,{data}` URI |
| `ToolDefinition` | `{name, description, input_schema}` | `{type:"function", function:{..., parameters, strict}}` | `{type:"function", name, description, parameters, strict}` | Anthropic 忽略 `strict` |
| `ToolUse` | `{"type":"tool_use","id","name","input"}` | `assistant.tool_calls[i]`（`arguments` 为 JSON 串） | `function_call` item（`call_id` 对应 IR `id`） | 入参在解码期校验/解析为 `Value`；空串 `""` 按 `{}` 解析 |
| `ToolResult` | `tool_result`（支持 text + image 与 `is_error`） | `role:"tool"`, `tool_call_id`, `content` | `function_call_output`（`call_id`, `output`） | Chat Completions 与 Responses 无原生 `is_error`，错误时文本前加 `[tool_error]\n`；不支持图片时降级为 `[image omitted: media_type]` |
| `Thinking` + 载荷 | `thinking` + `signature`（`signature_delta` 拼装） | 仅兼容网关流式读取 `reasoning_content`；出站不回传 | `reasoning` item（`id`, `summary`, `encrypted_content`） | 异协议或无签名块在请求编码期丢弃 |
| `RedactedThinking` | `redacted_thinking` + `data` | 无对应输入结构 | `reasoning` 空 summary + `encrypted_content` | 异协议在请求编码期丢弃；本地 Trace 保留 |
| `StopReason` | `end_turn` / `tool_use` / `max_tokens` / `stop_sequence` / `refusal` / `pause_turn` / `model_context_window_exceeded` | `stop` / `tool_calls` / `length` / `content_filter` | `completed`（含 `function_call` 则为 `ToolUse`）/ `incomplete`（`max_output_tokens` \| `content_filter`） | 未知值收敛为 `Other(String)` |
| `TokenUsage` | `input_tokens` + `cache_read_input_tokens` + `cache_creation_input_tokens`，`output_tokens` | `prompt_tokens`、`prompt_tokens_details.cached_tokens`、`completion_tokens_details.reasoning_tokens` | `input_tokens`、`input_tokens_details.cached_tokens`、`output_tokens_details.reasoning_tokens` | `input_tokens` 均归一化为总输入 token；流式事件经 `PartialUsage` 字段级非 `None` 覆盖合并 |
| 流式事件 | `message_start` / `content_block_*` / `message_delta` / `message_stop` | `choices[0].delta`（按 `tool_calls[i].index` 聚合） | `response.output_item.*` / `response.*.delta` / `response.completed` | 均由适配器规范化为 `ModelStreamEvent` |

**不透明推理载荷的切换模型规则**：
1. 本地会话存储（`Storage`）与步骤时间轴保留原始 `Thinking` 与 `RedactedThinking`，不因切换模型修改历史记录。
2. 适配器在编码出站请求时，只允许透传 `opaque.protocol == 本适配器协议` 的 `Thinking` 与 `RedactedThinking`。
3. 目标协议不匹配、`Thinking.opaque` 为 `None`（Anthropic 拒绝无签名 thinking 块）或目标为 Chat Completions 时，请求编码期直接丢弃该 `Thinking`/`RedactedThinking` 块，不降级成伪 `assistant` 普通文本，避免 API 400 拒绝或污染后续推理；过滤异协议/无签名推理块与冗余空 `Text("")` 块（除非它是用户唯一输入）后，若某条消息剩余 `content` 为空，编码期直接跳过整条空消息并重新合并相邻同角色消息，避免发送 `content: []` 触发 HTTP 400。

### 3. 插件 SPI、凭据接口与统一错误

- **异步抽象**：根工作区采用 Rust Edition 2024、`rust-version = "1.97"`、`unsafe_code = "forbid"`、`missing_debug_implementations = "warn"`。运行时需要以 `Arc<dyn Trait>` 动态持有异构插件，因此全部异步 SPI trait 必须对象安全（dyn-compatible）：统一使用 `pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;` 与 `pub type BoxStream<'a, T> = Pin<Box<dyn futures_core::Stream<Item = T> + Send + 'a>>;`。容器结构体手写 `Debug`，避免强迫插件实现 `Debug`。
- **六个 SPI trait 与核心签名（均要求 `Send + Sync`）**：
  - `ModelProvider`：`id(&self) -> &str`、`protocol(&self) -> ProtocolKind`、`stream(&self, request: ModelRequest, cancel: CancelToken) -> BoxFuture<'_, Result<ModelStream, CoreError>>`。
  - `Tool`：`definition(&self) -> ToolDefinition`、`execute(&self, call: ToolCallContext, cancel: CancelToken) -> BoxFuture<'_, Result<ToolOutput, CoreError>>`。其中 `ToolCallContext { session_id, step_index, tool_use_id, tool_name, arguments }`、`ToolOutput { content: Vec<ToolResultContent>, is_error: bool }`。2026-12-04 修订（[ADR-0015](0015-streaming-tool-output-channel.md) 第 1 节，`proposed`，随 [T-033](../../specs/T-033-streaming-tool-output-core.md) 生效）：`execute` 增加第四个参数 `progress: ToolProgress`（非阻塞增量输出句柄），返回类型与语义不变，不保留旧签名。
  - `Storage`：`create_session(&self, session: SessionRecord)`、`get_session(&self, session_id: &str) -> BoxFuture<'_, Result<Option<SessionRecord>, CoreError>>`、`list_sessions(&self) -> BoxFuture<'_, Result<Vec<SessionRecord>, CoreError>>`、`append_messages(&self, session_id: &str, messages: &[StoredMessage])`、`load_messages(&self, session_id: &str) -> BoxFuture<'_, Result<Vec<StoredMessage>, CoreError>>`、`append_traces(&self, session_id: &str, entries: &[TraceEntry])`、`load_traces(&self, session_id: &str) -> BoxFuture<'_, Result<Vec<TraceEntry>, CoreError>>`（未标明返回值的均返回 `BoxFuture<'_, Result<(), CoreError>>`），服务 T-016 / T-017；后续由 [ADR-0011](0011-sqlite-persistence-and-trace-timeline-contract.md) 扩为 9 方法（增 `rename_session`/`delete_session`），再由 [ADR-0012](0012-builtin-tools-session-workspace-and-in-stream-approval.md) 扩至 10 方法（`SessionRecord.workspace_root` 与 `update_session_workspace`）。
  - `Context`：`prepare(&self, input: ContextInput) -> BoxFuture<'_, Result<PreparedContext, CoreError>>`，其中 `ContextInput { session_id, system, history, tools, max_context_tokens, max_output_tokens }`（`max_output_tokens` 由 [ADR-0014](0014-reasoning-effort-and-unbounded-steps.md) 新增并由 `AgentRuntime` 从 `TurnRequest.max_tokens` 填入）、`PreparedContext { system, messages }`，服务 T-025 上下文裁剪与 M3 摘要。
  - `Hook`（四方法均提供默认 no-op 实现）：`before_model(&self, step: u32, request: &mut ModelRequest) -> BoxFuture<'_, Result<(), CoreError>>`、`before_tool(&self, call: &ToolCallContext) -> BoxFuture<'_, Result<ToolHookDecision, CoreError>>`（`ToolHookDecision`: `Allow | RequireApproval { reason, risk_level } | Deny { reason }`，服务 T-020 与 M2 插件）、`after_tool(&self, call: &ToolCallContext, output: &mut ToolOutput) -> BoxFuture<'_, Result<(), CoreError>>`、`on_event(&self, event: &AgentEvent) -> BoxFuture<'_, ()>`。
  - `CredentialStore`（异步，适配各平台钥匙串阻塞系统调用）：`get_secret(&self, key: &str) -> BoxFuture<'_, Result<Option<SecretString>, CoreError>>`（未配置该密钥返回 `Ok(None)`，钥匙串后端异常或拒绝返回 `Err(CoreError::Credential)`）、`set_secret(&self, key: &str, secret: SecretString) -> BoxFuture<'_, Result<(), CoreError>>`、`delete_secret(&self, key: &str) -> BoxFuture<'_, Result<(), CoreError>>`。`SecretString` 的 `Debug`/`Display` 固定打印 `[REDACTED]`，`Drop` 内以纯安全 Rust `Vec::fill(0)` 清零，不衍生 `Serialize`，服务 T-011 系统钥匙串。
  - `overview.md` 中的 `Retriever` 留待 M3 本地混合 RAG 时新增，不在 M1 提前定义。
- **取消、审批与事件原语**：
  - `CancelSource` / `CancelToken` 基于 `std::sync::atomic::AtomicBool` + `Mutex` 槽位表实现（零 `unsafe`、零 `tokio`）：`CancelFuture::poll` 先无锁检查 `AtomicBool`，未取消时持锁登记槽位并在锁内**二次复查 `AtomicBool`** 防止与 `cancel()` 并发丢失唤醒；`CancelFuture::drop` 立即移除自身槽位 Waker，保证流式 `select!` 每分片反复创建/丢弃 future 不泄漏内存。
  - `ApprovalHandler`：`request_approval(&self, req: ApprovalRequest, cancel: CancelToken) -> BoxFuture<'_, Result<ApprovalDecision, CoreError>>`（`ApprovalDecision`: `Approve | Deny { reason }`），挂接 `Hook::before_tool` 的 `RequireApproval`，未配置 `ApprovalHandler` 时默认失败关闭（拒绝执行）；`ApprovalBroker` 多会话复合键方法（`*_for`）见 [ADR-0012](0012-builtin-tools-session-workspace-and-in-stream-approval.md) 第 4 节。
  - `AgentEvent` 含 `RunStarted`、`StepStarted`、`ModelStream`、`ModelCompleted`、`ToolCallStarted`、`ApprovalRequested`、`ApprovalResolved`、`ToolCallFinished`、`StepFinished`、`RunFinished { outcome: RunOutcome, usage: TokenUsage }`。2026-12-04 修订（[ADR-0015](0015-streaming-tool-output-channel.md) 第 2 节，随 [T-033](../../specs/T-033-streaming-tool-output-core.md) 生效）：新增 `ToolOutputDelta { session_id, step_index, tool_use_id, channel, text }`，位于同一调用的 `ToolCallStarted` 之后、`ToolCallFinished`（取消或失败时为 `RunFinished`）之前，不进 Trace 与消息。
- **统一错误 `CoreError` 与 `RunOutcome` 返回边界**：
  - `CoreError` 按分类区分 `Provider { code, message, retryable, status_code }`、`Tool`、`Storage`、`Context`、`Credential`、`InvalidInput`、`PolicyDenied`、`Cancelled`、`Internal`（原死变体 `MaxStepsExceeded` 已随 [ADR-0014](0014-reasoning-effort-and-unbounded-steps.md) 删除），统一实现 `std::error::Error + Send + Sync + Debug + Display`。
  - `RunOutcome` 统一命名为 `Completed`、`Cancelled`、`MaxStepsExceeded`、`Failed { error: String }`。`TurnRequest.max_steps` 随 [ADR-0014](0014-reasoning-effort-and-unbounded-steps.md) 演进为 `Option<NonZeroU32>`（默认 `None` 不设上限，物理边界为 `u32::MAX`）。`run_turn` 对受控业务终态（正常完成、取消、达到已配置的 `max_steps` 或步序号物理上限）均发出对应 `RunFinished` 并返回 `Ok(RunResult)`；底层 `ModelProvider`/`Tool`/`ApprovalHandler` 可返回 `Err(CoreError::Cancelled)` 向循环报告中断，由 `run_turn` 捕获并收敛为 `RunOutcome::Cancelled`；非取消的未恢复 `CoreError`（如 `Provider`/`Storage`/`Context`/`Hook` 失败）先发出 `RunFinished(Failed)`，再向上返回 `Err(CoreError)`。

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

- 扩展 `crates/agent-core/tests/manifest.rs` 与 `crates/agent-core/tests/layering.rs`：把第 4 节全部禁止 crate 加入 `Cargo.toml`、`Cargo.lock` 传递闭包及源码路径检查；依赖匹配统一采用精确名或带 `-` 边界的前缀匹配（如 `tauri` / `tauri-*`、`tokio` / `tokio-*`），不使用通用 `.contains()` 以免误伤 `oauth2`（含 `h2`）等正常依赖；源码检查把带连字符的禁用 crate 映射为下划线模块根（如 `async_std`、`async_io`、`native_tls`、`sea_orm`、`libsqlite3_sys`），并附正反测试样例确保拦截与不误伤均生效。
- 新增 `crates/agent-core/tests/ir_capability.rs`（以及 T-009 `react_loop.rs` 共享合规夹具）：构造并序列化往返上表每一行 IR 能力（含 Anthropic `message_start` + 仅 `output_tokens` 的 `message_delta` `PartialUsage` 序列），同时锁定 `SecretString` 脱敏与 `CancelToken` 并发唤醒/无泄漏语义。
- [T-008](../../specs/T-008-ir-and-spi.md) 验收通过后将本 ADR 状态改为 `accepted`。
