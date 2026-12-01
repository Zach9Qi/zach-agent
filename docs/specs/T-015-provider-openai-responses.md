---
status: todo
updated: 2026-12-01
task: T-015
---

# T-015 OpenAI Responses 适配 crate

## 目标
新增独立协议适配器 crate `crates/provider-openai-responses/` 实现 `agent_core::ModelProvider`，打通 OpenAI Responses（`/v1/responses`）的 item 模型编码、`reasoning` 与 `encrypted_content` 往返、SSE 事件流解码、用量归一化、首包前重试与全链路取消。

## 范围
- **做**：
  - 新建 `crates/provider-openai-responses/`（由根 `Cargo.toml` 的 `members = ["crates/*", "src-tauri"]` 自动纳入，不改动根 `Cargo.toml`），包名 `provider-openai-responses`，依赖 `agent-core`、`reqwest`、`serde`、`serde_json`、`futures-core`、`bytes`、`tokio`。
  - **请求编码**（严格对照 [ADR-0007](../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md) 第 2 节）：
    - 目标端点 `POST {base_url}/v1/responses`（`stream: true`，默认无状态模式 `store: false`，并在开启推理时附带 `include: ["reasoning.encrypted_content"]`；配置结构额外提供可选 `store: Option<bool>` 与 `previous_response_id: Option<String>` 供显式有状态调用方设置，默认 `None` 走无状态完整 `input` 以兼容 `AgentRuntime` 跨会话与跨模型切换）；
    - 通过 `CredentialStore` 读取密钥拼装 `Authorization: Bearer <secret>`（标记 `sensitive` 头并立即释放 `SecretString`），支持自定义 `base_url` 与 `extra_headers`；
    - 顶层 `system` 映射为 `instructions`（`None` 或空串不发送）；
    - `input` item 序列编码（过滤推理块与冗余空 `Text("")` 后若某条 `User`/`Assistant` 消息不产生任何有效 item，静默跳过该空消息；全部消息展平后整个 `input` 列表为空时才返回 `CoreError::InvalidInput`）：
      - `Role::User` → `{ type: "message", role: "user", content: [...] }`（`Text` → `input_text`，`Image` → `input_image`，Base64 转 `data:{media_type};base64,{data}` URI）；
      - `Role::Assistant` 按块序展平为 item：`ContentBlock::Thinking`（仅当 `opaque.protocol == ProtocolKind::OpenAiResponses` 且默认无状态 `store != Some(true)` 时 `opaque.payload` 非空，或显式 `store == Some(true)` 时 `opaque.payload`/`opaque.item_id` 至少一项非空）编码为 `{ type: "reasoning", id?, summary: [{ type: "summary_text", text }]（text 为空时 summary: []）, encrypted_content? }`；`ContentBlock::RedactedThinking`（同源且满足相同 `store` 载荷约束）编码为 `{ type: "reasoning", id?, summary: [], encrypted_content? }`；**异协议（如 `AnthropicMessages`）、无 `opaque` 或无状态模式下缺少 `encrypted_content` 的推理块直接丢弃**；`Text`（非空）→ `{ type: "message", role: "assistant", content: [{ type: "output_text", text }] }`；`ToolUse` → `{ type: "function_call", call_id, name, arguments }`；
      - `Role::Tool` → 每条 `ToolResult` 拆分为 `{ type: "function_call_output", call_id, output }`（`is_error == true` 时文本前加 `[tool_error]\n`，图片按 ADR-0007 降级为 `[image omitted: {media_type}]`（URL 图片为 `[image omitted: url]`））；
    - `ToolDefinition` 编码为扁平 `{ type: "function", name, description, parameters, strict? }`；`max_tokens` → `max_output_tokens`；`reasoning.effort` → `reasoning: { effort, summary: "auto" }`。
  - **SSE 流式解码**：
    - 支持 `\r\n`/`\n`、多字节 UTF-8 跨任意字节边界切分、跨包 JSON 与 `event:`/`data:` 解析；
    - 映射 Responses 核心事件：`response.created`（仅发一次 `MessageStart`）、`response.output_item.added`、`response.content_part.added`、`response.output_text.delta`、`response.content_part.done`、`response.function_call_arguments.delta`、`response.function_call_arguments.done`、`response.reasoning_summary_text.delta`、`response.output_item.done`，为每个输出项/内容分片分配唯一递增 IR 块 `index`；
    - 推理 item 收敛规则：`reasoning_summary_text.delta` 触发 `StreamBlockKind::Thinking` 并于 `output_item.done` 补充 `ThinkingOpaque { protocol: OpenAiResponses, payload: encrypted_content, item_id }`；无 summary 文本但有 `encrypted_content` 时发 `StreamBlockKind::RedactedThinking { opaque }`；
    - 终止事件：`response.completed`（输出含 `function_call` item 则 `StopReason::ToolUse`，否则 `EndTurn`）与 `response.incomplete`（`max_output_tokens` → `MaxTokens`、`content_filter` → `ContentFilter`、其余 → `Other`），归一化 `response.usage`（`input_tokens`、`output_tokens`、`input_tokens_details.cached_tokens` → `cache_read_tokens`、`output_tokens_details.reasoning_tokens` → `reasoning_tokens`、`total_tokens`）发出 `MessageDelta` + `MessageStop`；`response.failed` / `event: error` 映射为 `CoreError::Provider`；未收到终止事件提前 EOF 报可重试断流错误。
  - **重试、脱敏与全链路取消**：首包前对 `429`/`5xx` 退避重试（尊重 `Retry-After`），`400`/`401`/`403`/`404` 不重试，全链路监听 `CancelToken` 立即中止并脱敏错误消息；`tests/fixtures/` 含推理摘要 + `encrypted_content` + `RedactedThinking` + `function_call` + 用量细节及 `incomplete`/`failed` 夹具，配合本地 `TcpListener` mock HTTP server 与 `AgentRuntime` 集成测试。
- **不做**：
  - 不修改 `crates/agent-core/`（不向 `ModelRequest` 泄漏 `previous_response_id` 等协议字段）；
  - 不在并行波次抽取跨协议 `provider-common` crate（避免与 `T-014` 冲突或改动 `crates/provider-anthropic/`）；
  - 不修改 `src-tauri/` 与前端；不发起真实外网请求。

## 行为规格
- 给定含 `system`、本协议 `Thinking`（带 `item_id` 与 `encrypted_content`）、本协议无 `payload` 仅带 `item_id` 的 `Thinking`、本协议 `RedactedThinking`、一条仅含 `AnthropicMessages` 签名推理块的 `Assistant` 消息、`ToolUse` 与含 Base64/URL 图片及 `is_error: true` 的 `ToolResult` 的 `ModelRequest`，当在默认无状态模式（`store: false`）编码 Responses 请求 JSON，那么携带 `store: false` 与 `instructions`、异协议推理块与无状态缺 `encrypted_content` 推理块均被丢弃且变空的 `Assistant` 消息被静默跳过不触发 `InvalidInput`（仅当显式 `store: true` 时允许仅凭 `item_id` 回传，且仅当全部消息过滤后整个 `input` 为空时返回 `CoreError::InvalidInput`）、保留的 `Thinking` 编码为 `summary: [{ "type": "summary_text", "text": ... }]` + `encrypted_content`、`RedactedThinking` 保持 `summary: []` + `encrypted_content`、`ToolResult` 的 Base64 与 URL 图片分别降级为 `[image omitted: {media_type}]` 与 `[image omitted: url]`、工具定义与 `function_call`/`function_call_output` 字段精确匹配。
- 给定真实形状 Responses SSE fixture（按 1 字节切分含中文多字节 UTF-8 与 `\r\n`，覆盖 `reasoning` 摘要流 + `encrypted_content`、无摘要纯 `encrypted_content`、`output_text`、`function_call` 空与非空参数、`cached_tokens` 与 `reasoning_tokens`、`incomplete` 两种原因及 `response.failed`），当解码并通过 `ResponseAccumulator` 收敛，那么中文无 `U+FFFD`、`ThinkingOpaque` 完整保留 `ProtocolKind::OpenAiResponses` 与 `item_id`，且收敛结果可无损重编码为下一轮请求。
- 给定本地 mock HTTP server 返回 `429` 后恢复、`429` 耗尽、`400` 拒绝、首包后断流、以及建连前/退避中/挂起流中触发 `CancelSource::cancel()`，当调用 `ModelProvider::stream`，那么重试/不重试语义准确、断流不静默吞错、取消均在规定窗口内中止（建连前零网络请求，退避与流挂起 < 200ms），且错误消息不含密钥明文。
- 给定将 `OpenAiResponsesProvider` 接入 `AgentRuntime`，当运行两步工具调用并在第二轮请求验证回传的 `reasoning` item 与 `function_call_output`，那么回传结构符合 Responses 线格式且返回 `RunOutcome::Completed`。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | item 模型请求编码、异协议推理过滤、`encrypted_content` 往返、SSE/UTF-8 跨分片解码、`incomplete`/`failed` 与真实形状 fixture 单测通过 | `cargo test -p provider-openai-responses --lib` |
| A2 | 本地 mock HTTP server 集成测试（流式、429 重试、400 单次即败、三处取消、断流报错、密钥脱敏与 `AgentRuntime` 两步工具往返）通过 | `cargo test -p provider-openai-responses --tests` |
| A3 | 微内核分层与全工作区门禁（格式、clippy、全量单测、slop、测试完整性与文档）通过 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && python harness/bin/hx.py check slop && python harness/bin/hx.py check tests && python harness/bin/hx.py check docs` |

## 设计要点
- 字段对照与降级规则见 [ADR-0007](../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md)，保持独立 crate 结构以便与 `T-011`/`T-014`/`T-016`/`T-020` 并行推进。
- 注意为 `reasoning` item 延迟发出 `BlockStart`（收到首条 `reasoning_summary_text.delta` 时开 `Thinking`，或到 `output_item.done` 无摘要仅含 `encrypted_content` 时开 `RedactedThinking`），避免提前误选块类型导致 `ResponseAccumulator` 拒收增量。

## 待澄清
（无）
