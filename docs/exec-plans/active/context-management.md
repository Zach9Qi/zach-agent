---
status: active
updated: 2026-12-10
---

# 执行计划：独立上下文管理与检查点压缩（M2 前置）

## 目标与完成标准

按 [ADR-0025](../../architecture/adr/0025-context-management-and-compaction.md) 将原 M3“超长会话自动摘要压缩”前置至 M2 之前落地，同步清理 `turn_runner.rs` 对具体上下文实现硬耦合，建立缓存友好、跨三协议通用、支持回退一致性的四层上下文管理与检查点压缩体系。

完成标准：
- `T-082`～`T-084` 与下游前端 UI PR 全部合并且各自 spec 标 `done`，`python harness/bin/hx.py gate` 与亮/暗双模式核查通过。
- `ADR-0025` 状态在前端 UI PR 收尾时更新为 `accepted`。

## 任务拆分

| 任务 | 依赖 | 风险 | 状态 |
|---|---|---|---|
| [T-082](../../specs/T-082-context-spi-and-schema-v7.md) 模型窗口元数据下沉、`agent-core` 上下文/压缩 SPI 与事件契约、`storage-sqlite` Schema v7（`session_compactions` 与 `rewind_session_to` 联动）及全仓 Trait 最小编译适配 | - | high | todo |
| [T-083](../../specs/T-083-context-manager-and-runtime-compaction.md) `crates/context-budget` 演进为 `crates/context-manager`（四层递进管线：混合水位、单块软保护、安全切点、文件清单、滚动增量摘要、四阶段兜底）、三协议超窗识别与 `agent-core` 自动压缩/应急恢复/熔断闭环 | T-082 | high | todo |
| [T-084](../../specs/T-084-headless-compaction-orchestration-and-ipc.md) `agent-runtime` 解耦装配、独占 `Compacting` 槽位与 `compact_session` 编排、配置持久化（自动压缩设置 + 模型窗口覆写）、`SessionDetailDto`/流事件投影、Tauri IPC 命令与最小权限及双端黄金契约 | T-083 | high | todo |
| 下游前端 UI PR（待随实现同 PR 立项，未预先分配编号）：输入舱 `/compact [focus]` 快捷命令、输入舱下方 `SessionMetricsBar` 上下文占用微项与状态/压缩 Popover、对话流可展开非破坏性压缩分界线、运行态「正在压缩上下文」态与设置页开关/窗口覆写 | T-084 | medium | 待立项 |

## 决策日志

- 2026-12-10（人类拍板定稿）：推进时机前置至 M2 之前，同时解除 `turn_runner.rs` 对具体上下文 crate 的硬编码依赖。
- 2026-12-10（人类拍板定稿）：摘要模型直接复用当前会话激活模型，不设单独摘要专用模型配置；摘要请求固定 `tools: []`、关闭推理参数，并受 `CancelToken` 控制。
- 2026-12-10（人类拍板定稿）：首版统一采用明文结构化滚动增量摘要（跨 Anthropic Messages / OpenAI Responses / OpenAI Chat Completions 随时切模型直接续聊且用户可展开审查），暂不引入绑定单一厂商的 OpenAI `/responses/compact` 加密压缩项。
- 2026-12-10（人类拍板定稿）：手动触发同时支持输入舱 `/compact [保留重点]` 快捷命令与 `SessionMetricsBar` 上下文占用微项交互入口；前端 UI 作为独立 `medium` 任务留待实现同 PR 立项，不在本次高风险契约规划批次预先占号。

## 进展

- 2026-12-10：在分支 `docs/context-management-plan` 完成 `ADR-0025`、本执行计划与 `T-082`～`T-084` 高风险后端契约规格立项。
- 完成后移到 `docs/exec-plans/completed/`，并把 `status` 改成 `done`。
