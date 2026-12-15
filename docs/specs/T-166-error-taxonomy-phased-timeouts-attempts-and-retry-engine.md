---
status: todo
updated: 2026-12-15
task: T-166
---

# T-166：精确错误恢复分类、分阶段超时、Attempt 隔离与单层重试引擎

依据 [ADR-0034](../architecture/adr/0034-resilience-resumable-turns-and-run-control.md) 第 1–3 节与 [exec-plan](../exec-plans/active/resilience-and-run-control.md) Phase 1。本任务只改 Rust 域内实现与测试，不改前端代码与 IPC 命令暴露。

## 目标

1. 用四态 `ProviderRecoveryAction` 取代 `CoreError::Provider.retryable: bool`，剔除欠费伪 `429`。
2. 流式 POST 取消传输层静默重试，补齐建连/响应头（30s）、TTFB（120s）与 `stream_idle_timeout`（180s）三阶段超时，并在断流/超时重连前重置 HTTP 连接池。
3. 在 `agent-core` 单步循环收口单层 `RetryPolicy`（最多 4 次重试、60s 封顶快败、不降级模型）、`Attempt` 隔离与 `v15` `attempts_json` 持久化。

## 非目标

- 不改 `RunRegistry` 会话槽位、不实现 `resume_session` 与 `skip_retry_wait` Tauri 命令、不扩充 `ChatStreamEvent` DTO（留待 `T-167`）。
- 不实现运行中 `Steer` / `Follow-up` 队列动作（留待 Phase 2），Phase 1 不允许写 `todo!()` / `unimplemented!()`。
- 不修改前端 `src/` 与 TS 生成文件（`runtime-dto` 及 `memory_storage` 仅做与 `CoreError::Provider`、`AgentEvent`、`TraceEntry.attempts` 对齐的最小适配；`agent-runtime` 仅接入 `ResettableHttpClient` 及向 `AgentRuntime` / `ContextManagerPlugin` 注入 `TokioRetrySleeper`；`context-manager` 仅接入摘要路径轻量重试与错误分类对齐）。

## 详细设计

### 1. 四态恢复动作与伪 429 排除
- `crates/agent-core/src/error.rs`：新增 `ProviderRecoveryAction`（`TransientTransport | RateLimitedOrOverloaded | ContextOverflow | Fatal`），将 `CoreError::Provider` 的 `retryable: bool` 直接替换为 `recovery: ProviderRecoveryAction` 与 `retry_after_ms: Option<u64>`（1.0 前不保留兼容字段）。
- `crates/provider-common/src/{error.rs, wire.rs}` 与 `crates/agent-core/src/accumulator.rs`：将计费/配额耗尽判定（`insufficient_quota`、`quota_exceeded`、`billing_hard_limit_reached`、`quota exceeded`）下沉至共享函数 `build_normalized_provider_error`（优先级高于 HTTP `429` 与 `rate_limit_error`，同时覆盖 `map_http_error` 与 `wire.rs` 的 `parse_sse_error` SSE 内嵌错误帧），一律判为 `Fatal` 并规范化错误码（如 `insufficient_quota`）；真 `429` 与 `529` 映射为 `RateLimitedOrOverloaded` 并保留上游 `Retry-After`/限流重置头解析出的完整毫秒数（不在传输层提前截断至 60s）；`400/401/403/404/422/501` 及 JSON 畸形映射 `Fatal`；`500/502/503/504` 与传输 I/O 断流映射 `TransientTransport`；同步升级 `wire.rs`（`is_retryable_error_code`/`parse_sse_error`）、三协议 SSE 解码器及 `agent-core/src/accumulator.rs` 的 `CoreError::Provider` 构造点，并修正既有误把 `"quota exceeded"` 当可重试的测试夹具。

### 2. 流式单次直出、分阶段超时与连接重建
- `crates/provider-common/src/http.rs` 与 `sse.rs`：流式 POST 请求（`open_json_sse_stream` 及调用方）关闭内部静默重试（`max_retries = 0`，不再走 `send_post_stream_with_retry` 多层重试）；仅保留 `list_models` 非流式 GET 自己的 `RetryConfig`。
- 引入 `StreamTimeoutConfig`：建连 + 响应头超时默认 `30_000 ms`、首事件 TTFB 超时默认 `120_000 ms`、SSE 流间空闲超时 `stream_idle_timeout` 默认 `180_000 ms`（触发时产出错误码 `stream_idle_timeout`，归类 `TransientTransport`）。
- `crates/provider-common/src/client.rs` 与 `crates/agent-runtime/src/runtime/{mod,state}.rs`：封装 `ResettableHttpClient`（生产构建按工厂重建新 `reqwest::Client` 以绕开僵死 HTTP/2 连接池；保留 `from_fixed_client` 使测试注入的自定义/`no_proxy` 客户端在 `reset()` 时不被覆盖）。`RuntimeOrchestrator` 改持 `ResettableHttpClient`：`ChatRuntime::new` 使用工厂重建模式，`ChatRuntime::with_components` 使用 `from_fixed_client(http_client)` 保护单测与 `e2e_harness` 的无代理客户端。
- `crates/agent-core/src/spi.rs`：`ModelProvider` 新增默认空方法 `fn reset_transport(&self) {}`；`provider-anthropic`、`provider-openai-chat`、`provider-openai-responses` 接入 `StreamTimeoutConfig`、新增 `with_resettable_client`（保留 `with_client` 包装 `from_fixed_client`）并覆写 `reset_transport()` 重置各自客户端；`RuntimeOrchestrator::build_provider_for_connection` 传入该可重置客户端句柄。

### 3. `agent-core` 单层重试、`Attempt` 隔离与 `v15` 存储
- `crates/agent-core/src/spi.rs`、`run_control.rs` 与 `crates/agent-runtime/src/runtime/turn_runner.rs`：新增 `RetrySleeper` SPI（`agent-core` 零 `tokio`/`reqwest` 依赖，在 `agent-runtime` 实现 `TokioRetrySleeper` 并于 `turn_runner.rs` 注入 `.with_retry_sleeper(...)`，使本 PR 独立合并后退避即真实异步可取消生效）；新增纯 `std` 的 `RunControl` / `RunControlToken` 控制句柄（支持 `cancel` 与分代 `skip_retry_wait` 唤醒，避免跳过信号跨重试轮次泄漏），在 `AgentRuntime` 提供 `run_turn_with_control`（`run_turn` / `run_turn_with_sink` 由 `CancelToken` 构造默认无跳过信号的 `RunControlToken` 委托执行，保证 `T-166` 与 `T-167` 零接口断层）。
- `crates/agent-core/src/runtime/step.rs`、`retry.rs` 与 `crates/context-manager/src/{lib.rs, pipeline/summarize.rs}`：主步循环整合 `RetryPolicy`（默认 `max_retries = 4` 即最多 5 次尝试，指数退避基数 `1_000 ms` + jitter；优先读取 `retry_after_ms`，单次等待封顶 `60_000 ms`——若 `retry_after_ms > 60_000` 立即快速失败并在错误信息中附带剩余等待时长；禁止自动降级模型）。下一次网络重试前调用 `provider.reset_transport()`；退避等待可被 `skip_retry_wait` 或 `cancel` 唤醒。上下文摘要路径 `execute_cancellable_summary_call` 复用轻量重试（默认最多 `2` 次重试、单次封顶 `15_000 ms`、触发 `reset_transport()`，不发射主对话重试事件）：为 `ContextManagerPlugin` 新增 `with_retry_sleeper(Arc<dyn RetrySleeper>)`（默认空休眠供纯单测，保持 `context-manager` 零 `tokio` 依赖），并由 `RuntimeOrchestrator::new`（`crates/agent-runtime/src/runtime/state.rs`）注入 `TokioRetrySleeper`。
- `crates/agent-core/src/records.rs`、`ir/events.rs` 与 `runtime/trace.rs`：新增 `TraceAttemptRecord`（`attempt_index`, `model`, `status`, `error_code`, `error_message`, `duration_ms`, `first_token_ms`, `had_partial_output`, `created_at_ms`）写入 `TraceEntry.attempts`；中途吐出部分文本/思考后断流时，隔离失败 `Attempt`（不写 `messages`、不调度工具）并广播 `AgentEvent::{StepAttemptFailed, StepRetryScheduled, StepRetryResolved}`。
- `crates/storage-sqlite/src/schema.rs` 与 `traces.rs`：`CURRENT_SCHEMA_VERSION` 升至 `15`，`traces` 表增加 `attempts_json TEXT NOT NULL`（1.0 前直接改 DDL，不做旧库迁移）。

## 验收标准（含单一归属层验证）

- [ ] `provider-common` 单测验证：HTTP 与 SSE 内嵌帧两路径的伪 `429` 欠费（`insufficient_quota`/`quota exceeded`/`billing_hard_limit_reached`）均判 `Fatal`；真 `429`/`529` 判 `RateLimitedOrOverloaded` 且保留 >60s 的原始 `retry_after_ms`；流式 POST 在故障桩下仅发起 1 次请求（`max_retries = 0`）；TTFB 与 `stream_idle_timeout` 超时归类 `TransientTransport` 且错误码为 `stream_idle_timeout`；`ResettableHttpClient` 工厂模式可重建连接池且 `from_fixed_client` 不覆写测试定制客户端。
  - check: `cargo test -p provider-common`
- [ ] `agent-core` 与 `context-manager` 单测验证：`RetryPolicy` 默认最多重试 4 次（共 5 次尝试）；`retry_after_ms > 60_000` 立即快速失败并保留剩余等待时长提示；中途断流（`had_partial_output = true`）不产生持久化 `Assistant` 消息或工具执行，正确隔离失败 `Attempt` 到 `TraceEntry.attempts` 并按序发出 `StepAttemptFailed` -> `StepRetryScheduled` -> `StepRetryResolved`；退避等待可被 `skip_retry_wait` 与 `cancel` 唤醒；摘要路径在瞬态故障下可执行轻量重试；`layering.rs` 守卫零 `tokio`/`reqwest` 依赖。
  - check: `cargo test -p agent-core -p context-manager`
- [ ] `storage-sqlite` 与全仓验证：Schema `v15` `traces.attempts_json` 写入与读取往返完整；`ChatRuntime::new` / `with_components` 的 `ResettableHttpClient` 与 `TokioRetrySleeper` 注入通过全工作区编译、单测与 lint。
  - check: `cargo test -p storage-sqlite; if ($LASTEXITCODE -eq 0) { cargo test --workspace }; if ($LASTEXITCODE -eq 0) { cargo clippy --workspace --lib --bins -- -D warnings }`
- [ ] 仓库门禁通过。
  - check: `python harness/bin/hx.py gate`

## 待澄清

无（8 项架构与交互决策已全部确认）。
