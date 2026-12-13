---
status: doing
updated: 2026-12-13
task: T-126
---

# T-126 上下文六模块估算拆分、等比归一化与 IPC 契约

## 目标
让后端上下文遥测与 IPC 契约将总占用按六个互不重叠的业务模块（系统指令、工具定义、压缩摘要、对话文本、工具调用与输出、图片附件）输出等比归一化估算分布，使前端能在保留顶部模型精确总量的前提下直观展示各模块估算占比。

## 范围
- 做：
  - `crates/agent-core`：新增 `ContextTokenBreakdown { system_tokens, tools_tokens, summary_tokens, conversation_tokens, tool_io_tokens, media_tokens }` 及 `total() -> u64`；将 `ContextTelemetry` 原扁平三项（`system_tokens` / `tools_tokens` / `messages_tokens`）直接演进为 `breakdown: ContextTokenBreakdown`（遵循发布前不做兼容原则）。
  - `crates/context-manager`：
    - 在 `estimate.rs` 实现六模块确定性估算 `compute_estimated_breakdown(system, tools, messages, has_leading_summary)`，严格按消息与内容块归属：`system` -> `system_tokens`、`tools` -> `tools_tokens`、合成压缩摘要锚点（`seq.is_none()`）整条 -> `summary_tokens`、`Text` / `Thinking` / `RedactedThinking` -> `conversation_tokens`、`ToolUse` 与 `ToolResult` 文本及框架 -> `tool_io_tokens`、`Image` / `ImageRef` 与 `ToolResultContent::Image` -> `media_tokens`；消息头 `MESSAGE_OVERHEAD_TOKENS` 按消息纯类型归属，请求头 `REQUEST_OVERHEAD_TOKENS` 归入首个非零消息模块，不污染 0 值模块，且有消息时 6 项总和严格等于 `estimate_request_tokens`。
    - 在 `estimate.rs` 实现纯 `u128` 整数最大余额（Hamilton）等比归一化 `normalize_breakdown_to_total(raw, target_used)`，在 `Exact` / `ExactPlusDelta` 模式下将本地 6 模块权重映射到真实/混合总占用 `used_tokens`，严格守恒 `breakdown.total() == used_tokens`、保持 0 值项恒为 0、保持单调保序且无浮点误差与大数溢出。
    - 在 `prune/mod.rs` 与 `pipeline/waterline.rs` 贯通结构化 `has_leading_summary` 追踪（含第 3 层硬裁剪保留或丢弃首轮摘要锚点时的准确识别）。
  - `crates/runtime-dto` 与 `crates/agent-runtime`：新增并导出 `ContextTokenBreakdownDto`（`ts-rs` 导出名为 `ContextTokenBreakdown`），将 `ContextStatusDto` 原三项扁平字段替换为 `breakdown: ContextTokenBreakdownDto`。
  - 运行 `bun run ipc:sync` 同步 `src/types/ipc-chat.generated.ts`，更新 `src-tauri` 黄金契约、`src/test/fixtures/session-ipc-golden.json`、`src/test/ipc-golden-contract.test.ts` 与前端既有测试夹具（不改前端生产 UI 渲染逻辑）。
- 不做：
  - 不修改前端 `ContextStatusPopover` 或指标带的 UI 渲染逻辑（归后续独立上下文 UI PR，遵守“涉后端/IPC 与纯 UI 拆 PR”）。
  - 不修改 SQLite Schema、Trace 持久化结构或 `ContextUsageSource` 判定口径（保持 T-119 契约）。
  - 不接入任何外部 `count_tokens` 网络请求或第三方本地 tokenizer 依赖。

## 行为规格
1. **给定** 含有系统指令、工具定义、压缩摘要锚点（`latest_compaction`）、用户/助手文本与思考块、工具调用与图文混合工具结果、以及图片引用（`Image` / `ImageRef`）的会话上下文；
   **当** `context-manager` 计算离线估算分布（`Estimated`）；
   **那么** 6 个模块均大于 0 且各自精确归类（`ToolResult` 内文本归 `tool_io_tokens`、图片归 `media_tokens`），`breakdown.total() == used_tokens == estimate_request_tokens(...)`；不存在的模块（例如 `system: None`、无摘要、无工具、无图片）对应字段严格为 `0`。
2. **给定** 会话存在仅含单类消息块的内容（如纯图片消息或纯摘要锚点），且未传 `system` / `tools`；
   **当** 计算估算分布；
   **那么** `MESSAGE_OVERHEAD_TOKENS` 与 `REQUEST_OVERHEAD_TOKENS` 归入对应非零消息模块，不导致原本为 `0` 的 `conversation_tokens` 或其他空模块被污染为非零。
3. **给定** 处于 `Exact` 或 `ExactPlusDelta` 态，真实/混合总量 `used_tokens` 与本地原始估算总量 `raw.total()` 不一致（偏大或偏小，含极端大值 `u64` 边界及 `used_tokens == 0` / `raw.total() == 0` 边界）；
   **当** 执行 `normalize_breakdown_to_total(raw, used_tokens)`；
   **那么** 输出严格满足 `out.total() == used_tokens`，所有 `raw == 0` 的模块在 `out` 中仍严格为 `0`，任意 `raw_a > raw_b` 满足 `out_a >= out_b`（等权模块差值至多 1 token），且每项与精确比例值偏差严格小于 1 token。
4. **给定** 会话存在前序压缩检查点（合成摘要锚点位于首条消息）并在极端预算下触发第 3 层硬裁剪；
   **当** 硬裁剪丢弃首轮摘要锚点（或保留并截断唯一摘要轮）；
   **那么** 丢弃摘要后 `breakdown.summary_tokens == 0`，仅留摘要轮时 `breakdown.summary_tokens > 0`，且 `breakdown.total() == telemetry.used_tokens` 恒成立。
5. **给定** `ContextTelemetry` 转换为 `ContextStatusDto` 并序列化为 JSON；
   **当** 经 `bun run ipc:check`、Rust 黄金契约测试与前端 `ipc-golden-contract` 校验；
   **那么** `ContextStatusDto` 使用嵌套 `breakdown: { systemTokens, toolsTokens, summaryTokens, conversationTokens, toolIoTokens, mediaTokens }`（无旧扁平字段），双端类型与黄金夹具 100% 对齐。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core` `ContextTokenBreakdown` 与 `ContextTelemetry` 往返/默认反序列化及循环测试全绿 | `cargo test -p agent-core` |
| A2 | `context-manager` 六模块分类、零项不污染、最大余额归一化不变量与四层管线（含硬裁剪摘要保留/丢弃）单测全绿 | `cargo test -p context-manager` |
| A3 | `agent-runtime` 压缩与上下文编排集成测试断言 6 模块分布总和与关键模块非零全绿 | `cargo test -p agent-runtime --test integration compaction_orchestration` |
| A4 | IPC 类型零漂移、黄金契约双端对齐与完整门禁全绿 | `bun run ipc:check; cargo test -p zach-agent --test integration ipc_contract; python harness/bin/hx.py gate` |

## 设计要点
- **契约结构演进（ADR-0025 / T-119 演进）**：在 `agent-core::compaction` 独立定义 `ContextTokenBreakdown`（`Copy` + `#[serde(default)]`），在 `ContextTelemetry` 与 `ContextStatusDto` 上以 `breakdown` 字段聚合 6 个模块，把顶层权威水位字段（`used_tokens` / `window_tokens` / `usage_source`）与估算分项结构清晰隔离；移除旧私有 `context_manager::estimate::TokenBreakdown` 实现单一真相源。
- **结构化摘要识别**：沿用 `waterline.rs` 的 `SequencedMessage { seq: Option<u64>, message }`，合成摘要锚点是唯一 `seq: None` 的消息；`prune::apply_hard_truncate` 同步产出是否保留原首条消息的布尔值，杜绝靠文本前缀误判用户手打 `<conversation_summary>` 的风险。
- **纯整数最大余额归一化**：全部使用 `u128` 乘法与商余运算，避免 `f64` 在大整数下的精度损失或跨平台舍入差异；仅对 `raw_i > 0` 的候选模块分配余数 `+1`，从机制上杜绝 0 值模块被误标为 `1`。

## 待澄清
- 无（模块清单、0 值隐藏策略、等比归一化口径与未知窗口展示边界已由人类确认）。
