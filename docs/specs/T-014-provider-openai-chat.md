---
status: done
updated: 2026-12-02
task: T-014
---

# T-014 OpenAI Chat Completions 适配 crate

## 目标
新增独立协议适配器 crate `crates/provider-openai-chat/` 实现 `agent_core::ModelProvider`，打通 OpenAI Chat Completions（`/v1/chat/completions`）及兼容网关的请求编码、流式 SSE 解码、推理块丢弃与降级规则、用量归一、首包前重试与全链路取消。

## 范围
- **做**：
  - 新建 `crates/provider-openai-chat/`（由根 `Cargo.toml` 的 `members = ["crates/*", "src-tauri"]` 自动纳入，不改动根 `Cargo.toml`），包名 `provider-openai-chat`，依赖 `agent-core`、`reqwest`、`serde`、`serde_json`、`futures-core`、`bytes`、`tokio`。
  - **请求编码**（严格对照 [ADR-0007](../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md) 第 2 节）：
    - 目标端点 `POST {base_url}/v1/chat/completions`（`stream: true`，默认附带 `stream_options: { "include_usage": true }` 且支持关闭以兼容旧网关）；通过 `CredentialStore` 读取密钥拼装 `Authorization: Bearer <secret>`（标记 `sensitive` 头并立即释放 `SecretString`），支持自定义 `base_url`、`extra_headers` 与系统角色切换（默认 `"developer"`，可配置 `"system"` 兼容网关）；
    - `system`（非空）编码为 `messages[0]`；`Role::User` 支持文本与图片（`ImageSource::Base64` 转 `data:{media_type};base64,{data}` URI，`Url` 直接映射 `image_url.url`）；
    - `Role::Assistant` 映射 `Text` 与 `ToolUse`（`tool_calls[{ id, type: "function", function: { name, arguments } }]`）；**出站严格丢弃全部 `Thinking` 与 `RedactedThinking`**，绝不伪装为普通 `assistant` 文本；过滤推理块与冗余空 `Text("")` 后若某条消息既无有效内容又无 `tool_calls`，整条跳过；
    - `Role::Tool` 将每个 `ToolResult` 拆分为独立 `role: "tool"` 消息（`tool_call_id`、`content`）：`is_error == true` 时文本前加 `[tool_error]\n`，图片按 ADR-0007 降级为 `[image omitted: {media_type}]`（URL 图片为 `[image omitted: url]`）；
    - `ToolDefinition` 映射为 `{ type: "function", function: { name, description, parameters, strict? } }`；`max_tokens` 映射为 `max_completion_tokens`（可配置回退 `max_tokens` 字段名兼容旧网关）、`stop_sequences` → `stop`、`reasoning.effort` → `reasoning_effort`。
  - **SSE 流式解码**：
    - 支持 `\r\n`/`\n`、多字节 UTF-8 跨 chunk 任意字节边界切分、跨包 JSON、`data: [DONE]`、注释心跳及 SSE 内嵌 `{"error": ...}`；
    - 按递增非冲突 IR 块 `index` 为无显式块边界的增量流合成 `BlockStart` / `BlockStop`：支持兼容网关 `delta.reasoning_content`（映射 `StreamBlockKind::Thinking`，不发 `ThinkingOpaque`）、`delta.content`（`Text`）与 `delta.tool_calls` 按各自 `tc.index` 聚合为独立 `ToolUse` 块（首片建立映射，后续分片只传 `arguments`）；
    - 收到 `data: [DONE]` 时按序发出全部未闭合块的 `BlockStop` 再发 `MessageStop`；未收到 `[DONE]` 提前 EOF 返回 `CoreError::Provider { retryable: true, .. }`；
    - 映射 `finish_reason`（`stop` / `tool_calls` / `function_call` / `length` / `content_filter` / 未知 → `Other`）与 `usage`（`prompt_tokens` → `input_tokens`、`completion_tokens` → `output_tokens`、`prompt_tokens_details.cached_tokens` → `cache_read_tokens`、`completion_tokens_details.reasoning_tokens` → `reasoning_tokens`、`total_tokens`）为稀疏 `PartialUsage`，未出现的字段保持 `None`。
  - **重试、脱敏与全链路取消**：首包前对 `429`/`5xx` 与可重试传输错误退避重试（尊重 `Retry-After`），`400`/`401`/`403`/`404` 单次即败不重试；建连前、退避睡眠与流式读取全程监听 `CancelToken` 立即中止；HTTP 与 SSE 错误消息擦除密钥原文。
  - **真实形状 fixture 与本地 mock HTTP 测试**：`tests/fixtures/` 存放含多轮 `tool_calls`、末两块拆分 `finish_reason` 与 `usage`（含 `cached_tokens` / `reasoning_tokens`）、兼容网关 `reasoning_content` 与流错误夹具；本地 `tokio::net::TcpListener` 验证请求编码、UTF-8 跨字节流、429 重试、400 不重试、三处取消时机、错误脱敏及与 `AgentRuntime` 两步工具往返。
- **不做**：
  - 不在并行波次内跨三协议抽取公共 `provider-common` crate（遵循“三次重复再抽象”原则，且保持与 `T-010`/`T-015` 文件集严格隔离，待三协议全部合入后再单独评估收敛）；
  - 不修改 `crates/agent-core/`、`crates/provider-anthropic/`、`src-tauri/` 或前端；不发起真实外网请求。

## 行为规格
- 给定含 `system`、Base64/URL `Image`、外源与本协议 `Thinking`/`RedactedThinking`、`ToolUse`、以及含图片与 `is_error: true` 的多条 `ToolResult` 的 `ModelRequest`，当编码 Chat Completions 请求 JSON，那么全部 `Thinking`/`RedactedThinking` 被静默丢弃、变空的 `Assistant` 消息被跳过不发出空消息、每条 `ToolResult` 拆为独立 `role: "tool"`、错误结果带 `[tool_error]\n` 前缀且图片降级为 `[image omitted: ...]`、Base64 图片转为 `data:` URI、`ToolDefinition` 保留 `strict`。
- 给定真实形状 SSE 字节流（包含 `delta.reasoning_content`、多工具交错 `tool_calls[i].index` 分片、空参数工具调用、中文多字节 UTF-8 按 1 字节切分、`finish_reason` 与末块 `usage` 分离、`[DONE]` 结束），当流式解码并通过 `ResponseAccumulator` 收敛，那么中文无 `U+FFFD`、各工具参数完整还原（空串解析为 `{}`）、`TokenUsage` 同时保留 `cache_read_tokens` 与 `reasoning_tokens`、且输出 `Message` 可直接再次编码往返。
- 给定本地 mock HTTP server 分别返回 `429`（`Retry-After: 0`）后成功、`429` 耗尽重试、`400` 错误、以及首包后断流或缺失 `[DONE]`，当调用 `ModelProvider::stream`，那么 `429` 重试成功、耗尽返回 `retryable: true`、`400` 仅请求 1 次返回 `retryable: false`、首包后断流不静默重试。
- 给定建连前取消、`429 + Retry-After: 30` 退避中取消、或挂起流中取消，当触发 `CancelSource::cancel()`，那么建连前零网络请求即返回 `CoreError::Cancelled`，退避与流中均在 200ms 内中止；缺密钥或 `401` 错误消息均不含密钥明文。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 请求编码、推理丢弃、空消息过滤、SSE/UTF-8 跨分片解码、`tool_calls` 聚合、`PartialUsage` 稀疏映射与真实形状 fixture 往返单测通过 | `cargo test -p provider-openai-chat --lib` |
| A2 | 本地 mock HTTP server 集成测试（流式、429 重试、400 单次即败、三处取消、断流报错、密钥脱敏与 `AgentRuntime` 两步工具往返）通过 | `cargo test -p provider-openai-chat --tests` |
| A3 | 微内核分层与全工作区门禁（格式、clippy、全量单测、slop、测试完整性与文档）通过 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && python harness/bin/hx.py check slop && python harness/bin/hx.py check tests && python harness/bin/hx.py check docs` |

## 设计要点
- 字段对照与降级规则以 [ADR-0007](../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md) 为准；流式参考 [T-010](T-010-provider-anthropic.md) 结构组织（`lib.rs`、`encode.rs`、`sse.rs`）并保持本 crate 完全独立，便于与 `T-011`/`T-015`/`T-016`/`T-020` 并行实施。
- 注意区分上游 `tool_calls[i].index` 与适配器合成的 IR `BlockStart { index }`，避免文本/思考块与工具块共用 `index = 0` 导致 `ResponseAccumulator` 冲突。

## 待澄清
（无）
