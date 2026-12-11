---
status: doing
updated: 2026-12-12
task: T-098
---

# T-098 后端、SQLite v8 存储与会话微美元计费契约闭环

## 目标
在单步模型调用与摘要压缩完成时按当时生效配置与模型定价结算整数微美元并锁存落库，在 `TraceStepDto`、`SessionCompactionDto`、`SessionSummaryDto`、`SessionDetailDto` 与实时流事件中统一透出单步费用、会话累计费用及混合未定价覆盖统计。

## 范围
- 做：
  - `crates/agent-core`：
    - `TraceEntry` 与 `CompactionDetails` 新增 `cost_micro_usd: Option<u64>`；
    - 新增无商业实体依赖的 `CostCalculator` SPI，由 `AgentRuntime::with_cost_calculator` 与 `CompactionRunEnv.cost_calculator` 注入；
    - `AgentEvent::ModelCompleted` 与 `AgentEvent::StepFinished` 同步携带 `cost_micro_usd: Option<u64>`；
    - `Storage` trait 新增带默认实现的 `load_session_cost_micro_usd` 与 `load_all_session_costs_micro_usd` 聚合查询；
    - 正常完成步、`ModelCompleted` 后工具阶段中止/失败步与 `run_compaction` 均锁存当次计算费用，流式失败前未完成 `ModelCompleted` 保持 `None`，Path-1 超窗重试清空本步旧费用。
  - `crates/storage-sqlite`：
    - Schema 升至 **v8**（`CURRENT_SCHEMA_VERSION = 8`，拒绝 v7 及以下旧库且零改写）；
    - `traces` 表新增 `cost_micro_usd INTEGER NULL`（非负整数微美元，`NULL` 表示未定价）；`session_compactions` 通过 `details_json`（`CompactionDetails`）一并持久化 `cost_micro_usd`；
    - 实现 `load_session_cost_micro_usd` 与 `load_all_session_costs_micro_usd`（按 `traces` 与 `session_compactions` 饱和累加，区分 `None` 未知与 `Some(0)` 免费，拦截负数损坏行，并与 `rewind_session_to` 回退截断联动一致）。
  - `crates/agent-runtime`：
    - `RuntimeCostCalculator` 按启动轮次/压缩时冻结的 `(preset, protocol, model_overrides)` 快照解析定价并调用 `model_catalog::calculate_step_cost_micro_usd`：优先精确匹配 `effective_model` 与 `request_model` 的用户定价覆写，其次回退 `effective_model` 与 `request_model` 目录定价，无定价返回 `None`；
    - `TraceStepDto`、`SessionCompactionDto`、`SessionSummaryDto` 与 `ChatStreamEvent::{ModelFinished, StepFinished}` 新增 `cost_micro_usd: Option<u64>`；新增 `SessionCostSummaryDto` 并挂于 `SessionDetailDto.cost_summary`；
    - `project_session_detail_with_context` 聚合全部步骤与压缩记录的费用与覆盖统计（至少 1 项带费用含 `$0` 才生成 `cost_summary` 与 `session.cost_micro_usd`，无响应且零用量的前置报错步不计为未定价模型步）；`list_sessions`、`rename_session`、`set_session_workspace` 同步透出 `SessionSummaryDto.cost_micro_usd`；
    - `InMemoryStorage` 同步实现聚合查询与脱敏。
  - 跨端契约与最小编译适配：更新 `src/types/ipc-chat.ts`、`src/features/chat/timeline/step-reducer.ts`、`src/test/tauri-mock-core.ts`、`src/test/fixtures/session-ipc-golden.json`、`src-tauri/tests/ipc_contract/` 与 `src/test/ipc-golden-contract.test.ts`。
- 不做：
  - 不实现 `SessionMetricsBar`、`UsageDetail` 或 `StepTimeline` 的前端美元费用格式化与 UI 展示（由 [T-099](T-099-session-billing-ui.md) 在独立纯 UI PR 交付）。
  - 不做旧库 Schema v7 自动迁移，不引入 CNY 汇率换算。

## 行为规格
1. **单步与压缩费用锁存及配置隔离**：
   - 给定激活服务商配置与模型具有目录或用户覆写定价（含 `$0` 免费与阶梯定价），当单步完成 `ModelCompleted` 或执行自动/手动压缩 `run_compaction` 时，按发起时冻结快照调用 `calculate_step_cost_micro_usd` 计算整数微美元并写入 `TraceEntry` / `CompactionDetails`、实时流事件与 SQLite；运行途中修改 `providers.json` 不影响已启动的运行。
   - 给定用户对配置别名设置了定价覆写而上游响应返回带日期版本号的模型名，或上游返回未入目录的内部部署名，解析先查用户定价覆写（`effective_model` → `request_model`）再回退目录（`effective_model` → `request_model`）。
   - 给定无定价模型或模型尚未返回响应即失败/取消，费用记为 `None`（SQLite `NULL`），JSON 序列化省略该键且绝不写入 `0`。
2. **SQLite v8 校验与原子回退**：
   - 给定 SQLite 库中存在 `traces.cost_micro_usd < 0` 或超出 `i64::MAX` 的入参，读取返回 `CoreError::Storage`，写入返回 `CoreError::InvalidInput`；打开 v7 旧库直接拒绝且不修改文件内容。
   - 给定会话包含多轮 Trace 与压缩检查点，执行 `rewind_session_to` 截断后，`load_session_cost_micro_usd` 与 `get_session_detail` 仅聚合保留部分费用。
3. **会话级累计与混合未定价统计**：
   - 给定会话全部步骤/压缩均无费用（`None`），那么 `SessionSummaryDto.costMicroUsd` 与 `SessionDetailDto.costSummary` 均省略（`None`）。
   - 给定会话存在 `$0` 免费模型步骤且无其他费用，那么 `totalMicroUsd == 0` 且 `pricedSteps >= 1`，序列化明确输出 `0` 而非省略。
   - 给定会话混合已定价步骤与未定价有响应/有用量的步骤（或无费用但有用量的压缩），`costSummary` 准确统计 `pricedSteps`、`unpricedSteps`、`pricedCompactions`、`unpricedCompactions`，前置网络/鉴权失败且零用量的步骤不计入 `unpricedSteps`。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `storage-sqlite` Schema v8、边界校验、损坏行拦截、回退联动与全会话费用聚合单测及集成测试全绿 | `cargo test -p storage-sqlite` |
| A2 | `agent-core` `CostCalculator` SPI、步级/压缩锁存、工具阶段中止保留与重试重置测试全绿 | `cargo test -p agent-core` |
| A3 | `agent-runtime` 冻结快照定价解析、覆盖统计投影、`list_sessions`/`compact_session`/`rewind_session` 一致性测试全绿 | `cargo test -p agent-runtime` |
| A4 | 双端黄金契约（零 `null`、零密钥泄露、camelCase 精确键集合）与全仓门禁全绿 | `python harness/bin/hx.py gate --base main` |

## 设计要点
- **微内核解耦**：`agent-core` 不引入 `model_catalog` 或服务商配置，仅通过 `CostCalculator` SPI 委托上层计算并完成 `TraceEntry`、`CompactionDetails` 与流事件锁存，守住 `agent-core/tests/layering.rs` 边界。
- **锁存即真相源**：`cost_micro_usd` 在单步/压缩完成瞬间锁存落盘，后续目录更新或配置覆写变更绝不重算历史账单。
- **严格区分未知与免费**：后端全链路使用 `Option<u64>` + SQL `NULL` + `skip_serializing_if = "Option::is_none"`，使 `undefined`（未知）与 `0`（免费）在数据库、IPC JSON 与 TS 类型中零歧义。

## 待澄清
无。
