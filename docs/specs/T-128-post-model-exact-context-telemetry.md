---
status: doing
updated: 2026-12-13
task: T-128
---

# T-128 单步模型返回后精确上下文遥测 SPI 与实时补发

## 目标
让多步工具执行与首轮对话在每一步模型调用返回权威 `TokenUsage` 后，内核立即推导出该步的精确上下文水位（`ContextUsageSource::Exact` + 等比归一化六模块分布）并经既有 `AgentEvent::ContextStatusUpdated` / `ChatStreamEvent::ContextStatusUpdated` 事件实时下发，配合 [T-127](T-127-context-module-breakdown-ui.md) 实现单轮运行期间逐步刷新上下文占用，不再等到整轮结束才出现。

## 范围
- 做：
  - `crates/agent-core/src/spi.rs` 与 `crates/agent-core/src/lib.rs`：
    - 新增并导出 `PostModelContextInput`（携带 `session_id`、`protocol`、`model`、`system`、`history`、`tools`、`latest_compaction`、`assistant_message`、`usage`、`max_context_tokens`、`window_tokens_known`、`max_output_tokens`、`auto_compact_enabled`、`auto_compact_threshold_percent`）。
    - 在 `Context` SPI 新增默认返回 `None` 的对象安全同步方法 `observe_step_usage(&self, _input: PostModelContextInput) -> Option<ContextTelemetry>`，保持 `PassThroughContext` 及无遥测测试桩零破坏与原有事件序列不变。
  - `crates/agent-core/src/ir/events.rs` 与 `crates/agent-core/src/runtime/{mod,step}.rs`：
    - 在 `prepare_model_request` 跑完 `before_model` 钩子后轻量捕获生效的模型名、系统指令、工具定义与最大输出上限（不复制含图片 Base64 的 `messages`）。
    - 在 `handle_model_response` 收到常规模型响应（非 `StopReason::ContextWindowExceeded`、非取消、`!step.context_hard_truncated`、`usage.input_tokens > 0`，且非“非 `ToolUse` 终步但携带未执行 `tool_uses` 需立即补写错误 `ToolResult`”情形）后，调用 `self.context.observe_step_usage(...)`；返回 `Some(telemetry)` 时立即在 `ModelCompleted` 之后（工具执行或终步收口之前）发射 `AgentEvent::ContextStatusUpdated { session_id, step_index, telemetry }`。
  - `crates/context-manager/src/{lib.rs,pipeline/waterline.rs}`：
    - 实现 `observe_post_model_context` 及 `ContextManagerPlugin::observe_step_usage_sync` / `Context::observe_step_usage`：复用与 `prepare_context` 相同的预算窗口、自动压缩阈值、摘要锚点组装、历史清洗与第 1 层微裁剪逻辑；当 `usage.input_tokens == 0`、窗口预算非法或发生小窗微裁剪软上限收紧（`micro_prune_cap_tightened`）时返回 `None`；否则将本步 `assistant_message` 追加在已清洗历史之后（保留尚未配对的 `ToolUse` 块以准确归入 `tool_io_tokens`），按 `input_tokens + output_tokens.saturating_sub(reasoning_tokens)` 计算精确占用并经 `normalize_breakdown_to_total` 归一化输出 `ContextUsageSource::Exact` 遥测。
  - 在 `crates/context-manager`、`crates/agent-core` 与 `crates/agent-runtime` 补齐单元测试与端到端多步/自动压缩编排集成测试。
- 不做：
  - 不修改任何 IPC DTO 结构、`ts-rs` 生成类型、SQLite Schema 或前端代码（前端已在 [T-127](T-127-context-module-breakdown-ui.md) 兼容流中连续 `exact` 刷新与 `exact_plus_delta` 保活）。
  - 不更改 `Context::prepare` 调用次数、步前 `ContextStatusUpdated` 语义、自动压缩触发时机或 `PassThroughContext` 事件序列。

## 行为规格
1. **给定** 使用 `ContextManagerPlugin` 的多步工具会话（含首轮无历史锚点场景），第 0 步模型返回 `StopReason::ToolUse` 与 `usage = { input_tokens: 10_000, output_tokens: 1_200, reasoning_tokens: Some(400) }`，第 1 步模型返回终步正文与 `usage = { input_tokens: 14_500, output_tokens: 300 }`；
   **当** 执行整轮 `run_turn` / `spawn_message_run`；
   **那么** 第 0 步步前 `ContextStatusUpdated` 为 `Estimated`，`ModelCompleted(0)` 之后、`ToolCallStarted(0)` 之前立即收到 `ContextStatusUpdated(0)` 为 `Exact`、`used_tokens == 10_800` 且 `breakdown.tool_io_tokens > 0`、`breakdown.total() == 10_800`；第 1 步步前为 `ExactPlusDelta`，`ModelCompleted(1)` 之后立即收到 `ContextStatusUpdated(1)` 为 `Exact`、`used_tokens == 14_800` 且 `breakdown.total() == 14_800`，并与轮末 `get_session_detail` 口径严格一致。
2. **给定** 单步在步前触发第 3 层硬裁剪（`applied_hard_truncate == true`）、返回 `usage.input_tokens == 0`、返回 `StopReason::ContextWindowExceeded`、触发小窗微裁剪软上限收紧、处于已取消态，或非 `ToolUse` 终步（如 `MaxTokens`）包含未执行 `ToolUse`（将立即补齐错误 `ToolResult`）；
   **当** 执行 `handle_model_response` 或 `observe_step_usage`；
   **那么** 绝不补发伪 `Exact` 的步末 `ContextStatusUpdated`（`observe_step_usage` 返回 `None` 或运行时直接跳过）。
3. **给定** 会话存在前序压缩检查点（`latest_compaction`）或 `before_model` 钩子改写了 `system` / `tools`；
   **当** 单步模型成功返回权威用量；
   **那么** `observe_step_usage` 正确保留合成摘要锚点使 `breakdown.summary_tokens > 0`，并基于生效的 `system` / `tools` 估算六模块分布，严格守恒 `breakdown.total() == used_tokens` 且 `reasoning_tokens > output_tokens` 时饱和扣减不发生下溢。
4. **给定** 使用默认 `PassThroughContext` 或未覆写 `observe_step_usage` 的自定义 `Context` 实现；
   **当** 执行常规 ReAct 循环与自动压缩测试；
   **那么** `observe_step_usage` 默认返回 `None`，不新增额外 `Context::prepare` 调用，亦不改变既有 `AgentEvent` 事件序列。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `context-manager` 单测覆盖 `observe_step_usage` 的 `Exact` 扣减 `reasoning_tokens`、保留未配对 `ToolUse` 归类 `tool_io_tokens`、压缩摘要归类 `summary_tokens`、零 `input_tokens` / 小窗微裁剪收紧 / 非法窗口返回 `None` 及未知窗口标志透传 | `cargo test -p context-manager` |
| A2 | `agent-core` 集成测试覆盖步末精确推送事件顺序（`ModelCompleted` 后、`ToolCallStarted`/`StepFinished` 前）、硬裁剪/零用量/超窗/非 `ToolUse` 未配对工具/取消跳过、`before_model` 改写透传与 `PassThroughContext` 序列零回归 | `cargo test -p agent-core` |
| A3 | `agent-runtime` 编排集成测试覆盖真实 `ContextManagerPlugin` 多步工具流中逐步收到 `ChatStreamEvent::ContextStatusUpdated(Exact)`（含 6 模块分布）并与轮末 `get_session_detail` 精确一致 | `cargo test -p agent-runtime --test integration compaction_orchestration` |
| A4 | 完整门禁全绿（含 Rust 格式、clippy、全量单测与集成测试、IPC 契约零漂移、docs/arch/slop 守卫） | `python harness/bin/hx.py gate` |

## 设计要点
- **零破坏 SPI 扩展（ADR-0025 演进）**：在 `agent_core::Context` 上增设带默认返回 `None` 的同步方法 `observe_step_usage`，而非复用 `Context::prepare`：一方面避免破坏仅按送模次数计数/排队的 `Context` 实现，另一方面避免 `prepare` 内的 `sanitize_sequenced_history` 将刚产出、尚未配对 `ToolResult` 的 `Assistant[ToolUse]` 剔除导致锚点退化为 `Estimated`。
- **零大图克隆**：`AgentRuntime` 在 `before_model` 之后仅克隆轻量元数据（`model` / `system` / `tools` / `max_tokens`），历史沿用未水化的 `state.history`（仅含轻量 `ImageRef` 锚点，与 `estimate.rs` 中 `Image` 同口径按 `IMAGE_TOKEN_ESTIMATE` 估算），避免复制多模态 Base64 载荷。
- **与前端 T-127 直接闭环**：首轮第 0 步拿到模型响应后即发出首个 `Exact`，多步工具执行期间每步 `ModelCompleted` 立刻推进最新 `Exact` 与六模块估算分布，而步前 `ExactPlusDelta` 由 T-127 保活不闪烁，自动压缩与轮末 `getSessionDetail` 仍保持权威一致。

## 待澄清
- 无（已由人类确认直接按方案 A 落地实现）。
