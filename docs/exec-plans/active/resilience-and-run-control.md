---
status: active
updated: 2026-12-15
---

# 执行计划：执行韧性、可恢复回合与统一 RunControl

依据 [ADR-0034](../../architecture/adr/0034-resilience-resumable-turns-and-run-control.md) 与 [docs/product/](../../product/README.md) 规划两条演进阶段：Phase 1 交付后端传输韧性、检查点续跑与桌面端重试/续跑最小可运行垂直切片；待 Phase 1 人类实测反馈后，再展开 Phase 2 的运行中插队（Steer）与完成后排队（Follow-up）任务。

## Phase 1：执行韧性、检查点续跑与垂直切片 UI（已拆 Spec）

| 任务 | 规格 | 风险 | 依赖 | 范围摘要 |
|---|---|---|---|---|
| T-166 | [T-166](../../specs/T-166-error-taxonomy-phased-timeouts-attempts-and-retry-engine.md) | high | - | `ProviderRecoveryAction` 与 HTTP/SSE 伪 429 欠费区分；`provider-common` 单次直出、三阶段超时、`ResettableHttpClient`（接入 `RuntimeOrchestrator`）；`agent-core` `RetryPolicy`/`RetrySleeper`（注入 `TokioRetrySleeper` 至主循环与 `ContextManagerPlugin`）/`RunControl`/单步 `Attempt` 隔离与 3 个内核 `AgentEvent`；`v15` `attempts_json` |
| T-167 | [T-167](../../specs/T-167-runtime-run-control-resume-session-and-ipc.md) | high | T-166 | 无头 `agent-runtime` 统一 `RunControl`、`resume_session` 核心逻辑、按 `last_user_seq` 对齐的四类可续跑判定与 `SessionDetailDto.resumable`、保留历史失败步与 `max(step_index)+1` 步号连续性、流/错误/投影 DTO（零孤立命令 DTO）与最小 TS 穷举编译对齐 |
| T-168 | [T-168](../../specs/T-168-desktop-retry-attempts-and-resume-ui.md) | high | T-167 | `ResumeSessionInput`/`SkipRetryWaitInput`/`SkipRetryWaitAck` DTO、`src-tauri` 2 项薄命令/ACL/permissions 注册、`src/services/chat.ts` 与前端最小可运行端到端接线（断流清残字、等待态「立即重试」「停止」、四类中断态「重试 / 继续」与 `auth`/`billing` 仅「前往设置」），全仓零死导出 |
| T-171 | [T-171](../../specs/T-171-retry-countdown-and-attempt-details-ui.md) | medium | T-168 | 纯 UI 收尾：`StepRetryWait.scheduledAtMs` 每秒整秒倒计时至「即将重试」、独立折叠 `StepAttemptsRow` 明细（按步与过程双视图接入）及亮/暗双模式视觉验收 |

交付顺序：严格按 `T-166 -> T-167 -> T-168 -> T-171` 串行合入，每批独立过 `hx gate`；`T-171` 以 `medium` 纯 UI PR（spec 与实现同 PR）收尾 Phase 1，经人类实测 Phase 1 后再开启 Phase 2 规格拆解。

## Phase 2：运行中插队 Steer 与 Follow-up 排队（待 Phase 1 实测后展开）

Phase 2 语义已在 [ADR-0034](../../architecture/adr/0034-resilience-resumable-turns-and-run-control.md) 第 6 节定型，当前仅保留路线占位，不预先创建 Spec：

1. **后端占位（`agent-runtime` + `runtime-dto` + `src-tauri`）**：
   - 扩展 `RunControl` 接入 `steer` 与 `follow_up` 队列动作及对应流/队列状态同步事件与 IPC 命令。
   - 未消费项仅驻留内存，不写入 `messages` 表，直到检查点原子消费时才落盘，保证与 `Rewind` 锚点互不冲突。
   - `Steer` 按 `all` 合并消费：工具串行期间等待当前工具完成，跳过本批剩余工具并补写 `ToolResult("因用户新指令跳过")`；重试退避中立即唤醒重调；审批挂起期间在 `approval_flow.rs` 的 `resolve_lock` 临界区内校验挂起上下文并以 `ApprovalDecision::Deny { reason: Some("因用户新指令跳过") }` 解锁后跳过剩余工具。
   - 失败或 `Esc` 停止时暂停消费并保留队列项；`Follow-up` 由 `agent-runtime` 在当前轮 `Completed` 后按 `one-at-a-time` 自动触发下一轮。
2. **前端占位（`src/features/chat/`）**：
   - 运行中按 `Enter` 默认提交为 `Steer`，输入舱提供轻量切换/快捷键改为 `Follow-up`。
   - 输入舱上方渲染待发队列条，支持编辑、撤回、删除及 `Steer` / `Follow-up` 一键互转；运行失败或取消后保留未消费条目由用户处置。

## 关键约束与退出条件

- Phase 1 不允许引入 `todo!()` / `unimplemented!()` 占位分支，亦不引入模型自动降级。
- `agent-core` 维持零 `tokio`/`reqwest` 传递依赖（`crates/agent-core/tests/layering.rs` 守卫）。
- Phase 1 退出标准：`T-166 ~ T-168` 全部 `done`，桌面端在断流重连、超 60s 限流快速失败、切换模型续跑及进程重启恢复四类实测场景下均表现稳定。
