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
    - 保留源协议为 `AnthropicMessages` 且带 `signature` 的 `Thinking` 与带 `data` 的 `RedactedThinking`，丢弃异协议或无签名推理块与冗余空 `Text("")`；过滤后若某条消息剩余 `content` 为空则跳过该空消息并重新合并相邻同角色消息，绝不发出 `content: []`；
    - 通过 `CredentialStore` 读取密钥，支持默认 `x-api-key` + `anthropic-version: 2023-06-01` 或 `Authorization: Bearer` 认证头、自定义网关 `base_url` 与可选扩展头，仅在组请求头瞬间调用 `SecretString::expose()`。
  - **SSE 流式解码**：解析分片字节流（兼容 `\r\n` / `\n`、多字节 UTF-8 跨任意 chunk 边界切分、跨包 JSON 截断、多行 `data:`、`ping` 事件），把 `message_start`、`content_block_start`、`content_block_delta`（`text_delta` / `thinking_delta` / `signature_delta` / `input_json_delta`）、`content_block_stop`、`message_delta`、`message_stop`、`error` 映射为 `ModelStreamEvent`；`signature_delta` 缓冲并在 `content_block_stop` 前合成为 `ThinkingOpaque`；按 [ADR-0007](../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md) 在 `message_start` 产出归一化 `PartialUsage`（`input_tokens = Some(raw.input + cache_read + cache_creation)`），在 `message_delta` 仅填实际出现的 `output_tokens`（未重发的输入/缓存字段置 `None`，避免冲刷 `message_start` 用量）。
  - **错误映射、首包前重试与取消**：将 HTTP `400`/`401`/`403`/`404`/`429`/`5xx`/`529` 与 SSE `event: error` 映射为带 `retryable` 与 `status_code` 的 `CoreError::Provider`；仅在首包发出前对可重试状态（`429`/`500`/`502`/`503`/`529`）执行有限次退避重试（尊重 `Retry-After`），`400`/`401`/`403`/`404` 单次即败不重试；建连前、退避睡眠中与流式读取全过程通过 `select!` 监听 `CancelToken` 立即中止；错误信息绝不泄露密钥。
  - **测试与真实形状 fixture**：
    - `tests/fixtures/` 放置覆盖 thinking+signature、redacted_thinking、多模态 tool_result、7 种 `stop_reason`、SSE `event: error` 与缓存读写用量的真实形状测试夹具；
    - 本地 `tokio::net::TcpListener` mock HTTP server 集成测试验证请求头/请求体、跨分片 SSE 与 UTF-8 解码、429 重试成功与重试耗尽、400 单次即败、`Retry-After` 退避睡眠中与建连前取消、流中途断连报错、缺密钥报错与取消中止。
- **不做**：
  - 不提前抽离三协议共用 HTTP/SSE 底座 crate（遵循三次重复再抽象原则）；
  - 不改 `src-tauri` 与前端（由 `T-012` 接入）；
  - 不发起真实外网请求。

## 行为规格
- 给定含 `system`、本协议 `Thinking`（带 `signature`）、`RedactedThinking`、`ToolUse`、`ToolResult`（含 `Image`）、一条仅含 `OpenAiResponses` 外源 `Thinking` 的 `Assistant` 消息及夹在两侧的 `User` 消息，当编码 Anthropic 请求 JSON，那么外源 `Thinking` 被丢弃且变空的 `Assistant` 消息被跳过、两侧 `User` 消息自动合并、本协议推理载荷完整保留、不出现无签名 `thinking` 块或 `content: []`。
- 给定真实形状 SSE fixture（含 `ping`、跨分片 JSON、中文多字节 UTF-8 按单字节切分、`thinking_delta` + `signature_delta`、`redacted_thinking`、`input_json_delta`、仅 `message_start` 含缓存读写 token 而 `message_delta` 仅含 `output_tokens`、`pause_turn` / `refusal` / `model_context_window_exceeded` 与 `event: error`），当流式解码为 `ModelStreamEvent`，那么中文字符无损解码不出现 `U+FFFD`、`message_delta` 中未重发的输入与缓存字段为 `None`、`event: error` 映射为 `CoreError::Provider`，且合法流拼装为 `Message` 后再重新编码为下次请求可完整往返。
- 给定本地 mock HTTP server 首次返回 `429`（`Retry-After: 0`）、二次返回合法 SSE 流，当调用 `ModelProvider::stream`，那么自动重试并产出完整事件流；给定持续返回 `429`/`529` 超过最大重试次数，那么停止重试并返回 `CoreError::Provider { retryable: true, .. }`；给定返回 `400`，那么仅请求 1 次即失败不重试；若首包后连接断开，则不再静默重试而是返回错误。
- 给定本地 mock HTTP server 返回 `429` + `Retry-After: 30` 进入退避睡眠、或建连前已取消、或在发出首个文本块后挂起，当触发 `CancelToken`，那么建连前零网络请求即返回 `CoreError::Cancelled`，退避睡眠中在 200ms 内立即中止不阻塞满 30 秒，流挂起时立即中止并释放连接；给定缺失凭据或 `401` 响应，那么返回明确错误且错误信息不含密钥原文。
- 给定 `provider-anthropic` 接入根工作区，当运行 `agent-core` 分层与清单测试，那么依然全部通过（`reqwest`/`tokio` 未反向污染内核）。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 请求编码、空消息过滤与重合并、跨协议降级、SSE/UTF-8 跨分片解码、`PartialUsage` 映射、SSE `error` 与真实形状 fixture 往返单测通过 | `cargo test -p provider-anthropic --lib` |
| A2 | 本地 mock HTTP server 集成测试（流式、429 重试成功与耗尽、400 单次即败、建连前/退避中/流中取消、断连报错、缺密钥/401 脱敏）通过 | `cargo test -p provider-anthropic --tests` |
| A3 | 微内核分层与全工作区门禁保持通过 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && python harness/bin/hx.py check slop && python harness/bin/hx.py check docs` |

## 设计要点
- 仅依赖 [T-008](T-008-ir-and-spi.md) 的 IR 与 SPI，可与 [T-009](T-009-react-loop.md) 并行开发；待 T-009 合并后再由 `T-012` 串联端到端循环。
- 字段与降级规则严格对照 [ADR-0007](../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md)；如在实现真实形状 fixture 时发现 IR 字段缺口，先补 ADR-0007 再改 IR。
- 若实现接近约 400 行 diff 上限，优先保持 SSE 状态机与 DTO 映射紧凑直接，不写多余抽象。

## 待澄清
（无）
