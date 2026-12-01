---
status: draft
updated: 2026-12-01
task: T-008
---

# T-008 agent-core 协议无关 IR 与插件 SPI

## 目标
在 `agent-core` 中落地覆盖三大模型协议的协议无关 IR、六类插件 SPI trait、凭据脱敏原语与机械依赖边界守卫，使执行循环（[T-009](T-009-react-loop.md)）、首个协议适配器（[T-010](T-010-provider-anthropic.md)）与系统钥匙串（`T-011`）基于冻结契约并行推进。

## 范围
- **做**：
  - 按 [ADR-0007](../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md) 更新 `crates/agent-core/Cargo.toml`，只引入 `serde`（`derive`）、`serde_json`、`futures-core`。
  - 在 `crates/agent-core/src/` 实现协议无关 IR 类型：
    - `ProtocolKind`、`ModelRequest`、`Message`、`Role`（`User` / `Assistant` / `Tool`）、`ReasoningConfig`；
    - `ContentBlock`（`Text`、`Image`、`ToolUse`、`ToolResult`、`Thinking`、`RedactedThinking`）及显式带源协议标记的 `ReasoningOpaque`；
    - `ToolDefinition`、`StopReason`（覆盖三协议全部停止原因与 `Other(String)`）、`TokenUsage` 与全字段可选的 `PartialUsage`（含缓存读写与推理计数）、`ModelStreamEvent`（`MessageStart` / `MessageDelta` 携带 `Option<PartialUsage>` 且 `MessageDelta.stop_reason` 为 `Option<StopReason>`）、`ModelResponse`；
    - `AgentEvent`（`RunStarted`、`StepStarted`、`ModelStream`、`ModelCompleted`、`ToolCallStarted`、`ApprovalRequested`、`ApprovalResolved`、`ToolCallFinished`、`StepFinished`、`RunFinished`）、`RunOutcome`（`Completed`、`Cancelled`、`MaxStepsExceeded`、`Failed { error: String }`）、`RunResult`、`SessionRecord`、`StoredMessage`、`TraceEntry`。
  - 实现插件 SPI trait 与公共原语（完整签名与语义按 ADR-0007 第 3 节冻结）：
    - `ModelProvider`、`Tool`（含 `ToolCallContext { session_id, step_index, tool_use_id, tool_name, arguments }`、`ToolOutput { content, is_error }`）、`Storage`（会话创建/读取/列表、消息与 Trace 追加/加载）、`Context`（含 `ContextInput`、`PreparedContext`）、`Hook`（`before_model`、`before_tool` 返回 `ToolHookDecision`、`after_tool`、`on_event`，均提供默认 no-op 实现）、`ApprovalHandler`（`request_approval(&self, req, cancel) -> BoxFuture<Result<ApprovalDecision, CoreError>>`）、`CredentialStore`（异步 `get_secret -> BoxFuture<Result<Option<SecretString>, CoreError>>` 缺密钥返回 `Ok(None)`，`set_secret`、`delete_secret`）；
    - `SecretString`（`Debug`/`Display` 固定输出 `[REDACTED]`，`Drop` 中安全清零内存，不衍生 `Serialize`）；
    - `CancelSource` / `CancelToken`（基于 `AtomicBool` + `Mutex` 槽位表，零 `unsafe`；`CancelFuture::poll` 在持锁后二次复查 `AtomicBool` 防丢失唤醒，`Drop` 时移除自身槽位 Waker 防高频 `select!` 泄漏）；
    - `CoreError`（区分 `Provider`、`Tool`、`Storage`、`Context`、`Credential`、`InvalidInput`、`PolicyDenied`、`Cancelled`、`MaxStepsExceeded`、`Internal`，带 `retryable` / `status_code` 等结构化信息）。
  - 扩展 [manifest.rs](../../crates/agent-core/tests/manifest.rs) 与 [layering.rs](../../crates/agent-core/tests/layering.rs)：除桌面壳外，一并禁止 `tokio*`、`async-std`、`smol`、`async-io`、`mio`、`reqwest`、`hyper*`、`ureq`、`surf`、`isahc`、`awc`、`h2`、`rustls`、`native-tls`、`rusqlite`、`libsqlite3-sys`、`sqlx*`、`diesel*`、`sea-orm*`、`sled`、`rocksdb`、`keyring` 出现在 `agent-core` 依赖表、`Cargo.lock` 传递闭包与源码路径引用中；依赖匹配改为精确名或带 `-` 边界前缀（不使用通用 `.contains()`，防误伤 `oauth2` 等），源码检查把带连字符禁用 crate 映射为下划线模块根（`async_std`、`async_io`、`native_tls`、`sea_orm`、`libsqlite3_sys`），并补充故意违规的负向测试样例与合法相似名正向测试样例。
  - 新增 `crates/agent-core/tests/ir_capability.rs`：对照 ADR-0007 三协议对照表逐行验证 IR（含 `PartialUsage` 共享流式合规样例）构造与 `serde_json` 往返，并测试 `SecretString` 脱敏与 `CancelToken` 并发唤醒/无泄漏。
  - 验收通过后将 [ADR-0007](../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md) 状态改为 `accepted`。
- **不做**：
  - 不实现 ReAct 循环与 `ResponseAccumulator`（见 [T-009](T-009-react-loop.md)）；
  - 不编写任何协议线格式编解码或 HTTP 客户端代码（见 [T-010](T-010-provider-anthropic.md)）；
  - 不提前定义 M3 的 `Retriever` trait。

## 行为规格
- 给定 ADR-0007 三协议对照表涵盖的全部 IR 概念（顶层 `system`、三种 `Role`、`Text`、base64/URL `Image`、`ToolDefinition`、`ToolUse`、含多模态与错误标记的 `ToolResult`、带 `ProtocolKind` 与 `item_id` 的 `Thinking`/`RedactedThinking`、全部 `StopReason`、含缓存读写与推理计数的 `TokenUsage` / `PartialUsage`、`ModelStreamEvent` 与 `ModelResponse`），当构造实例并通过 `serde_json` 序列化与反序列化，那么往返后结果与原值一致，不丢失源协议标记或扩展字段。
- 给定承载明文密钥的 `SecretString`，当以 `{:?}` 或 `{}` 格式化，那么输出恒为 `[REDACTED]` 且不含明文任何片段；只有显式调用 `.expose()` 才能读取内部 `&str`。
- 给定多个并发挂起的 `CancelToken::cancelled()` future，当调用配对 `CancelSource::cancel()`，那么全部等待任务被唤醒且 `is_cancelled()` 为 `true`；在取消后新建的等待 future 立即就绪；多线程并发执行 `poll()` 与 `cancel()` 时不发生丢失唤醒或死锁；未取消状态下循环创建、poll 并 `drop` `cancelled()` future 10,000 次时，内部等待槽位不随次数线性增长（残留数 ≤ 1）。
- 给定六个 SPI trait 与 `ApprovalHandler`（含 `CredentialStore::get_secret` 未命中返回 `Ok(None)` 契约），当作为 `Arc<dyn Trait>` 组合使用，那么均满足对象安全；全 crate 在 `unsafe_code = "forbid"`、`missing_debug_implementations = "warn"` 与 `clippy -D warnings` 下零警告通过。
- 给定测试中向模拟 `Cargo.lock` 传递闭包或源码注入 `tokio`、`reqwest`、`hyper`、`rusqlite`、`sqlx`、`keyring`、`tauri` 及带连字符 crate 的下划线源码路径（`use async_std::...`、`use native_tls::...`、`use sea_orm::...`），当运行结构测试，那么全部被拦截并指出违规链或源码行；合法相似依赖名（如 `oauth2` 不命中 `h2`）不被误判；真实 `agent-core` 的闭包与源码检查通过。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | IR 能力清单覆盖 ADR-0007 对照表每一行，含 `PartialUsage` 往返、`SecretString` 脱敏与 `CancelToken` 并发唤醒/无泄漏测试 | `cargo test -p agent-core --test ir_capability` |
| A2 | 依赖边界机械守卫（`manifest` 精确/边界前缀匹配与 `layering` 连字符下划线源码拦截正反样例及真实闭包）通过 | `cargo test -p agent-core --test manifest --test layering` |
| A3 | 全工作区格式、严苛 clippy、全量单测、slop 与文档一致性通过 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && python harness/bin/hx.py check slop && python harness/bin/hx.py check docs` |

## 设计要点
- 字段、降级语义与依赖边界详见 [ADR-0007](../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md)。
- 异步方法签名使用 `BoxFuture` / `BoxStream`（`futures_core::Stream`），确保在 Edition 2024 与 `rust-version = "1.97"` 下无需 `async-trait` 宏即可动态分发。
- 预计 diff 约 400 行以内；实现时保持模块粒度清晰（`ir.rs`、`spi.rs`、`error.rs`、`cancel.rs`、`secret.rs`），不加无调用方的辅助函数。

## 待澄清
（无）
