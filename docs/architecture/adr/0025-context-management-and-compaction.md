---
status: proposed
updated: 2026-12-10
---

# ADR-0025 独立上下文管理、四层管线与检查点滚动压缩契约

演进 [ADR-0007](0007-protocol-agnostic-ir-and-plugin-spi.md)、[ADR-0008](0008-sqlite-storage-schema-and-trace-redaction.md)、[ADR-0011](0011-sqlite-persistence-and-trace-timeline-contract.md)、[ADR-0021](0021-config-file-split-and-provider-presets.md)、[ADR-0023](0023-message-timestamps-and-session-rewind.md) 与 [ADR-0024](0024-headless-agent-runtime-and-turn-outcomes.md)。

## 背景

既有上下文能力仅实现于 `crates/context-budget/`（确定性裁剪与 UTF-8 截断），在进入 M2 插件化与长会话阶段前存在五处结构与体验缺口：

1. **硬编码耦合微内核外具体实现**：`crates/agent-runtime/src/runtime/turn_runner.rs:443-471` 直接调用 `context_budget::{resolve_model_context_window, effective_output_tokens}`，绕过 `Context` SPI；同时未知模型回落 `32_768`，缺少按模型覆写能力。
2. **SPI 缺少真实用量与压缩生命周期**：`agent_core::ContextInput` 仅传 `Vec<Message>`（无 `seq`）、无最近真实 `TokenUsage`、无前序检查点；`PreparedContext` 无用量可观测遥测；`Context` 与 `Hook` 均无压缩扩展位。
3. **高水位直接静默丢弃历史**：现有算法在超预算时直接丢弃最旧轮次，缺少软保护、检查点式增量摘要、自动触发与上游 `ContextWindowExceeded` 应急恢复。
4. **超窗错误识别分散**：`provider-anthropic` 已映射 `model_context_window_exceeded`，但 `provider-common` 与 OpenAI 双适配器尚未统一识别超窗 HTTP/SSE 错误。
5. **人类已定稿的产品取舍（2026-12-10）**：该体系前置至 M2 之前落地；摘要复用当前会话激活模型（禁工具 `tools: []`、关闭推理参数、受 `CancelToken` 控制）；首版统一使用明文结构化滚动增量摘要以支持三协议随时切模型续聊与用户审查；手动触发提供 `/compact [保留重点]` 与指标带交互入口。

## 决策

### 1. 模型窗口元数据下沉与无头解耦

- **下沉至 `crates/agent-core/`**：将 `DEFAULT_CONTEXT_WINDOW_TOKENS`（`32_768`）、规范化模型族窗口表、预算公式（`compute_input_budget` / `effective_output_tokens`）及优先级解析 `resolve_effective_context_window(protocol, model, custom_override)` 迁入 `agent-core` 零新增依赖纯模块。优先级：`providers.json` 按模型显式覆写 > 静态族表 > `32_768`。
- **演进 `crates/context-budget/` 为 `crates/context-manager/`**：保留 `ContextBudgetPlugin` -> `ContextManagerPlugin` 演进路径；`turn_runner.rs` 仅调用 `agent-core` 元数据函数与 `Arc<dyn Context>` SPI，不再直接引用具体上下文插件函数。
- **配置扩展**：
  - `providers.json`（`ProviderProfileConfig`）新增 `modelContextWindows: BTreeMap<String, u64>`（键经 `validate_model` 校验，值限定 `1_024..=10_000_000`）。
  - `settings.json`（`AppSettingsConfig`）新增 `autoCompactEnabled: bool`（默认 `true`）与 `autoCompactThresholdPercent: u8`（默认 `85`，遵循“仅可提前”规则校验范围 `50..=85`，加载期越界静默回落 `85`，写盘期越界拒绝并返回 `INVALID_INPUT`）。

### 2. `agent-core` SPI、IR、Hook 与运行时闭环

- **IR 新增（`crates/agent-core/src/ir.rs`）**：
  - `CompactionTriggerKind { Auto, Manual, OverflowRecovery }`（`snake_case`）。
  - `CompactionDetails { trigger_kind, model: Option<String>, tokens_before: u64, tokens_after: u64, usage: Option<TokenUsage>, read_files: Vec<String>, modified_files: Vec<String>, focus_prompt: Option<String> }`。
  - `CompactionRecord { id, session_id, anchor_turn_seq, source_max_seq, first_kept_seq, summary_text, details: CompactionDetails, created_at_ms }`，不变量：`first_kept_seq <= source_max_seq + 1` 且 `summary_text` 非空白。
- **Context SPI 演进（`crates/agent-core/src/spi.rs`）**：
  - `ContextUsageSource { ExactPlusDelta, Estimated }`、`LastStepUsage { through_seq: u64, input_tokens: u64, output_tokens: u64 }`。
  - `ContextInput` 升级为携带 `protocol`、`model`、`history: Vec<StoredMessage>`、`latest_compaction: Option<CompactionRecord>`、`last_usage: Option<LastStepUsage>`、`auto_compact_enabled: Option<bool>`、`auto_compact_threshold_percent: Option<u8>`。
  - `ContextTelemetry { used_tokens, window_tokens, input_budget_tokens, auto_compact_threshold_tokens, usage_source, compaction_recommended, applied_micro_prune, applied_hard_truncate }` 随 `PreparedContext.telemetry` 返回。
  - `Context::compact(&self, req: CompactionRequest, provider: &dyn ModelProvider, cancel: CancelToken) -> BoxFuture<'_, Result<Option<CompactionRecord>, CoreError>>`，提供默认返回 `Err(CoreError::Context { .. })` 的实现；返回 `Ok(None)` 表示无可安全切分的压缩区间或被 Hook 跳过。
- **M2 Hook 与内核事件**：
  - `Hook` 新增默认放行方法：`before_compact(&self, ctx: &mut CompactionHookContext) -> BoxFuture<Result<CompactionHookDecision, CoreError>>`（`Continue` / `Skip { reason }` / `Override { record }`）与 `after_compact(&self, record: &CompactionRecord) -> BoxFuture<()>`。
  - `AgentEvent` 新增 4 变体：`ContextStatusUpdated { session_id, step_index, telemetry }`、`ContextCompactionStarted { session_id, trigger_kind }`、`ContextCompacted { session_id, record }`、`ContextCompactionFailed { session_id, trigger_kind, error }`。
- **Storage SPI**：新增 `append_compaction(&self, record: &CompactionRecord)` 与 `load_compactions(&self, session_id: &str)`（按 `first_kept_seq ASC, created_at_ms ASC, id ASC` 排序）。
- **超窗识别与单步熔断闭环**：
  - `provider-common` 统一识别上游超窗错误（HTTP 400/413/422 及 SSE 错误中的 `context_length_exceeded`、`model_context_window_exceeded`、`"prompt is too long"`、`"exceeds the context window"`、`"maximum context length"` 等）并归一化 `code = Some("context_length_exceeded")`；`provider-openai-responses` 与 `provider-openai-chat` 同步映射对应流终态至 `StopReason::ContextWindowExceeded`；`CoreError::is_context_window_exceeded` 在微内核提供统一判定。
  - `AgentRuntime` 执行循环：步前若 `telemetry.compaction_recommended` 且本轮连续失败 `< 2` 次，执行 `Auto` 压缩；若上游返回超窗错误或 `StopReason::ContextWindowExceeded`，每步最多执行 `1` 次 `OverflowRecovery` 压缩并重放当前 `step_index`；任意压缩成功后立即重置 `last_usage = None`；整轮连续压缩失败上限 `2` 次即熔断，自动压缩失败时交由第 3 层硬裁剪托底并透出事件。

### 3. 四层递进式上下文管理管线（`crates/context-manager`）

- **第 0 层（混合水位）**：从 `latest_compaction.first_kept_seq` 加载保留历史；若存在有效 `last_usage` 且前序步未发生 `applied_hard_truncate` 与压缩重置，则以 `last_usage.input_tokens + last_usage.output_tokens` 为锚点，仅对 `seq > last_usage.through_seq` 的新增消息增量估算（`ExactPlusDelta`）；否则对 `[合成摘要锚点] + 保留区 + system + tools` 全量估算（`Estimated`）。阈值 `auto_compact_threshold_tokens = min(input_budget * threshold_percent / 100, window - output_reserve - compact_buffer).max(1)`。
- **第 1 层（低水位零前缀扰动 + 超大 `ToolResult` 软保护）**：未触发压缩时不删改既有早期轮次以保 Anthropic 顶层自动缓存与 OpenAI 前缀缓存；对单块超过软上限（默认 `32 KiB` / `12_000` tokens，按 `input_budget / 3` 封顶）的 `ToolResult` 文本执行确定性头尾截断并附原尺寸/截断提示（SQLite 与 Trace 保留完整原文）。
- **第 2 层（检查点式滚动增量结构化摘要）**：
  - 安全切点：尾部默认保留 `keep_recent_tokens = min(20_000, window * 15%)`（`Manual` 模式在会话较短但 `>= 2` 轮时保留至少最新 1 轮）；优先落在 `Role::User` 边界，单轮超大时允许切在单轮内原子工具组边界；严禁拆散 `Assistant[ToolUse]` 与配对 `ToolResult`。
  - 确定性文件清单：纯 Rust 扫描待压缩区内置工具调用（`file_read` / `file_list` -> `read_files`，`file_write` / `file_edit` -> `modified_files`），与前序 `CompactionRecord` 合并去重并将已改文件从只读列表升格移除。
  - 摘要调用与组装：若存在前序记录，输入 `previous_summary` 与新增待压缩段生成结构化 5 段增量摘要（当前目标与约束、已完成进展与关键决策、涉及文件与变更、未解决问题与下一步、用户指定保留重点）；调用参数固定 `tools: []`、`reasoning: None`、预算受限以防摘要请求自身超窗；送模时以单条合成 `Role::User`（`<conversation_summary>` + 文件清单）作为首条消息，紧接 `seq >= first_kept_seq` 原文。
- **第 3 层（确定性兜底）**：保留原 `sanitize_history`、旧轮/旧原子组丢弃与 UTF-8 水平衡截断算法，触发时设置 `telemetry.applied_hard_truncate = true`。

### 4. SQLite Schema v7 与会话回退原子一致性

- `CURRENT_SCHEMA_VERSION` 由 `6` 升至 `7`（发布前不做旧库迁移，拒绝非 0 且非 7 版本）。新增 `session_compactions` 表与索引：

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

- `append_compaction` 落盘前经 `security_redact::redact_text` 脱敏 `summary_text` 与 `focus_prompt`，并推进 `sessions.updated_at_ms = MAX(updated_at_ms, created_at_ms)`。
- `rewind_session_to(session_id, from_seq, from_turn_seq)` 在同一 `BEGIN IMMEDIATE` 事务中追加 `DELETE FROM session_compactions WHERE session_id = ?1 AND (source_max_seq >= ?2 OR anchor_turn_seq >= ?3)`，并将剩余 `session_compactions.created_at_ms` 纳入 `sessions.updated_at_ms` 的 `COALESCE` 重算（`InMemoryStorage` 保持同语义）。

### 5. 无头运行时、独占槽位与 IPC 契约

- **独占槽位**：`RunRegistry` 新增 `SessionSlot::Compacting { cancel: CancelSource, compaction_id: String }` 与 `CompactSlotGuard`，与 `Running` / `Deleting` / `UpdatingWorkspace` / `Rewinding` 严格互斥（冲突一律返回 `RUN_ALREADY_ACTIVE`）；`cancel_run` 可取消 `Compacting` 槽位。
- **IPC 命令与 DTO（增至 27 项）**：
  - 新增 `compact_session(CompactSessionInput { sessionId, focus? }) -> CompactSessionResultDto { status: CompactSessionOutcomeDto, detail: SessionDetailDto, compaction?: SessionCompactionDto }`（其中 `CompactSessionOutcomeDto = "compacted" | "skipped" | "cancelled"`）。
  - 新增 `set_compaction_settings(SetCompactionSettingsInput { autoCompactEnabled, autoCompactThresholdPercent }) -> RuntimeStatusDto`。
  - `SessionDetailDto` 增可选 `compactions: Vec<SessionCompactionDto>` 与 `contextStatus?: ContextStatusDto`（复用 `Context::prepare` 计算当前占用、窗口与阈值）；`RuntimeStatusDto` 增 `autoCompactEnabled`、`autoCompactThresholdPercent`；`ProviderProfileDto` / `SaveProviderProfileInput` 增 `modelContextWindows`。
  - `ChatStreamEvent` 投影 `context_status_updated`、`context_compaction_started`、`context_compacted`、`context_compaction_failed`（错误文本经 `security-redact` 脱敏）。

## 备选方案与放弃原因

- **备选 A：主用 OpenAI `/responses/compact` 加密压缩项**。OpenAI 加密压缩项绑定单一协议，用户在 Anthropic / OpenAI / DeepSeek 间切换或展开审查摘要时即失效；明文结构化滚动摘要天然跨协议通用且可审查、可回溯。
- **备选 B：破坏性删除或覆写 `messages` 表历史**。会破坏 `rewind_session_to`（[ADR-0023](0023-message-timestamps-and-session-rewind.md)）与完整会话历史回看；只追加 `session_compactions` 检查点可保证历史无损且回退事务严格可逆。
- **备选 C：将摘要与窗口逻辑合入 `agent-core` 或 `agent-runtime`**。违背 [overview.md](../overview.md) 微内核双轨插件定位；演进独立 `crates/context-manager` 保持“零运行时/网络/存储依赖”，并通过 `Context` SPI 接入。

## 后果（好的和坏的）

- **好的**：正常水位前缀零扰动吃满提示缓存；超长会话按检查点平滑续聊并支持跨协议切换；`turn_runner.rs` 消除对具体上下文 crate 硬编码；`Hook::before_compact / after_compact` 为 M2 TS 插件预留完整生命周期接口；回退与压缩检查点原子同源。
- **坏的**：`Storage` / `Context` / `Hook` / `AgentEvent` 契约演进需同步更新全仓 `impl Storage`（12 处）、`impl Context`（7 处）与 `AgentEvent` 穷举匹配；SQLite 升级至 v7 需删除旧本地库重建（首个正式版本前可接受）；IPC 命令与双端枚举增加需同步更新权限与黄金夹具。

## 如何机械地守住这个决策

- **依赖与解耦守卫**：`agent-core/tests/{manifest,layering}.rs` 与 `context-manager/src/tests.rs` 锁死零 `tokio`/`reqwest`/`rusqlite`/`tauri`；`src-tauri/tests/workspace_layering.rs` 将禁止列表从 `context-budget` 切换为 `context-manager`，并断言 `crates/agent-runtime/src/runtime/turn_runner.rs` 不直接引用 `context_manager::` / `context_budget::`。
- **Schema v7 与全仓 Trait 契约**：`storage-sqlite` 锁死 `CURRENT_SCHEMA_VERSION == 7`、拒绝 v6 库、校验脱敏与 `rewind_session_to` 五表同事务截断；Rust 编译器强制全仓 `Storage` / `Context` 实现与 `AgentEvent` 匹配同步更新。
- **双端 IPC 与最小权限**：`src-tauri/tests/config_contract.rs`、`ipc_contract/acl.rs` 与 `src/test/ipc-golden-contract.test.ts`（`G-09`）双向锁死 27 个命令、`capabilities/default.json` 最小权限、`CompactionTriggerKindDto`/`ContextUsageSourceDto`/`CompactSessionOutcomeDto` 与黄金 JSON 样本 100% 一致。
