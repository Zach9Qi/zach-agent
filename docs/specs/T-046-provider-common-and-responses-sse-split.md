---
status: todo
updated: 2026-12-06
task: T-046
---

# T-046 抽离 provider-common 并拆解 Responses SSE

## 目标

抽取三协议共享的传输与 SSE 基础设施 crate `crates/provider-common`，消除约 1,600 行跨 crate 复制粘贴代码，同步修复三协议间已出现的 4 处行为漂移 Bug，并将 1,448 行生产代码的 `provider-openai-responses/src/sse.rs` 拆分为内聚子模块。

## 范围

- 做：
  - 新增 `crates/provider-common/`（依赖 `agent-core`、`security-redact`、`reqwest`、`tokio`、`bytes`、`futures-core`、`serde`、`serde_json`）：
    - 统一模型 ID 校验 `normalize_model_id` 与常量 `MAX_MODEL_ID_CHARS`（`src-tauri/src/config.rs` 也复用同一常量/口径）；
    - 统一 HTTP 客户端构建、`RetryConfig`、指数退避 `backoff_delay`、`parse_retry_after`、`cancellable_sleep`、有界响应体读取 `read_bounded_body` / `read_error_body_with_deadline`、重试循环封装；
    - 统一 `HttpErrorEnvelope`、错误映射 `map_http_error` / `map_transport_error` 与 `is_retryable_status`（统一收敛为 `429 | 500 | 502 | 503 | 504 | 529`，不再重试 `501`/`505` 等非瞬态 5xx）；
    - 统一基于 `security-redact` 的错误消息脱敏，删除三个 provider 内各自复制的 `redact_tokens`/`redact_sk_tokens`/`redact_prefixed_secret`，彻底修复 `provider-anthropic` 多字节中文吞字 Bug；
    - 统一 `SseLineFramer` 字节流切行、UTF-8 边界与 `finish_eof` 断流语义（半截 UTF-8 或半截 JSON 统一归类为可重试 `stream_disconnected`），以及 `spawn_sse_stream` / `ChannelEventStream`（带 `Drop` 任务中止与 `active_secret` 透传擦除）。
  - 三个 provider（`provider-anthropic`、`provider-openai-chat`、`provider-openai-responses`）切换至 `provider-common`：补齐 Anthropic `open_stream` 空 `base_url` 前置校验、补齐 Anthropic 与 OpenAI Chat 流式传输错误 `active_secret` 擦除、对齐 Anthropic EOF 半截断归类。
  - 将 `crates/provider-openai-responses/src/sse.rs` 拆分为 `sse/mod.rs`、`sse/wire.rs`（Wire DTO 与 null 兼容反序列化）、`sse/state.rs`（输出项状态机与事件补发）。
  - 新增 `crates/provider-common/tests/layering.rs` 结构测试（对应 [mechanical-guards.md](../quality/mechanical-guards.md) `G-08`）：锁定三协议均依赖 `provider-common` 且不再重定义公共传输/重试/脱敏函数。
- 不做：
  - 不改动 `agent-core` IR/SPI、不改动上层协议 JSON 请求/响应字段语义、不改动前端代码。

## 行为规格

- 给定 Anthropic 上游错误文本含 `Bearer tok_88失败原因`，当经错误映射脱敏时，密钥被替换为 `[REDACTED]` 且紧邻中文 `失败原因` 完整保留。
- 给定任意三协议上游返回 HTTP `501` 或 `505`，当发起流式或模型列表请求时，立即返回不可重试错误，不触发重试循环；返回 `429`/`500`/`502`/`503`/`504`/`529` 时仍按配置重试。
- 给定任意三协议在 SSE 多字节 UTF-8 字符或 JSON 帧中途断开连接（EOF），当解码器收敛时，统一返回可重试的 `stream_disconnected` 错误；若底层传输错误中回显了当前非 `sk-` 形态的 `active_secret`，错误消息中该密钥被完全擦除。
- 给定 `provider-anthropic` 传入空白 `base_url`，当调用 `stream` 时在发包前直接返回 `CoreError::InvalidInput`。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `provider-common` 及三协议新增回归测试（中文保留、501 不重试、EOF 断流、流传输密钥擦除、空 `base_url`）与防复制结构测试通过，全工作区测试零断言减少且全绿 | `cargo fmt --all -- --check; cargo clippy --workspace --all-targets -- -D warnings; cargo test --workspace` |
| A2 | 全量门禁通过 | `python harness/bin/hx.py gate` |

## 设计要点

- 架构依据：[ADR-0020](../architecture/adr/0020-architecture-boundaries-and-primitives-extraction.md) 第 2 节。
- 各协议仍保留协议专有的认证头构造、`list_models` 分页逻辑（Anthropic 分页 vs OpenAI 单页）、SSE 业务帧状态机与 `encode.rs` 协议编码，不做过度泛化。

## 待澄清

无。
