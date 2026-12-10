---
status: proposed
updated: 2026-12-10
---

# ADR-0025 独立上下文管理、四层管线与检查点滚动压缩契约

演进 [ADR-0007](0007-protocol-agnostic-ir-and-plugin-spi.md)、[ADR-0008](0008-sqlite-storage-schema-and-trace-redaction.md)、[ADR-0011](0011-sqlite-persistence-and-trace-timeline-contract.md)、[ADR-0021](0021-config-file-split-and-provider-presets.md)、[ADR-0023](0023-message-timestamps-and-session-rewind.md) 与 [ADR-0024](0024-headless-agent-runtime-and-turn-outcomes.md)。

## 背景

既有上下文能力仅实现于 `crates/context-budget/`（确定性裁剪与 UTF-8 截断），在进入 M2 插件化与长会话阶段前存在五处结构与体验缺口：

1. **硬编码耦合微内核外具体实现**：`crates/agent-runtime/src/runtime/turn_runner.rs:443-471` 直接调用 `context_budget::{resolve_model_context_window, effective_output_tokens}`，绕过 `Context` SPI；未知模型回落 `32_768`，缺少按模型覆写能力。
2. **SPI 缺少真实用量与压缩生命周期**：`agent_core::ContextInput` 仅传 `Vec<Message>`（无 `seq`）、无最近真实 `TokenUsage`、无前序检查点；`PreparedContext` 无用量遥测；`Context` 与 `Hook` 均无压缩扩展位。
3. **高水位直接静默丢弃历史**：现有算法在超预算时直接丢弃最旧轮次，缺少软保护、检查点式增量摘要、自动触发与上游 `ContextWindowExceeded` 应急恢复。
4. **超窗错误识别分散**：`provider-anthropic` 已映射 `model_context_window_exceeded`，但 `provider-common`、Anthropic SSE `event: error` 独立分支与 OpenAI 双适配器尚未统一识别超窗错误。
5. **人类已定稿的产品取舍（2026-12-10）**：该体系前置至 M2 之前落地；摘要复用当前会话激活模型（禁工具 `tools: []`、关闭推理参数、受 `CancelToken` 控制）；首版统一使用明文结构化滚动增量摘要以支持三协议随时切模型续聊与用户审查；手动触发提供 `/compact [保留重点]` 与指标带交互入口。

## 决策

### 1. 模型窗口元数据下沉与无头解耦

- **下沉至 `crates/agent-core/`**：将 `DEFAULT_CONTEXT_WINDOW_TOKENS`（`32_768`）、规范化模型族窗口表、`ContextBudgetConfig`、`compute_input_budget`、`effective_output_tokens` 及优先级解析 `resolve_effective_context_window(protocol, model, custom_override)` 迁入 `agent-core` 零新增依赖纯模块。优先级：`providers.json` 按模型显式覆写 > 静态族表 > `32_768`。
- **演进 `crates/context-budget/` 为 `crates/context-manager/`**：`ContextBudgetPlugin` 演进为 `ContextManagerPlugin`；`turn_runner.rs` 仅调用 `agent-core` 元数据函数与 `Arc<dyn Context>` SPI，不再直接引用具体上下文插件函数。
- **配置扩展**：
  - `providers.json`（`ProviderProfileConfig`）新增 `modelContextWindows: BTreeMap<String, u64>`（键经 `validate_model` 校验，值限定 `1_024..=10_000_000`）。
  - `settings.json`（`AppSettingsConfig`）新增 `autoCompactEnabled: bool`（默认 `true`）与 `autoCompactThresholdPercent: u8`（默认 `85`，遵循“仅可提前”规则校验范围 `50..=85`，加载期越界静默回落 `85`，写盘期越界拒绝并返回 `INVALID_INPUT`）。

### 2. `agent-core` SPI、IR、Hook 与运行时闭环

- **IR 新增与扩展（`crates/agent-core/src/ir.rs`）**：
  - `CompactionTriggerKind { Auto, Manual, OverflowRecovery }`（`snake_case`）。
  - `CompactionDetails { trigger_kind, model: Option<String>, tokens_before: u64, tokens_after: u64, usage: Option<TokenUsage>, read_files: Vec<String>, modified_files: Vec<String>, focus_prompt: Option<String> }`。
  - `CompactionRecord { id, session_id, anchor_turn_seq, source_max_seq, first_kept_seq, summary_text, details: CompactionDetails, created_at_ms }`：
    - **冻结语义与不变量**：`source_max_seq` 严格等于被摘要区间的最大 `messages.seq`；`anchor_turn_seq` 严格等于被摘要区间末轮的 `turn_seq`（即满足 `seq <= source_max_seq` 的最大 `Role::User` 消息序号）；`first_kept_seq` 为保留原文的起始 `messages.seq`。三者必须满足 **`anchor_turn_seq <= source_max_seq < first_kept_seq`** 且 `summary_text` 非空白。
  - `TraceEntry` 新增 3 个可选/默认字段以支撑跨轮真实用量精确恢复与防低估：`context_through_seq: Option<u64>`（本步已落盘助手消息的 `seq`，未落盘助手消息或中止步为 `None`）、`context_hard_truncated: bool`（默认 `false`，记录本步是否触发第 3 层硬裁剪）与 `context_compaction_id: Option<String>`（记录本步执行时所基于的 `latest_compaction.id`，防时钟抖动或同毫秒手动压缩后误复用压缩前 `input_tokens`）。
- **Context SPI 与 `TurnRequest` 演进（`spi.rs`、`runtime/mod.rs`）**：
  - `ContextUsageSource { ExactPlusDelta, Estimated }`、`LastStepUsage { through_seq: u64, input_tokens: u64, output_tokens: u64 }`（有效性门槛：`input_tokens > 0`，过滤 `includeUsage: false` 等网关的零用量占位）。
  - `ContextInput` 升级为携带 `session_id`、`protocol`、`model`、`system`、`history: Vec<StoredMessage>`、`tools`、`latest_compaction: Option<CompactionRecord>`、`last_usage: Option<LastStepUsage>`、`max_context_tokens: Option<u64>`、`max_output_tokens: Option<u64>`、`auto_compact_enabled: Option<bool>`、`auto_compact_threshold_percent: Option<u8>`。
    - **显式默认语义**：SPI 层 `auto_compact_enabled: None` 等同于 `false`（保护未显式开启压缩的纯内核/Layer-3 集成测试）；`auto_compact_threshold_percent: None` 等同于 `DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT`（`85`），并钳位至 `50..=85`。
  - `TurnRequest`（`runtime/mod.rs`）新增 3 个默认 `None` 字段：`auto_compact_enabled: Option<bool>`、`auto_compact_threshold_percent: Option<u8>`、`initial_last_usage: Option<LastStepUsage>`。
  - `ContextTelemetry { used_tokens, system_tokens, tools_tokens, messages_tokens, window_tokens, input_budget_tokens, auto_compact_threshold_tokens, usage_source, compaction_recommended, applied_micro_prune, applied_hard_truncate }` 随 `PreparedContext.telemetry` 返回（其中 `system_tokens`、`tools_tokens`、`messages_tokens` 均带 `#[serde(default)]`，供前端分项上下文进度条与 Popover 消费且保证三者之和对齐 `used_tokens`）。
  - `CompactionRequest { session_id, protocol, model, system: Option<String>, history: Vec<StoredMessage>, tools: Vec<ToolDefinition>, latest_compaction: Option<CompactionRecord>, max_context_tokens: Option<u64>, max_output_tokens: Option<u64>, trigger_kind: CompactionTriggerKind, focus_prompt: Option<String>, extra_instructions: Option<String> }`。
  - `Context::compact` 显式绑定共享生命周期 `'a`，确保实现体跨 `.await` 借用 `provider` 合法编译：
    ```rust
    fn compact<'a>(
        &'a self,
        req: CompactionRequest,
        provider: &'a dyn ModelProvider,
        cancel: CancelToken,
    ) -> BoxFuture<'a, Result<Option<CompactionRecord>, CoreError>>
    ```
    默认返回 `Err(CoreError::Context { .. })`；返回 `Ok(None)` 仅表示当前历史无安全可切分的压缩区间。
- **M2 Hook 与内核事件**：
  - `CompactionHookContext { session_id, protocol, model, trigger_kind, history_len: usize, latest_compaction: Option<CompactionRecord>, focus_prompt: Option<String>, extra_instructions: Option<String> }`；`CompactionHookDecision { Continue, Skip { reason: String }, Override { record: CompactionRecord } }`（`Skip` 在调用 `Context::compact` 前直接短路；`Override` 校验 `CompactionRecord` 不变量后再落库）。
  - `Hook` 新增默认放行方法：`before_compact<'a>(&'a self, ctx: &'a mut CompactionHookContext) -> BoxFuture<'a, Result<CompactionHookDecision, CoreError>>` 与 `after_compact<'a>(&'a self, record: &'a CompactionRecord) -> BoxFuture<'a, ()>`。
  - `AgentEvent` 新增 4 变体：`ContextStatusUpdated { session_id, step_index, telemetry }`、`ContextCompactionStarted { session_id, trigger_kind }`、`ContextCompacted { session_id, record }`、`ContextCompactionFailed { session_id, trigger_kind, error }`。
- **Storage SPI**：新增 `append_compaction<'a>(&'a self, record: &'a CompactionRecord)` 与 `load_compactions<'a>(&'a self, session_id: &'a str)`（按 `first_kept_seq ASC, created_at_ms ASC, id ASC` 返回）。
- **超窗识别、步号状态机与取消/熔断闭环**：
  - `provider-common/src/error.rs` 抽出公共超窗分类函数，统一识别 HTTP 400/413/422、OpenAI SSE error（`wire.rs`）与 Anthropic SSE `event: error`（`provider-anthropic/src/sse.rs`）中的超窗模式并归一化 `code = Some("context_length_exceeded")`（`retryable: false`）；`provider-openai-responses` 与 `provider-openai-chat` 同步映射对应流终态至 `StopReason::ContextWindowExceeded`；`CoreError::is_context_window_exceeded` 在微内核提供统一判定。
  - `AgentRuntime::execute_turn` 改用单调递增 `step_index`（不再用固定 `for step_index in 0..limit`，正常完结步计数受 `max_steps` 约束）：
    1. **步前自动压缩**：若 `telemetry.compaction_recommended` 且本轮连续失败 `< 2` 次，执行 `Auto` 压缩并重置 `last_usage = None` 后重跑 `prepare`；若压缩返回 `CoreError::Cancelled` 或 `cancel.is_cancelled()`，**立即中止整轮并返回 `RunOutcome::Cancelled`**，绝不吞掉取消或回落第 3 层；其余压缩错误累计连续失败计数并发出 `ContextCompactionFailed`，由第 3 层硬裁剪兜底继续请求。
    2. **超窗应急恢复（每步尝试限 1 次、整轮连续失败限 2 次熔断）**：
       - 若 `provider.stream` 在发出任何 `BlockStart`/`BlockDelta` 或 `ModelCompleted` 之前返回 `err.is_context_window_exceeded()`（无残余流输出、未累加 `total_usage`）：执行 `OverflowRecovery` 压缩后在**同一 `step_index`** 重新 `prepare` 并重发请求（不重发 `StepStarted`）。
       - 若流正常结束但返回 `StopReason::ContextWindowExceeded`（已发出流事件与 `ModelCompleted`）：**不持久化残缺助手消息**，以 `status: Completed`、`stop_reason: Some(ContextWindowExceeded)`、`context_through_seq: None` 落盘本步 `TraceEntry` 并发出 `StepFinished(step_index)`，随后执行 `OverflowRecovery` 压缩并推进至**新 `step_index + 1`** 发起重试（避免 `step-reducer.ts` 同 key 拼接残余文本）。配套历史对齐规则：`session_projection.rs::align_steps` 遇到 `trace.stop_reason == Some(StopReason::ContextWindowExceeded) && trace.context_through_seq.is_none()` 时**不得消费 `assistants[cursor]`**（`paired = None`），防止未写消息的超窗步抢占 `step_index + 1` 的恢复答复，确保实时与 SQLite 投影严格同构；仅当终步确实持久化了消息（`context_through_seq.is_some()`）或非超窗步时才按既有游标规则配对。
       - 若流在已发出 `BlockStart`/`BlockDelta` 后因中途 SSE 报错失败：不做步内重放，直接走常规中止收口。
       - 任何 `OverflowRecovery` 遇到 `CoreError::Cancelled` 均立即终止轮次返回 `Cancelled`。
    3. **真实用量更新纪律**：仅当本步正常完成、已落盘助手消息（取得 `through_seq`）、`!telemetry.applied_hard_truncate` 且 `response.usage.input_tokens > 0` 时，更新 `last_usage = Some(LastStepUsage { through_seq, input_tokens, output_tokens })`；若触发硬裁剪、零用量或压缩成功，均将 `last_usage` 置为 `None`。

### 3. 四层递进式上下文管理管线（`crates/context-manager`）

- **第 0 层（混合水位）**：从 `latest_compaction.first_kept_seq` 加载保留历史；当存在 `last_usage`（要求 `input_tokens > 0` 且 `through_seq >= latest_compaction.first_kept_seq`）时，以 `last_usage.input_tokens + last_usage.output_tokens` 为锚点，仅对 `seq > last_usage.through_seq` 新增消息增量估算（`ExactPlusDelta`）；否则对 `[合成摘要锚点] + 保留区 + system + tools` 全量估算（`Estimated`）。阈值 `auto_compact_threshold_tokens = min(input_budget * threshold_percent / 100, window - output_reserve - compact_buffer).max(1)`。
- **第 1 层（低水位零前缀扰动 + 超大 `ToolResult` 软保护）**：未触发压缩时不删改既有早期轮次以保 Anthropic 顶层自动缓存与 OpenAI 前缀缓存；对单块超过软上限（默认 `32 KiB` / `12_000` tokens，按 `input_budget / 3` 封顶）的 `ToolResult` 文本执行确定性头尾截断并附原尺寸/截断提示（SQLite 与 Trace 保留完整原文）。
- **第 2 层（检查点式滚动增量结构化摘要）**：
  - 安全切点：尾部默认保留 `keep_recent_tokens = min(20_000, window * 15%)`（`Manual` 模式在会话 `>= 2` 轮且较短时至少保留最新 1 轮）；优先落在 `Role::User` 边界，单轮超大时允许切在单轮内原子工具组边界；严禁拆散 `Assistant[ToolUse]` 与配对 `ToolResult`。
  - 确定性文件清单：纯 Rust 扫描待压缩区内置工具调用（`file_read` / `file_list` -> `read_files`，`file_write` / `file_edit` -> `modified_files`），与前序 `CompactionRecord` 合并去重并将已改文件从只读列表移除。
  - 摘要调用与组装：存在前序记录时合并 `previous_summary` 增量更新 5 段结构化明文摘要（当前目标与约束、已完成进展与关键决策、涉及文件与变更、未解决问题与下一步、用户指定保留重点）；固定 `tools: []`、`reasoning: None`、限幅输出与预截断防摘要自身超窗；送模时以单条合成 `Role::User`（`<conversation_summary>` + 文件清单）作为首条消息，紧接 `seq >= first_kept_seq` 原文。
- **第 3 层（确定性兜底）**：保留原 `sanitize_history`、旧轮/旧原子组丢弃与 UTF-8 水平衡截断算法，触发时置 `telemetry.applied_hard_truncate = true`。

### 4. SQLite Schema v7 与会话回退原子一致性

- `CURRENT_SCHEMA_VERSION` 由 `6` 升至 `7`（发布前不做旧库迁移，拒绝非 0 且非 7 版本）：
  - `traces` 表新增 `context_through_seq INTEGER NULL`、`context_hard_truncated INTEGER NOT NULL DEFAULT 0` 与 `context_compaction_id TEXT NULL`（用于跨轮及 `get_session_detail` 准确恢复或拒绝 `last_usage`：仅当最新已完成 Trace 满足同模型、`!context_hard_truncated`、`input_tokens > 0`、`context_through_seq.is_some()` 且 `context_compaction_id == latest_compaction.map(|c| c.id)` 时方恢复 `ExactPlusDelta`）。
  - 新增 `session_compactions` 表与索引：

```sql
CREATE TABLE session_compactions (
    id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    anchor_turn_seq INTEGER NOT NULL,
    source_max_seq INTEGER NOT NULL,
    first_kept_seq INTEGER NOT NULL,
    summary_text TEXT NOT NULL,
    details_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);
CREATE INDEX idx_session_compactions_session_order
    ON session_compactions (session_id, first_kept_seq ASC, created_at_ms ASC, id ASC);
```

- `append_compaction` 校验 `id`/`session_id`/`summary_text` 非空白及 `anchor_turn_seq <= source_max_seq < first_kept_seq`，落盘前经 `security_redact::redact_text` 脱敏 `summary_text` 与 `focus_prompt`，并推进 `sessions.updated_at_ms = MAX(updated_at_ms, created_at_ms)`。
- `rewind_session_to(session_id, from_seq, from_turn_seq)` 在同一 `BEGIN IMMEDIATE` 事务中追加 `DELETE FROM session_compactions WHERE session_id = ?1 AND (source_max_seq >= ?2 OR first_kept_seq > ?2 OR anchor_turn_seq >= ?3)`，确保仅回退未压缩尾部时保留早期有效检查点，回退触及已压缩区或越界锚点时完整撤销；同时将剩余 `session_compactions.created_at_ms` 纳入 `sessions.updated_at_ms` 的 `COALESCE` 重算（`InMemoryStorage` 保持同语义）。

### 5. 无头运行时、独占槽位与双端 IPC 契约

- **独占槽位**：`RunRegistry` 新增 `SessionSlot::Compacting { cancel: CancelSource, compaction_id: String }` 与 `CompactSlotGuard`，与 `Running` / `Deleting` / `UpdatingWorkspace` / `Rewinding` 严格互斥（冲突一律返回 `RUN_ALREADY_ACTIVE`）；`cancel_run` 可取消 `Compacting` 槽位。
- **IPC 命令（25 -> 27 项）与 DTO 冻结形状**：
  - 新增 `compact_session(CompactSessionInput { sessionId, focus? }) -> CompactSessionResultDto { status: CompactSessionOutcomeDto, detail: SessionDetailDto, compaction?: SessionCompactionDto }`（`CompactSessionOutcomeDto = "compacted" | "skipped" | "cancelled"`）。
  - 新增 `set_compaction_settings(SetCompactionSettingsInput { autoCompactEnabled, autoCompactThresholdPercent }) -> RuntimeStatusDto`。
  - `SessionCompactionDto`：`{ id, sessionId, anchorTurnSeq, sourceMaxSeq, firstKeptSeq, summaryText, triggerKind: CompactionTriggerKindDto, model?, tokensBefore, tokensAfter, usage?: TokenUsageDto, readFiles: string[], modifiedFiles: string[], focusPrompt?, createdAtMs }`。
  - `ContextStatusDto`：`{ usedTokens, systemTokens, toolsTokens, messagesTokens, windowTokens, inputBudgetTokens, autoCompactThresholdTokens, usageSource: ContextUsageSourceDto, compactionRecommended, appliedMicroPrune, appliedHardTruncate }`。
  - `SessionDetailDto` 增 `compactions: SessionCompactionDto[]`（默认空数组）与 `contextStatus?: ContextStatusDto`；`RuntimeStatusDto` 增 `autoCompactEnabled`、`autoCompactThresholdPercent`；`ProviderProfileDto` / `SaveProviderProfileInput` 增 `modelContextWindows: Record<string, number>`。
  - `ChatStreamEvent` 新增 4 变体（均带 `type` 判别标签）：`context_status_updated { stepIndex, status: ContextStatusDto }`、`context_compaction_started { triggerKind: CompactionTriggerKindDto }`、`context_compacted { compaction: SessionCompactionDto }`、`context_compaction_failed { triggerKind: CompactionTriggerKindDto, error: string }`（`error` 经 `security-redact` 脱敏）。

## 备选方案与放弃原因

- **备选 A：主用 OpenAI `/responses/compact` 加密压缩项**。绑定单一厂商协议，跨 Anthropic / OpenAI / DeepSeek 切模型或展开审查即失效；明文结构化滚动摘要天然跨协议通用且可审计。
- **备选 B：破坏性删除或覆写 `messages` 表历史**。会破坏 `rewind_session_to`（[ADR-0023](0023-message-timestamps-and-session-rewind.md)）与完整历史回看；追加式 `session_compactions` 保证历史无损且回退严格可逆。
- **备选 C：将摘要与管线合入 `agent-core` 或 `agent-runtime`**。违背 [overview.md](../overview.md) 微内核双轨插件定位；演进独立 `crates/context-manager` 保持零运行时/网络/存储依赖并通过 `Context` SPI 注入。

## 后果（好的和坏的）

- **好的**：低水位前缀零扰动保提示缓存；超长会话按检查点平滑续聊并支持跨协议切模型；`turn_runner.rs` 消除具体上下文 crate 硬编码；`Hook::before_compact / after_compact` 为 M2 TS 插件预留标准生命周期位；回退与压缩检查点原子同源。
- **坏的**：演进 `Storage`/`Context`/`Hook`/`AgentEvent`/`TraceEntry` 需同步更新全仓 `impl Storage`（12 处）、`impl Context`（7 处）与穷举匹配；SQLite 升至 v7 需删旧库重建（发布前可接受）；IPC 命令与双端枚举增加需同步更新权限与黄金夹具。

## 如何机械地守住这个决策

- **依赖与解耦守卫**：`agent-core/tests/{manifest,layering}.rs` 保持零运行时/IO 闭包；`src-tauri/tests/workspace_layering/dep_closures.rs` 将 `context-manager` 纳入必检列表并锁死其传递闭包禁含 `tokio*`/`reqwest`/`rusqlite`/`storage-sqlite`/`tauri*`/`keyring`/`agent-runtime`，同步将 `FORBIDDEN_PROVIDER_COMMON_DEPS` 切换为 `"context-manager"`，并断言 `crates/agent-runtime/src/runtime/turn_runner.rs` 不直接引用 `context_manager::` / `context_budget::`。
- **Schema v7 与 Trait 契约**：`storage-sqlite` 锁死 `CURRENT_SCHEMA_VERSION == 7`、拒绝 v6 库、校验 `anchor_turn_seq <= source_max_seq < first_kept_seq`、脱敏、`traces` 新列与 `rewind_session_to` 五表同事务截断；Rust 编译器强制全仓 Trait 实现与匹配同步。
- **双端 IPC 与最小权限**：`src-tauri/tests/{config_contract.rs,ipc_contract/acl.rs}` 与 `src/test/ipc-golden-contract.test.ts`（`G-09`）双向锁死 27 个命令、`capabilities/default.json`、新增 DTO 枚举与黄金 JSON 100% 一致。
