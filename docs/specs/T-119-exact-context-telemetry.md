---
status: doing
updated: 2026-12-12
task: T-119
---

# T-119 后端精确上下文遥测口径、跨轮模型名与上下文指纹契约

## 目标
让后端向前端推送的上下文遥测能够严格区分“纯权威准确态”与“含估算增量/纯估算态”、准确扣除不回传的 `reasoning_tokens`、标记上下文窗口是否对齐自模型目录或用户覆写，并修复上游返回带日期模型名导致跨轮与轮末刷新退化为估算的缺陷，为前端仅展示准确上下文提供可靠契约底座。

## 范围
- 做：
  - `TraceEntry` 与 SQLite `traces` 表（Schema v10）新增持久化 `request_model` 与 `context_fingerprint` 字段；`StepTrace` 在 `before_model` 钩子后记录请求模型名与基于 `(protocol, system, tools)` 计算的确定性指纹。
  - `resolve_initial_last_usage` 优先比对 `request_model`（缺省时回退 `model`），并强制校验 `context_fingerprint` 一致，避免带日期上游模型名导致退化，同时在切换协议、工作区或工具集时立即失效旧锚点。
  - `LastStepUsage` 携带 `reasoning_tokens`；`context-manager` 计算锚点基线时统一采用 `input_tokens + output_tokens.saturating_sub(reasoning_tokens)`。
  - `ContextUsageSource` / `ContextUsageSourceDto` 拆分为 `Exact`、`ExactPlusDelta`、`Estimated` 三档：仅当锚点消息存在于清洗后的历史、无 `seq > through_seq` 的新增消息、未发生小窗微裁剪口径收紧且未触发硬裁剪时判定为 `Exact`；含估算增量或小窗微裁剪漂移时保持 `ExactPlusDelta` 供自动压缩水位线使用；其余回退 `Estimated`。
  - `model_catalog` 新增 `has_known_context_window`；`ContextInput`、`TurnRequest`、`ContextTelemetry`、`ContextStatusDto` 透传 `window_tokens_known`（命中的模型目录或用户覆写为 `true`，回退 200k 兜底窗口为 `false`）。
  - 运行 `bun run ipc:sync` 同步 `src/types/ipc-chat.generated.ts`，更新黄金契约夹具与最小前端类型适配（不改 UI 渲染逻辑）。
- 不做：
  - 不修改前端上下文展示显隐、标签移除、分类删减或弹窗手动压缩按钮（归后续上下文 UI 精简 PR）。
  - 不新增斜杠命令菜单或输入框改造（归后续斜杠命令交互 PR）。
  - 不修改 `provider_presets.rs` 的 `include_usage` 预设兼容开关，不更改 `AgentEvent::ContextStatusUpdated` 事件序列（遵守 ADR-0025）。

## 行为规格
1. **给定** 会话使用配置别名（如 `gpt-4o`）完成一轮普通文本回复，上游流响应返回带日期模型名（如 `gpt-4o-2024-08-06`），且之后无新增消息、未切换模型/协议/工作区与工具集；
   **当** 调用 `get_session_detail` 或发起下一轮读取 `resolve_initial_last_usage`；
   **那么** 落盘 Trace 同时保留 `request_model = Some("gpt-4o")`、`model = Some("gpt-4o-2024-08-06")` 与 `context_fingerprint = Some(...)`，跨轮匹配成功，静止态 `context_status.usage_source == Exact`。
2. **给定** 最近一步完成时 `usage = { input_tokens: 10_000, output_tokens: 3_000, reasoning_tokens: Some(2_400) }` 且无后续新增消息；
   **当** `context-manager` 评估上下文遥测；
   **那么** `usage_source == Exact`，`used_tokens == 10_600`（`10_000 + (3_000 - 2_400)`）；若 `reasoning_tokens > output_tokens` 则饱和归零不发生下溢。
3. **给定** 存在有效锚点且在其 `through_seq` 之后存在未送模消息（如新用户输入、工具结果或非 `ToolUse` 终步补齐的配对错误 `ToolResult`），或小窗下第 1 层微裁剪因 `input_budget / 3 < micro_prune_soft_cap_tokens` 发生软上限收紧；
   **当** `context-manager` 评估上下文遥测；
   **那么** `usage_source == ExactPlusDelta`（仍保留完整自动压缩水位线与第 3 层硬裁剪护栏，不再对外标为 `Exact`）；若触发硬裁剪或锚点序号不在清洗后历史中，则退化为 `Estimated`。
4. **给定** 会话完成一轮后切换工作区绑定（工具集变化）、切换协议或切换模型；
   **当** 调用 `get_session_detail` 或发起下一轮；
   **那么** `resolve_initial_last_usage` 因 `context_fingerprint` 或 `request_model` 不一致返回 `None`，`usage_source` 退化为 `Estimated`。
5. **给定** 激活模型命中内嵌模型目录或存在用户 `model_overrides.context_window`；
   **当** 计算 `ContextStatusDto`；
   **那么** `window_tokens_known == true`；若未命中目录且无窗口覆写而回退默认 `200_000`，则 `window_tokens_known == false`（内部预算与压缩阈值仍沿用 200k 安全护栏）。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core` 指纹确定性、Trace `request_model`/`context_fingerprint` 与 `LastStepUsage.reasoning_tokens` 单测全绿 | `cargo test -p agent-core` |
| A2 | `storage-sqlite` Schema v10 建表、拒绝旧版本（含 v9）及 `request_model`/`context_fingerprint` 往返持久化全绿 | `cargo test -p storage-sqlite` |
| A3 | `context-manager` 三档 `ContextUsageSource`、`reasoning_tokens` 扣减、锚点缺失与微裁剪漂移及 `window_tokens_known` 单测全绿 | `cargo test -p context-manager` |
| A4 | `agent-runtime` 跨轮带日期模型名命中、工作区/协议变更失效与已知/兜底窗口标志集成测试全绿 | `cargo test -p agent-runtime --test integration compaction_orchestration` |
| A5 | IPC 类型代码生成零漂移、黄金夹具双端对齐及完整门禁全绿 | `bun run ipc:check && cargo test -p zach-agent --test integration ipc_contract && python harness/bin/hx.py gate` |

## 设计要点
- **确定性指纹**：在 `agent-core::compaction` 实现无外部依赖的 `compute_context_fingerprint(protocol, system, tools) -> String`（128 位 FNV-1a + 长度前缀编码，穷尽匹配 `ProtocolKind` 并覆盖 `system` 与每个 `ToolDefinition` 的 `name`、`description`、`input_schema`、`strict`）。
- **SQLite Schema v10**：遵守“首个正式版本前不做迁移”，直接更新 `traces` DDL 并递增 `CURRENT_SCHEMA_VERSION = 10`；同步更新 `storage-sqlite` 与 `memory_storage` 的 `TraceEntry` 读写与脱敏。
- **IPC 契约**：`ContextUsageSource` 新增 `exact`、`ContextStatusDto` 新增 `windowTokensKnown: boolean`，通过 `bun run ipc:sync` 生成 `src/types/ipc-chat.generated.ts`，前端仅做最小类型穷尽匹配与夹具/mock 同步，遵循“涉后端/IPC 与纯 UI 拆 PR”。

## 待澄清
- 无（5 项口径与边界已由人类确认）。
