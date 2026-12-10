---
status: done
updated: 2026-12-10
task: T-083
---

# T-083 `crates/context-manager` 四层递进管线与 `agent-core` 自动/应急压缩闭环

## 目标

基于 [T-082](T-082-context-spi-and-schema-v7.md) 冻结的 SPI 与存储契约，按 [ADR-0025](../architecture/adr/0025-context-management-and-compaction.md) 第 1～3 节将 `crates/context-budget` 演进为 `crates/context-manager` 并同步清理 `agent-runtime` 静态导入，统一 `provider-common` 与三协议超窗错误识别，并在 `agent-core` 运行时完成自动压缩、Hook 拦截、安全步号超限应急恢复与熔断闭环。

## 范围

- 做：
  - **Crate 演进与解耦守卫（`crates/context-budget/` -> `crates/context-manager/`）**：
    - 重命名目录与 `package.name = "context-manager"`，导出 `ContextManagerPlugin` 与核心配置，删除 T-082 过渡重导出；同步更新 `crates/agent-runtime/{Cargo.toml,src/runtime/{turn_runner,state}.rs}`（`turn_runner.rs` 改调 `agent_core::{resolve_effective_context_window, effective_output_tokens}`，`state.rs` 默认装配 `ContextManagerPlugin::default()`）、`src-tauri/Cargo.toml`、`src-tauri/tests/context_budget.rs`（更新导入）与 `crates/agent-runtime/tests/context_budget.rs`。
    - 更新 `src-tauri/tests/workspace_layering/{support,dep_closures}.rs`：`FORBIDDEN_PROVIDER_COMMON_DEPS` 切换为 `"context-manager"`，将 `context-manager` 纳入必检 crate 列表并校验其传递依赖闭包禁含 `tokio*`/`reqwest`/`rusqlite`/`storage-sqlite`/`tauri*`/`wry`/`tao`/`keyring`/`agent-runtime`，并新增断言 `crates/agent-runtime/src/runtime/turn_runner.rs` 不直接引用 `context_manager::` / `context_budget::`。
  - **四层递进管线（`crates/context-manager/src/`）**：
    - **第 0 层（混合水位）**：按 `latest_compaction.first_kept_seq` 截取保留区；当存在有效 `last_usage`（`input_tokens > 0` 且 `through_seq >= latest_compaction.first_kept_seq`）时走 `ExactPlusDelta` 累加 `seq > through_seq` 增量估算，否则走 `Estimated` 全量估算；按 `auto_compact_enabled`（`None => false`）与 `auto_compact_threshold_percent`（`None => 85`，钳位 `50..=85`）输出完整 `ContextTelemetry`。
    - **第 1 层（缓存友好减负）**：未达自动压缩线时不删改早期轮次前缀；对单块超过软上限（默认 `32 KiB` / `12_000` tokens，按 `input_budget / 3` 封顶）的 `ToolResult` 文本执行确定性头尾截断并附截断行数与来源提示，置 `applied_micro_prune = true`。
    - **第 2 层（检查点式结构化滚动增量摘要 `Context::compact`）**：
      - 安全切点与尾部保留：默认尾部保留 `min(20_000, window * 15%)` tokens（`Manual` 模式在会话 `>= 2` 轮且较短时至少保留最新 1 轮）；优先切在 `Role::User` 边界，单轮超大时切在单轮内原子工具组边界，严禁拆散 `Assistant[ToolUse]` 与配对 `ToolResult`；填充严格满足 `anchor_turn_seq <= source_max_seq < first_kept_seq`；无可切区间返回 `Ok(None)`。
      - 确定性文件清单：纯 Rust 扫描待压缩区内置工具调用（`file_read`/`file_list` -> `read_files`，`file_write`/`file_edit` -> `modified_files`），与 `previous_compaction` 合并去重并将已改文件从只读列表移除。
      - 摘要模型调用：存在前序记录时合并 `previous_summary` 增量更新 5 章节固定结构（当前目标与约束、已完成进展与关键决策、涉及文件与变更、未解决问题与下一步、用户指定保留重点）；固定 `tools: []`、`reasoning: None`、限幅输出与转录预截断，经 `&'a dyn ModelProvider` 与 `CancelToken` 流式收敛；送模组装 `[合成 User 摘要锚点(<conversation_summary> + 文件清单)] + kept_messages`。
    - **第 3 层（确定性兜底）**：保留原 `sanitize_history`、两级裁剪与 UTF-8 水平衡截断，触发时置 `telemetry.applied_hard_truncate = true`。
  - **`provider-common` 与三协议超窗识别**：
    - `provider-common/src/error.rs` 提取公共超窗识别函数，统一接入 `map_http_error`、`provider-common/src/wire.rs`（OpenAI SSE error）与 **`crates/provider-anthropic/src/sse.rs`**（Anthropic SSE `event: error` 独立解析路径），归一化 `code = Some("context_length_exceeded")`（`retryable: false`）；`provider-openai-responses` 与 `provider-openai-chat` 同步映射对应流终态至 `StopReason::ContextWindowExceeded`。
  - **`agent-core` 压缩编排、安全步号与闭环**：
    - 新增可供内核循环与外部手动入口复用的压缩编排辅助（加载历史/检查点 -> `Hook::before_compact` -> `ContextCompactionStarted` -> `Context::compact` -> `Storage::append_compaction` -> `Hook::after_compact` -> `ContextCompacted` / `ContextCompactionFailed`）。
    - `AgentRuntime::execute_turn` 改用单调递增 `step_index`：步前发 `ContextStatusUpdated`（同步适配 `agent-core/tests/react_loop.rs` 与 `approval-policy/tests/runtime_integration.rs` 的事件序断言）；命中 `compaction_recommended` 时触发 `Auto` 压缩；按 ADR-0025 第 2 节安全步号规则执行单步限 1 次 `OverflowRecovery`（无流输出前报错步内重发且不重发 `StepStarted`；`StopReason::ContextWindowExceeded` 落盘本步 Trace 并发 `StepFinished` 后进新 `step_index + 1`，不落盘残缺助手消息；已有流输出后中途 SSE 报错不重放）；同步在 `crates/agent-runtime/src/session_projection.rs::align_steps` 守护 `trace.stop_reason == Some(StopReason::ContextWindowExceeded) && trace.context_through_seq.is_none()` 不消费 `assistants[cursor]`（`paired = None`），避免 `T-083` 合并后即出现恢复步消息错配；`Auto` 与 `OverflowRecovery` 捕获 `CoreError::Cancelled` 时立即中止轮次返回 `Cancelled` 绝不回落第 3 层；整轮连续压缩失败上限 2 次熔断；步终仅在正常完成、已落盘助手消息、`!applied_hard_truncate` 且 `usage.input_tokens > 0` 时更新 `last_usage`，并如实写入 `TraceEntry` 的 `context_through_seq`、`context_hard_truncated` 与 `context_compaction_id`。
- 不做：
  - 不新增 `Compacting` 槽位、`compact_session`/`set_compaction_settings` 命令、配置文件新字段、`SessionDetailDto` 投影或前端代码（归 [T-084](T-084-headless-compaction-orchestration-and-ipc.md)）。

## 行为规格

1. **混合水位、零用量过滤与提示缓存保护**：
   - 给定存在 `last_usage`（`input_tokens > 0`）且前步未硬裁剪时，`telemetry.usage_source == ExactPlusDelta`；若上游返回 `input_tokens == 0`（如 `includeUsage: false`）或前步触发硬裁剪或刚完成压缩，则 `last_usage` 归 `None` 回退 `Estimated`。
   - 给定未超自动压缩阈值的多轮历史，单条超软上限 `ToolResult` 仅被头尾软截断，早期普通轮次前缀保持字节不变。
2. **安全切点、文件清单与滚动摘要约束**：
   - 给定多轮或多步工具历史，执行 `Context::compact` 产出记录满足 `anchor_turn_seq <= source_max_seq < first_kept_seq`，绝不拆散 `Assistant[ToolUse]` 与配对 `ToolResult`，只读后又被编辑的文件从 `read_files` 升格移至 `modified_files`；发给 `ModelProvider` 的摘要请求满足 `tools.is_empty()` 且 `reasoning.is_none()`，响应 `CancelToken`。
3. **三协议超窗识别、安全步号恢复、取消与熔断**：
   - 给定 Anthropic（HTTP 400 / SSE `event: error` / `model_context_window_exceeded`）、OpenAI Responses 与 OpenAI Chat 超窗响应，`CoreError::is_context_window_exceeded()` 均返回 `true`；前流报错在同步号重试且不重复 `StepStarted`；`StopReason::ContextWindowExceeded` 落盘 Trace 并发 `StepFinished` 后在新 `step_index + 1` 重试且不落盘残缺消息，经 `session_projection::align_steps` 投影时超窗未落盘步不消费后续恢复步的 `Assistant` 消息；`Auto`/`OverflowRecovery` 压缩期间收到 `CancelToken` 取消时立即返回 `RunOutcome::Cancelled` 不回落第 3 层；整轮连续失败 2 次即熔断。
4. **M2 Hook 语义**：
   - `Hook::before_compact` 返回 `Skip` 时短路不调模型不落库；返回 `Override { record }` 时校验不变量后落库并回调 `after_compact`。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `context-manager` 混合水位、零用量/硬裁剪失活、单块软保护、安全切点不变量、文件清单升格、增量摘要约束（禁工具/禁推理/可取消）与四阶段兜底单测全绿 | `cargo test -p context-manager` |
| A2 | `provider-common` 与三协议适配器（含 Anthropic SSE `event: error`）超窗统一识别及既有测试全绿 | `cargo test -p provider-common; cargo test -p provider-anthropic; cargo test -p provider-openai-chat; cargo test -p provider-openai-responses` |
| A3 | `agent-core` 自动压缩、两路径超窗安全步号恢复、取消不吞错、连续失败熔断与 `Hook::before_compact / after_compact` 单测及零依赖守卫全绿 | `cargo test -p agent-core` |
| A4 | `workspace_layering`（`context-manager` 传递闭包 + `turn_runner.rs` 解耦守卫）、工作区全量测试与本地门禁全绿 | `cargo test --workspace; python harness/bin/hx.py gate` |

## 设计要点

- 完整四层管线、安全步号状态机与熔断规则见 [ADR-0025](../architecture/adr/0025-context-management-and-compaction.md) 第 1～3 节。
- `crates/context-manager` 按单文件 `<= 650` 行拆分为 `estimate.rs`、`pipeline/{waterline,micro_prune,split,file_inventory,summarize}.rs` 与 `prune/`；既有 Layer-3 集成测试依赖 `auto_compact_enabled: None => false` 保持确定性；预计净增生产代码约 680 行、含测试总 diff 约 1,450 行、变更文件约 24 个。

## 待澄清

- 无（相关产品取舍已由人类于 2026-12-10 全部拍板定稿，见 [ADR-0025](../architecture/adr/0025-context-management-and-compaction.md)）。
