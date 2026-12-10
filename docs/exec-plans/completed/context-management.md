---
status: done
updated: 2026-12-10
---

# 执行计划：独立上下文管理与检查点压缩（M2 前置）

## 目标与完成标准

按 [ADR-0025](../../architecture/adr/0025-context-management-and-compaction.md) 将原 M3“超长会话自动摘要压缩”前置至 M2 之前落地，同步清理 `turn_runner.rs` 对具体上下文实现硬耦合，建立缓存友好、跨三协议通用、支持回退一致性的四层上下文管理与检查点压缩体系。

完成标准：
- `T-082`～`T-086` 全部合并且各自 spec 标 `done`，`python harness/bin/hx.py gate` 与亮/暗双模式核查通过。
- `ADR-0025` 状态更新为 `accepted`。

## 任务拆分

| 任务 | 依赖 | 风险 | 状态 |
|---|---|---|---|
| [T-082](../../specs/T-082-context-spi-and-schema-v7.md) 模型窗口元数据下沉、`agent-core` 上下文/压缩 SPI 与事件契约、`storage-sqlite` Schema v7（`session_compactions` 与 `rewind_session_to` 联动）及全仓 Trait 最小编译适配 | - | high | done |
| [T-083](../../specs/T-083-context-manager-and-runtime-compaction.md) `crates/context-budget` 演进为 `crates/context-manager` 并解除 `turn_runner.rs` 静态导入、四层递进管线、三协议超窗识别与 `agent-core` 自动/应急压缩闭环 | T-082 | high | done |
| [T-084](../../specs/T-084-headless-compaction-orchestration-and-ipc.md) 无头 `agent-runtime` 独占 `Compacting` 槽位与 `compact_session` 编排、跨轮 `last_usage` 恢复、配置持久化、`SessionDetailDto`/流事件投影、Tauri 27 命令与双端黄金契约 | T-083 | high | done |
| [T-085](../../specs/T-085-chat-compaction-ui.md) 对话侧输入舱 `/compact [focus]` 快捷命令、`SessionMetricsBar` 上下文占用微项与 Popover、对话流可展开非破坏性压缩分界线与运行态压缩反馈 | T-084 | medium | done |
| [T-086](../../specs/T-086-settings-compaction-ui.md) 通用设置页自动压缩开关与阈值（`50%–85%`）、模型广场服务商弹窗按模型上下文窗口覆写、`ADR-0025` 转 `accepted` 与本计划归档 | T-084 | medium | done |

## 决策日志

- 2026-12-10（人类拍板定稿）：推进时机前置至 M2 之前，同时解除 `turn_runner.rs` 对具体上下文 crate 的硬编码依赖。
- 2026-12-10（人类拍板定稿）：摘要模型直接复用当前会话激活模型，不设单独摘要专用模型配置；摘要请求固定 `tools: []`、关闭推理参数，并受 `CancelToken` 控制。
- 2026-12-10（人类拍板定稿）：首版统一采用明文结构化滚动增量摘要（跨 Anthropic Messages / OpenAI Responses / OpenAI Chat Completions 随时切模型直接续聊且用户可展开审查），暂不引入绑定单一厂商的 OpenAI `/responses/compact` 加密压缩项。
- 2026-12-10（人类拍板定稿）：手动触发同时支持输入舱 `/compact [保留重点]` 快捷命令与 `SessionMetricsBar` 上下文占用微项交互入口；前端 UI 拆分为对话侧（`T-085`）与设置侧（`T-086`）两 PR 并行落地。

## 进展

- 2026-12-10：在分支 `docs/context-management-plan` 完成 `ADR-0025`、本执行计划与 `T-082`～`T-084` 高风险后端契约规格立项。
- 2026-12-10：完成 `T-082`～`T-084` 后端与双端 IPC 契约（PR #162～#166）与 `T-085` 对话侧 UI（PR #167）。
- 2026-12-10：完成 `T-086` 设置页自动压缩配置与模型上下文窗口覆写 UI，将 `ADR-0025` 转为 `accepted`，本计划归档至 `docs/exec-plans/completed/`。
