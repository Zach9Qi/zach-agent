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
    - `ToolDefinition`、`StopReason`（覆盖三协议全部停止原因与 `Other(String)`）、`TokenUsage`（含缓存读写与推理计数）、`ModelStreamEvent`、`ModelResponse`；
    - `AgentEvent`、`RunOutcome`、`RunResult`、`SessionRecord`、`StoredMessage`、`TraceEntry`。
  - 实现插件 SPI trait 与公共原语：
    - `ModelProvider`、`Tool`（含 `ToolCallContext`、`ToolOutput`）、`Storage`、`Context`（含 `ContextInput`、`PreparedContext`）、`Hook`（含 `ToolHookDecision` 与 `ApprovalRisk`）、`ApprovalHandler`、`CredentialStore`；
    - `SecretString`（`Debug`/`Display` 固定输出 `[REDACTED]`，`Drop` 中安全清零内存，不衍生 `Serialize`）；
    - `CancelSource` / `CancelToken`（基于 `AtomicBool` + `Mutex<Vec<Waker>>`，零 `unsafe`）；
    - `CoreError`（区分 `Provider`、`Tool`、`Storage`、`Context`、`Credential`、`InvalidInput`、`PolicyDenied`、`Cancelled`、`MaxStepsExceeded`、`Internal`，带 `retryable` / `status_code` 等结构化信息）。
  - 扩展 [manifest.rs](../../crates/agent-core/tests/manifest.rs) 与 [layering.rs](../../crates/agent-core/tests/layering.rs)：除桌面壳外，一并禁止 `tokio*`、`async-std`、`smol`、`async-io`、`mio`、`reqwest`、`hyper*`、`ureq`、`surf`、`isahc`、`awc`、`h2`、`rustls`、`native-tls`、`rusqlite`、`libsqlite3-sys`、`sqlx*`、`diesel*`、`sea-orm*`、`sled`、`rocksdb`、`keyring` 出现在 `agent-core` 依赖表、`Cargo.lock` 传递闭包与源码路径引用中，并补充故意违规的负向测试样例。
  - 新增 `crates/agent-core/tests/ir_capability.rs`：对照 ADR-0007 三协议对照表逐行验证 IR 构造与 `serde_json` 往返，并测试 `SecretString` 脱敏与 `CancelToken` 唤醒。
  - 验收通过后将 [ADR-0007](../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md) 状态改为 `accepted`。
- **不做**：
  - 不实现 ReAct 循环与 `ResponseAccumulator`（见 [T-009](T-009-react-loop.md)）；
  - 不编写任何协议线格式编解码或 HTTP 客户端代码（见 [T-010](T-010-provider-anthropic.md)）；
  - 不提前定义 M3 的 `Retriever` trait。

## 行为规格
- 给定 ADR-0007 三协议对照表涵盖的全部 IR 概念（顶层 `system`、三种 `Role`、`Text`、base64/URL `Image`、`ToolDefinition`、`ToolUse`、含多模态与错误标记的 `ToolResult`、带 `ProtocolKind` 与 `item_id` 的 `Thinking`/`RedactedThinking`、全部 `StopReason`、含缓存读写与推理计数的 `TokenUsage`、`ModelStreamEvent` 与 `ModelResponse`），当构造实例并通过 `serde_json` 序列化与反序列化，那么往返后结果与原值一致，不丢失源协议标记或扩展字段。
- 给定承载明文密钥的 `SecretString`，当以 `{:?}` 或 `{}` 格式化，那么输出恒为 `[REDACTED]` 且不含明文任何片段；只有显式调用 `.expose()` 才能读取内部 `&str`。
- 给定处于挂起等待的 `CancelToken::cancelled()` future，当调用配对 `CancelSource::cancel()`，那么等待任务立即被唤醒完成且 `is_cancelled()` 为 `true`；在取消后新建的等待 future 立即就绪。
- 给定六个 SPI trait 与 `ApprovalHandler`，当作为 `Arc<dyn Trait>` 组合使用，那么均满足对象安全；全 crate 在 `unsafe_code = "forbid"`、`missing_debug_implementations = "warn"` 与 `clippy -D warnings` 下零警告通过。
- 给定测试中向模拟 `Cargo.lock` 传递闭包或源码注入 `tokio`、`reqwest`、`hyper`、`rusqlite`、`sqlx`、`keyring`、`tauri`，当运行结构测试，那么全部被拦截并指出违规链或源码行；真实 `agent-core` 的闭包与源码检查通过。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | IR 能力清单覆盖 ADR-0007 对照表每一行，含序列化往返、`SecretString` 脱敏与 `CancelToken` 唤醒 | `cargo test -p agent-core --test ir_capability` |
| A2 | 依赖边界机械守卫（`manifest` + `layering` 正反样例与真实闭包）通过 | `cargo test -p agent-core --test manifest --test layering` |
| A3 | 全工作区格式、严苛 clippy、全量单测、slop 与文档一致性通过 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && python harness/bin/hx.py check slop && python harness/bin/hx.py check docs` |

## 设计要点
- 字段、降级语义与依赖边界详见 [ADR-0007](../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md)。
- 异步方法签名使用 `BoxFuture` / `BoxStream`（`futures_core::Stream`），确保在 Edition 2024 与 `rust-version = "1.97"` 下无需 `async-trait` 宏即可动态分发。
- 预计 diff 约 400 行以内；实现时保持模块粒度清晰（`ir.rs`、`spi.rs`、`error.rs`、`cancel.rs`、`secret.rs`），不加无调用方的辅助函数。

## 待澄清
（无）
