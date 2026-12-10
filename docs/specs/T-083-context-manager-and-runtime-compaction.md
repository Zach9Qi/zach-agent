---
status: todo
updated: 2026-12-10
task: T-083
---

# T-083 `crates/context-manager` 四层递进管线与 `agent-core` 自动/应急压缩闭环

## 目标

基于 [T-082](T-082-context-spi-and-schema-v7.md) 冻结的 SPI 与存储契约，按 [ADR-0025](../architecture/adr/0025-context-management-and-compaction.md) 第 2、3 节将 `crates/context-budget` 演进为 `crates/context-manager`（落地四层递进管线与结构化滚动摘要），统一 `provider-common` 与三协议超窗错误识别，并在 `agent-core` 运行时完成自动压缩、Hook 拦截、单步超限应急恢复与熔断闭环。

## 范围

- 做：
  - **Crate 演进（`crates/context-budget/` -> `crates/context-manager/`）**：
    - 重命名目录与 `package.name = "context-manager"`，导出 `ContextManagerPlugin` 与核心配置；同步更新 `crates/agent-runtime/Cargo.toml`、`src-tauri/Cargo.toml`、`src-tauri/tests/workspace_layering/support.rs`（`FORBIDDEN_PROVIDER_COMMON_DEPS` 切换为 `"context-manager"`）及相关测试引用；保持零 `tokio`/`reqwest`/`rusqlite`/`tauri` 依赖，并删去 T-082 过渡重导出。
  - **四层递进管线（`crates/context-manager/src/`）**：
    - **第 0 层（混合水位）**：按 `latest_compaction.first_kept_seq` 截取保留区；有效 `last_usage`（前序步未触发硬裁剪且处于当前检查点之后）走 `ExactPlusDelta` 累加 `seq > through_seq` 增量估算，否则走 `Estimated` 全量估算；计算 `auto_compact_threshold_tokens = min(input_budget * threshold_percent / 100, window - output_reserve - compact_buffer).max(1)` 并输出完整 `ContextTelemetry`。
    - **第 1 层（缓存友好减负）**：未达自动压缩线时不删改早期轮次前缀；对单块超过软上限（默认 `32 KiB` / `12_000` tokens，按 `input_budget / 3` 封顶）的 `ToolResult` 文本执行确定性头尾截断并附截断行数与来源提示，置 `applied_micro_prune = true`。
    - **第 2 层（检查点式结构化滚动增量摘要 `Context::compact`）**：
      - 安全切点与尾部保留：默认尾部保留 `min(20_000, window * 15%)` tokens（`Manual` 模式在会话 `>= 2` 轮且较短时至少保留最新 1 轮）；优先切在 `Role::User` 边界，单轮超大时切在单轮内原子工具组边界，绝不拆散 `Assistant[ToolUse]` 与配对 `ToolResult`；无可切区间返回 `Ok(None)`。
      - 确定性文件清单：纯 Rust 扫描待压缩区内置工具调用（`file_read`/`file_list` -> `read_files`，`file_write`/`file_edit` -> `modified_files`），与 `previous_compaction` 合并去重并将已改文件从只读列表移除。
      - 摘要模型调用：存在前序记录时合并 `previous_summary` 增量更新 5 章节固定结构（当前目标与约束、已完成进展与关键决策、涉及文件与变更、未解决问题与下一步、用户指定保留重点）；请求固定 `tools: []`、`reasoning: None`、限幅输出与转录预截断防摘要自身超窗，经 `&dyn ModelProvider` 与 `CancelToken` 流式收敛；送模组装 `[合成 User 摘要锚点(<conversation_summary> + 文件清单)] + kept_messages`。
    - **第 3 层（确定性兜底）**：保留原 `sanitize_history`、两级裁剪与 UTF-8 水平衡截断，触发时置 `telemetry.applied_hard_truncate = true`。
  - **`provider-common` 与三协议超窗识别**：
    - `provider-common/src/{error,wire}.rs` 识别 HTTP 400/413/422 与 SSE 错误中的超窗模式并归一化 `code = Some("context_length_exceeded")`（`retryable: false`）；`provider-openai-responses` 与 `provider-openai-chat` 同步映射对应流终态至 `StopReason::ContextWindowExceeded`。
  - **`agent-core` 压缩编排与闭环**：
    - 新增可供内部循环与外部手动入口复用的压缩编排原语（加载最新历史/检查点 -> `Hook::before_compact` -> `ContextCompactionStarted` -> `Context::compact` -> `Storage::append_compaction` -> `Hook::after_compact` -> `ContextCompacted` / `ContextCompactionFailed`）。
    - `AgentRuntime::execute_turn` 步前发 `ContextStatusUpdated`；命中 `compaction_recommended` 时触发 `Auto` 压缩、清除 `last_usage` 并重跑 `prepare`（失败不崩溃，回落第 3 层）；捕获 `StopReason::ContextWindowExceeded` 或 `err.is_context_window_exceeded()` 时单步限 1 次 `OverflowRecovery` 压缩并重放当前步；整轮连续压缩失败上限 2 次熔断。
- 不做：
  - 不修改 `agent-runtime/turn_runner.rs` 装配细节、不新增 `Compacting` 槽位、配置项、`SessionDetailDto` 投影、Tauri 命令或前端代码（归 [T-084](T-084-headless-compaction-orchestration-and-ipc.md)）。

## 行为规格

1. **混合水位与提示缓存保护**：
   - 给定存在有效 `last_usage` 且未发生硬裁剪的步骤，当调用 `prepare` 时，那么 `telemetry.usage_source == ExactPlusDelta` 且只累加 `seq > through_seq` 的新消息；刚完成压缩后 `last_usage` 归 `None`，回退 `Estimated` 并保持 `[摘要锚点] + 保留区` 前缀稳定。
   - 给定未超自动压缩阈值的多轮历史，当包含单条超软上限的 `ToolResult` 时，那么仅软截断该工具块并保留早期普通轮次原文前缀不变。
2. **安全切点、文件清单与滚动摘要约束**：
   - 给定多轮或多步工具历史，当执行 `Context::compact` 时，那么 `first_kept_seq` 绝不拆散 `Assistant[ToolUse]` 与配对 `ToolResult`，只读后又被编辑的文件从 `read_files` 升格移至 `modified_files`；发给 `ModelProvider` 的摘要请求满足 `tools.is_empty()` 且 `reasoning.is_none()`，且能立即响应 `CancelToken`。
3. **三协议超窗识别、自动/应急恢复与熔断**：
   - 给定 Anthropic / OpenAI Responses / OpenAI Chat 返回超窗 HTTP/SSE 错误或 `ContextWindowExceeded`，那么 `CoreError::is_context_window_exceeded()` 返回 `true` 且 `AgentRuntime` 自动触发 1 次 `OverflowRecovery` 压缩后重试当前步成功；若单步重试后仍超窗或整轮连续压缩失败 2 次，那么停止重试并向上透出失败事件与错误。
4. **M2 Hook 语义**：
   - 给定 `Hook::before_compact` 返回 `Skip` 时跳过本次压缩不调模型、不落库；返回 `Override { record }` 时直接持久化该记录并回调 `after_compact`。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `context-manager` 混合水位、单块工具输出软保护、安全切点、文件清单升格合并、增量摘要约束（禁工具/禁推理/可取消）与四阶段硬裁剪兜底单测全绿 | `cargo test -p context-manager` |
| A2 | `provider-common` 与三协议适配器超窗 HTTP/SSE 与停止原因统一识别及既有多协议测试全绿 | `cargo test -p provider-common; cargo test -p provider-anthropic; cargo test -p provider-openai-chat; cargo test -p provider-openai-responses` |
| A3 | `agent-core` 自动压缩、超限应急恢复、单步/连续失败熔断、`Hook::before_compact / after_compact` 拦截与零运行时依赖守卫全绿 | `cargo test -p agent-core` |
| A4 | `workspace_layering` 切换 `context-manager` 守卫、工作区全量测试与本地门禁全绿 | `cargo test --workspace; python harness/bin/hx.py gate` |

## 设计要点

- 完整四层管线与熔断边界见 [ADR-0025](../architecture/adr/0025-context-management-and-compaction.md) 第 2、3 节。
- `crates/context-manager` 的源码模块按单文件 `<= 650` 行与单函数 `<= 150` 行拆分为 `estimate.rs`、`pipeline/`（`waterline.rs`、`micro_prune.rs`、`split.rs`、`file_inventory.rs`、`summarize.rs`）与 `prune/`，避免巨型单文件触发 `G-04`/`G-05`；预计净新增生产代码约 650 行、含测试总 diff 约 1,350 行、变更文件约 22 个。

## 待澄清

- 无（相关产品取舍已由人类于 2026-12-10 全部拍板定稿，见 [ADR-0025](../architecture/adr/0025-context-management-and-compaction.md)）。
