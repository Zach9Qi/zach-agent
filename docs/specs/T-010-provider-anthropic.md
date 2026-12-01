---
status: draft
updated: 2026-12-01
task: T-010
---

# T-010 首个协议适配 crate：Anthropic Messages

## 目标
新增独立协议适配器 crate `crates/provider-anthropic` 实现 `agent-core::ModelProvider`，打通 Anthropic Messages 流式协议的请求编码、SSE 解码、真实响应形状往返与错误重试/取消，验证协议无关 IR 无结构缺口。

## 范围
- **做**：
  - 新建 `crates/provider-anthropic/` 并接入根 `Cargo.toml` workspace `members`（包名 `provider-anthropic`，依赖 `agent-core`、`reqwest`、`serde`、`serde_json`、`futures-core`、`bytes`、`tokio`；优先复用 `Cargo.lock` 既有依赖族）。
  - **请求编码**：将 `ModelRequest` 映射为 `POST {base_url}/v1/messages`（`stream: true`）：
    - 顶层 `system`、相邻同角色合并、`Role::Tool` 转 `user` `tool_result`（支持文本与图片、`is_error`）、`ToolDefinition`、`max_tokens` 默认回退值；
    - 保留源协议为 `AnthropicMessages` 且带 `signature` 的 `Thinking` 与带 `data` 的 `RedactedThinking`，丢弃异协议或无签名推理块；
    - 通过 `CredentialStore` 读取密钥，支持默认 `x-api-key` + `anthropic-version: 2023-06-01` 或 `Authorization: Bearer` 认证头、自定义网关 `base_url` 与可选扩展头，仅在组请求头瞬间调用 `SecretString::expose()`。
  - **SSE 流式解码**：解析分片字节流（兼容 `\r\n` / `\n`、跨包截断、多行 `data:`、`ping` 事件），把 `message_start`、`content_block_start`、`content_block_delta`（`text_delta` / `thinking_delta` / `signature_delta` / `input_json_delta`）、`content_block_stop`、`message_delta`、`message_stop`、`error` 映射为 `ModelStreamEvent`；`signature_delta` 缓冲并在 `content_block_stop` 前合成为 `ThinkingOpaque`；按 [ADR-0007](../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md) 把 `raw.input_tokens + cache_read + cache_creation` 归一化为 `TokenUsage.input_tokens`。
  - **错误映射、首包前重试与取消**：将 HTTP `400`/`401`/`403`/`404`/`429`/`5xx`/`529` 与 SSE `error` 事件映射为带 `retryable` 与 `status_code` 的 `CoreError::Provider`；仅在首包发出前对可重试状态（`429`/`500`/`502`/`503`/`529`）执行有限次退避重试（尊重 `Retry-After`）；全过程响应 `CancelToken` 立即中止；错误信息绝不泄露密钥。
  - **测试与真实形状 fixture**：
    - `tests/fixtures/` 放置覆盖 thinking+signature、redacted_thinking、多模态 tool_result、7 种 `stop_reason` 与缓存读写用量的真实形状测试夹具；
    - 本地 `tokio::net::TcpListener` mock HTTP server 集成测试验证请求头/请求体、跨分片 SSE 解码、429 重试成功、流中途断连报错、缺密钥报错与取消中止。
- **不做**：
  - 不提前抽离三协议共用 HTTP/SSE 底座 crate（遵循三次重复再抽象原则）；
  - 不改 `src-tauri` 与前端（由 `T-012` 接入）；
  - 不发起真实外网请求。

## 行为规格
- 给定含 `system`、本协议 `Thinking`（带 `signature`）、`RedactedThinking`、`ToolUse`、`ToolResult`（含 `Image`）与一条 `OpenAiResponses` 外源 `Thinking` 的历史消息，当编码 Anthropic 请求 JSON，那么外源 `Thinking` 被丢弃、本协议推理载荷完整保留、`Tool` 与相邻 `User` 自动合并、不出现无签名 `thinking` 块。
- 给定真实形状 SSE fixture（含 `ping`、跨分片 JSON、`thinking_delta` + `signature_delta`、`redacted_thinking`、`input_json_delta`、缓存读写 token、`pause_turn` / `refusal` / `model_context_window_exceeded`），当流式解码为 `ModelStreamEvent` 并在测试中拼装为 `Message` 后再重新编码为下次请求，那么全部块、签名、归一化用量与 `StopReason` 完整往返。
- 给定本地 mock HTTP server 首次返回 `429`（`Retry-After: 0`）、二次返回合法 SSE 流，当调用 `ModelProvider::stream`，那么自动重试并产出完整事件流；若首包后连接断开，则不再静默重试而是返回错误。
- 给定本地 mock HTTP server 在发出首个文本块后挂起，当触发 `CancelToken`，那么流立即中止且释放连接；给定缺失凭据或 `401` 响应，那么返回明确错误且错误信息不含密钥原文。
- 给定 `provider-anthropic` 接入根工作区，当运行 `agent-core` 分层与清单测试，那么依然全部通过（`reqwest`/`tokio` 未反向污染内核）。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 请求编码、跨协议降级、SSE 解析与真实形状 fixture 往返单测通过 | `cargo test -p provider-anthropic --lib` |
| A2 | 本地 mock HTTP server 集成测试（流式、429 重试、错误映射、取消、密钥脱敏）通过 | `cargo test -p provider-anthropic --tests` |
| A3 | 微内核分层与全工作区门禁保持通过 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && python harness/bin/hx.py check slop && python harness/bin/hx.py check docs` |

## 设计要点
- 仅依赖 [T-008](T-008-ir-and-spi.md) 的 IR 与 SPI，可与 [T-009](T-009-react-loop.md) 并行开发；待 T-009 合并后再由 `T-012` 串联端到端循环。
- 字段与降级规则严格对照 [ADR-0007](../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md)；如在实现真实形状 fixture 时发现 IR 字段缺口，先补 ADR-0007 再改 IR。
- 若实现接近约 400 行 diff 上限，优先保持 SSE 状态机与 DTO 映射紧凑直接，不写多余抽象。

## 待澄清
（无）
