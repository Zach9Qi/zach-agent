---
status: accepted
updated: 2026-12-15
---

# ADR-0034：执行韧性、可恢复回合与统一 RunControl 架构

## 背景

本 ADR 基于既有流式架构、持久化与无头运行时拆分演进（演进 0007、0008、0010、0011、0017、0018、0019、0023、0024、0028、0029）。当前链路存在四处结构性缺陷：

1. 错误模型仅用 `retryable: bool`，将欠费/配额耗尽的伪 `429`（如 `insufficient_quota`、`quota_exceeded`、`billing_hard_limit_reached`）与真限流混为一谈，也无法区分可立即重连的传输断流与携带等待时长的过载响应。
2. `provider-common` 的 `send_post_stream_with_retry` 在传输层静默重试，与上层步循环叠加成双层重试相乘；缺失首事件（TTFB）与流间空闲超时，且重试时复用半开 HTTP/2 连接导致连续失败。
3. 会话入口只有追加新 `Role::User` 消息的 `send_message`；LLM 异常、取消、步数上限或崩溃重启后，用户无法从检查点继跑或切换模型接力。
4. `RunRegistry` 仅持有零散 `CancelSource`，无法统一承载跳过退避等待、运行中插队纠偏（Steer）与完成后排队（Follow-up）。

## 决策

### 1. 四态恢复动作与结构化 IPC 错误分类

1. 在 `crates/agent-core/src/error.rs` 以 `ProviderRecoveryAction` 取代 `CoreError::Provider.retryable: bool`，并新增 `retry_after_ms: Option<u64>`：
   - `TransientTransport`：建连/响应头超时、TLS/传输 I/O 错误、SSE 中途断流、SSE 空闲超时（`stream_idle_timeout`）、HTTP `500/502/503/504`。
   - `RateLimitedOrOverloaded`：真 HTTP `429` 与 `529` 过载。
   - `ContextOverflow`：上下文超窗（沿用 `context_length_exceeded` / `model_context_window_exceeded` 判定并继续走既有超窗压缩恢复）。
   - `Fatal`：HTTP `400/401/403/404/422/501`、鉴权失败、配置错误、JSON 畸形及欠费伪 `429`，0 次重试。
2. `crates/provider-common/src/error.rs` 将计费/配额耗尽判定下沉至共享函数 `build_normalized_provider_error`（优先级高于 HTTP `429` 与 `rate_limit_error`，同时覆盖 `map_http_error` 与 `crates/provider-common/src/wire.rs` 的 `parse_sse_error` SSE 内嵌错误帧）：先识别 `insufficient_quota`、`quota_exceeded`、`billing_hard_limit_reached`、`quota exceeded` 等信号，一律判为 `Fatal` 并规范化错误码（如 `insufficient_quota`）。`crates/agent-core/src/accumulator.rs` 同步迁移至四态 `ProviderRecoveryAction`。
3. `crates/runtime-dto/src/common.rs` 的 `IpcError` 新增脱敏字段 `category: Option<ErrorCategoryDto>`（`#[serde(rename_all = "snake_case")]`：`Transient | RateLimited | Auth | Billing | ContextOverflow | Fatal`）与 `retry_after_ms: Option<u64>`（`retryable: bool` 由新分类同步派生）。`Auth` 同时覆盖 HTTP `401/403` 及无 `status_code` 的 SSE 鉴权错误码（`authentication_error` / `invalid_api_key` / `permission_denied`）；`Billing` 覆盖 `insufficient_quota` / `quota_exceeded` / `billing_hard_limit_reached`。

### 2. 传输原子化、分阶段超时与连接重建

1. 流式 POST 请求关闭 `provider-common` 内部静默重试（`max_retries = 0`，停用流式路径的多层重试），仅保留 `list_models` 非流式 GET 自己的短重试（`RetryConfig`）。绕过主步循环直接调用 `provider.stream()` 的上下文摘要路径（`crates/context-manager/src/pipeline/summarize.rs`）显式复用轻量化重试策略（默认最多 `2` 次重试、单次等待封顶 `15_000 ms`、重连前调用 `provider.reset_transport()`，不发射主对话重试流事件），通过 `ContextManagerPlugin::with_retry_sleeper(...)` 复用 `agent-core::spi::RetrySleeper`（由 `RuntimeOrchestrator::new` 注入 `TokioRetrySleeper`，保持 `context-manager` 零 `tokio` 依赖），避免关闭传输层重试后自动超窗恢复压缩与手动 `/compact` 出现韧性退化。
2. `provider-common/src/http.rs` 与 `sse.rs` 补齐三阶段 `StreamTimeoutConfig`：建连 + 响应头超时（默认 `30_000 ms`）、首事件 TTFB 超时（默认 `120_000 ms`）、SSE 事件间空闲超时 `stream_idle_timeout`（默认 `180_000 ms`，超时错误码 `stream_idle_timeout`，归类 `TransientTransport`）。
3. `provider-common/src/client.rs` 封装 `ResettableHttpClient`（生产路径按工厂重建客户端以避开僵死 HTTP/2 连接池；单测路径提供 `from_fixed_client` 保持注入自定义或 `no_proxy` `reqwest::Client` 的行为不被覆盖）。`agent-core::spi::ModelProvider` 新增默认空实现 `fn reset_transport(&self) {}`，三个流式 provider 新增 `with_resettable_client`（保留 `with_client` 包装 `from_fixed_client`）并覆写 `reset_transport()`；`agent-runtime` 的 `RuntimeOrchestrator` 改持 `ResettableHttpClient`，其中 `ChatRuntime::new` 使用工厂重建模式，`ChatRuntime::with_components` 使用 `from_fixed_client` 保护测试与 `e2e_harness` 的无代理客户端。

### 3. Step 与 Attempt 分离及 `agent-core` 单层重试

1. 重试收口至 `crates/agent-core/src/runtime/step.rs`，与超窗压缩共处同一单步循环；引入 `RetryPolicy`：默认最多重试 `4` 次（共 `5` 次尝试），指数退避起步 `1_000 ms` + 随机抖动（jitter）；优先遵守 `retry_after_ms` / 限流重置头，单次等待硬封顶 `60_000 ms`——上游要求等待超过 `60_000 ms` 时直接快速失败并把剩余等待时长透传给用户。禁止自动模型降级（Fallback Model），始终保持模型显式可控。
2. `agent-core` 新增 `RetrySleeper` SPI（`agent-runtime` 注入 `TokioRetrySleeper`，`agent-core` 保持零 `tokio`/`reqwest` 依赖）与纯 `std` 的 `RunControl` / `RunControlToken`（同时承载 `cancel` 与分代 `skip_retry_wait`，经 `AgentRuntime::run_turn_with_control` 或由 `CancelToken` 适配接入执行循环）。准备下一次网络重试前调用 `provider.reset_transport()`。
3. 中途已输出部分文本或思考后断流：自动重试并隔离失败 `Attempt`——不写入 `messages` 表，不触发工具调用，将失败 `Attempt` 记入 `TraceEntry.attempts: Vec<TraceAttemptRecord>`（字段：`attempt_index`, `model`, `status`, `error_code`, `error_message`, `duration_ms`, `first_token_ms`, `had_partial_output`, `created_at_ms`）。`storage-sqlite` 升级至 Schema `v15`（`traces` 表增加 `attempts_json TEXT NOT NULL`）；1.0 前直接修改新 Schema，不做旧库迁移。
4. 精确流事件契约（Rust `AgentEvent` / `ChatStreamEvent` 与 `ts-rs` 生成 TS 形状，`type` 为 `snake_case`，字段为 `camelCase`）：

```rust
// crates/runtime-dto/src/stream.rs (ChatStreamEvent 新增变体)
StepAttemptFailed {
    step_index: u32, attempt_index: u32, model: String,
    recovery: ProviderRecoveryActionDto, error_code: Option<String>,
    error_message: String, retry_after_ms: Option<u64>,
    had_partial_output: bool, duration_ms: u64, first_token_ms: Option<u64>,
}
StepRetryScheduled {
    step_index: u32, attempt_index: u32, max_attempts: u32,
    delay_ms: u64, reason: String, recovery: ProviderRecoveryActionDto,
    reset_draft: bool, // true 表示前端清空当前未定稿残字
}
StepRetryResolved {
    step_index: u32, attempt_index: u32,
    resolution: RetryResolutionDto, // Triggered | SkippedWait | Cancelled
}
```

对应的 TS 联合分支：
- `{ type: "step_attempt_failed"; stepIndex: number; attemptIndex: number; model: string; recovery: ProviderRecoveryActionDto; errorCode?: string; errorMessage: string; retryAfterMs?: number; hadPartialOutput: boolean; durationMs: number; firstTokenMs?: number }`
- `{ type: "step_retry_scheduled"; stepIndex: number; attemptIndex: number; maxAttempts: number; delayMs: number; reason: string; recovery: ProviderRecoveryActionDto; resetDraft: boolean }`
- `{ type: "step_retry_resolved"; stepIndex: number; attemptIndex: number; resolution: RetryResolutionDto }`（`"triggered" | "skipped_wait" | "cancelled"`）

退避等待期间支持运行中控制：`skip_retry_wait`（跳过剩余等待立即重试）与 `cancel_run`（`Esc` 秒停）。

### 4. 检查点续跑 `resume_session` 与投影连续性

1. 拆开运行时入口：`send_message` 写入新 `Role::User` 消息并启动回合；`resume_session` 直接从 SQLite 最新已落盘历史继续运行，不追加多余 `Role::User` 消息。
2. 覆盖四类可续跑状态：LLM 异常失败、用户取消、达到 `max_steps` 上限、App 崩溃重启后的未竟会话。`SessionDetailDto` 新增 `resumable: bool`，由 `session_projection` 与 `resume_session` 共享单一纯函数判定：无活跃独占槽位、持久化消息存在末条 `Role::User`（记其序号 `last_user_seq`）、末条持久化消息角色为 `Role::User | Role::Tool`，且**按 `turn_seq == last_user_seq` 匹配的有效终态**（沿用 `effective_turn_outcome` 口径）不存在或为 `Failed | Cancelled | MaxStepsExceeded`（即非 `Completed`；既可恢复前轮 `Completed` 后末轮落盘 `User` 即崩溃的场景，也正确拦截 `MaxTokens` 补写 `[Assistant, Tool]` 后已 `Completed` 的轮次）。每次续跑按会话当前最新配置重建 provider，支持用户先在 UI 切换模型或供应商后再点击「重试 / 继续」接力。
3. `TurnRequest` 新增 `resume_turn: bool` 与 `initial_step_index: u32`：`resume_session` 复用末条 `Role::User` 的 `last_user_seq`（置 `pre_persisted_user_seq = Some(last_user_seq)`，历史附件直接走常规水化）。`agent-core/src/runtime/init.rs` **维持向 `self.hooks` 派发 `AgentEvent::UserMessagePersisted`**（保证 `TurnFileSnapshotHook` 等 Hook 正常锁定 `turn_seq` 锚点，续跑写文件不报内部错）；仅在 `agent-runtime/src/runtime/turn_runner/background.rs` 当 `resume_turn == true` 时过滤不向前端推送 `ChatStreamEvent::UserMessageCommitted`。`initial_step_index` 取当前 `turn_seq` 已落盘 `traces` 的 `max(step_index) + 1`（无 trace 时为 `0`），彻底避免 Path 2 超窗无 `Assistant` 消息步后的步号碰撞；本轮 `steps_completed` 从 `0` 起算，确保 `MaxStepsExceeded` 后续跑拥有新一轮 `max_steps` 预算。`session_projection.rs` **完整保留同 `turn_seq` 下较早 `run_id` 的失败/取消 trace**（沿用 ADR-0017 与既有 `step_alignment.rs` 契约），确保不产生重复用户气泡、前次失败的 `attempts` 审计与 `cost_summary` / `usage` 口径 100% 一致（前端 `StepTimeline` 按展示位序 `displayIndex` 编号）。

### 5. 桌面端垂直切片与纯 UI 视觉演进

遵循 `docs/design/tokens.md` 与 `docs/design/anti-patterns.md`：先由 `T-168` 随 Tauri 命令暴露交付最小可运行端到端闭环（步骤等待态「立即重试」「停止」、中途断流清残字、四类终态/重启未竟「重试 / 继续」及鉴权/计费仅「前往设置」，真实消费全部新增 IPC 与 DTO，零死导出）；随后由独立 `medium` 纯 UI PR 补齐倒计时与失败 `Attempt` 折叠明细展示及双模式视觉打磨。

### 6. 统一 `RunControl` 与 Phase 2 Steer / Follow-up 契约（定型留 Phase 2 展开）

1. `agent-runtime/src/runtime/registry.rs` 以 `control: Arc<RunControl>` 取代零散 `CancelSource`：Phase 1 实装 `cancel` 与 `skip_retry_wait`（严禁写 `todo!()`/`unimplemented!()`）；Phase 2 在同一句柄接入 `Steer` 与 `Follow-up` 队列动作。
2. Phase 2 语义契约在本文档定型（实现待 Phase 1 人类实测后拆 Spec）：
   - 运行中按 `Enter` 默认走 `Steer`（插队纠偏），输入舱提供轻切换/快捷键切为 `Follow-up`（完成后排队）；待发队列条支持编辑、撤回、删除与 Steer/Follow-up 一键互转。
   - 未消费项驻留待发队列，不写 `messages` 表，直到检查点原子消费时才落盘，与 `Rewind` 锚点零冲突。
   - `Steer` 按 `all` 模式合并消费：串行工具期间等待当前工具自然完成，跳过剩余未执行工具并补写 `ToolResult("因用户新指令跳过")`；重试退避中收到 `Steer` 立即唤醒退避并携新指令重调；**审批等待（`ApprovalCard` 挂起）期间收到 `Steer` 必须在 `approval_flow.rs` 的 `resolve_lock` 临界区内校验挂起上下文后以 `ApprovalDecision::Deny { reason: Some("因用户新指令跳过") }` 解除挂起**（杜绝与并发 `ApproveAndRemember` 竞态），跳过剩余工具并提交新指令。
   - 运行失败或 `Esc` 停止时保留待发队列且不自动续跑，交由用户编辑、发送或清空；`Follow-up` 队列由 `agent-runtime` 持有，仅在当前轮 `Completed` 后按 `one-at-a-time` 自动发起下一轮。

## 备选方案与放弃原因

- **保留 `provider-common` 与 `agent-core` 双层重试**：重试次数相乘，且无法隔离半截流输出和记录单步 `Attempt` 时间轴，已放弃。
- **自动模型降级（Fallback Model）**：静默切模型破坏费用、上下文长度与输出预期，违背显式可控原则，已放弃。
- **在 `session_projection.rs` 删除较早 `run_id` 失败存根**：会破坏 ADR-0017 既有的跨 `run_id` 失败轨迹契约，并擦除前次运行失败重试的 `attempts` 审计与总费用一致性，已放弃；改为完整保留历史失败步并用 `max(step_index) + 1` 保证步号单调无碰撞。
- **将未消费 Steer/Follow-up 提前写入 `messages` 表**：污染历史投影与 `Rewind` 锚点，异常停止还需清理，已放弃。

## 后果（好的和坏的）

- **好的**：重试统一收口于 `agent-core`，坏连接、断流与假限流清晰隔离；所有中断场景收敛到单一 `resume_session` 路径并支持切模型续跑；`RunControl` 为 Phase 2 `Steer/Follow-up` 消除控制底座重构。
- **坏的**：`traces` 表升至 `v15` 增加 `attempts_json` 列；`agent-runtime`、`runtime-dto` 与前端 reducer 需同步接入 3 个重试事件与 `resumable` 状态。

## 如何机械地守住这个决策

- `crates/agent-core/tests/layering.rs` 守卫 `agent-core` 零 `tokio`/`reqwest` 依赖。
- `provider-common` 单测守卫流式 `max_retries = 0`、三阶段超时映射与欠费伪 `429` 归类 `Fatal`。
- `agent-core` 与 `storage-sqlite` 单测守卫 4 次重试/60s 封顶、`v15` `attempts_json` 读写与 `skip_retry_wait` / `cancel` 唤醒。
- `agent-runtime` 单测守卫 `resume_session` 复用 `turn_seq`、工作区续跑写文件落盘 `file_snapshots`、按 `last_user_seq` 精确对齐的四类可恢复判定（含多轮末轮崩溃）与 `max(step_index) + 1` 连续投影。
- `src-tauri/tests/config_contract.rs`、`src-tauri/tests/ipc_contract/acl.rs`、`bun run ipc:check` 与 `src/test/frontend-hygiene.test.ts` 守卫 IPC 命令、ACL、TS 契约与零死导出。
