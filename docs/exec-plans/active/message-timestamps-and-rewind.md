---
status: active
updated: 2026-12-09
---

# 执行计划：对话消息时间戳、用户消息复制与会话回退

## 目标与完成标准

按 [ADR-0023](../../architecture/adr/0023-message-timestamps-and-session-rewind.md) 完成对话消息时间戳展示、用户消息复制与回退（含内置文件工具快照安全还原）三项能力，使实时与历史消息时间戳完全对齐、用户可安全回退任意一轮提问与受 `file_write` / `file_edit` 影响的文件并回填重编辑。

完成标准：
- T-070～T-072 全部合并且各自 spec 标 `done`，`python harness/bin/hx.py gate` 与亮/暗双模式视觉核查通过。
- `ADR-0023` 状态在 T-072 收尾时更新为 `accepted`。

## 任务拆分

- [T-070](../../specs/T-070-storage-snapshot-and-fs-restore-base.md)（`high`，依赖 `-`）：`agent-core` 实时锚点事件与快照 SPI、`storage-sqlite` Schema v5 文件快照表与事务截断、`tool-fs` 写前快照捕获与两阶段安全还原原语、`InMemoryStorage` 及存储测试实现同步。
- [T-071](../../specs/T-071-rewind-runtime-timestamps-and-ipc.md)（`high`，依赖 `T-070`）：`src-tauri` 独占 `Rewinding` 槽位、运行时快照钩子、`preview_rewind` 与 `rewind_session` 运行时与命令、消息时间戳与锚点事件投影、双端 IPC 黄金夹具与前端服务类型。
- [T-072](../../specs/T-072-message-timestamps-copy-and-rewind-ui.md)（`medium`，依赖 `T-071`）：消息本地 24 小时制时间戳、用户消息复制与回退图标行、统一回退确认弹窗、回填输入框与聚焦、终态缓存清理与设计规范文档更新。

## 决策日志

- 2026-12-09：选定 [ADR-0023](../../architecture/adr/0023-message-timestamps-and-session-rewind.md) 方案——以内置文件工具 `file_write` / `file_edit` 写前二进制快照 + SQLite Schema v5 存储取代 Git 依赖，回退遵循“先全量预检与磁盘还原、全部成功后再单事务截断 SQLite”的三阶段原子顺序；实时由 `UserMessagePersisted` / `RunFinished.finished_at_ms` 锚定后端落盘 ID 与时间。
- 2026-12-09：拆分为 3 个纵切 PR（T-070 → T-071 → T-072），均控制在单 PR 生产代码 `<= 800` 行；`T-070` / `T-071` 为 `high` 风险（Schema、SPI、安全还原与 IPC），`T-072` 为 `medium` 风险（UI 功能页交互）。

## 进展

- 2026-12-09：完成 ADR-0023、本执行计划与 T-070～T-072 规格立项（PR #144）。
- 2026-12-09：完成 T-070（PR #145），落地内核锚点事件与快照 SPI、SQLite Schema v5 快照表与单事务截断及 `tool-fs` 写前快照捕获与两阶段安全还原原语。
- 2026-12-09：完成 T-071（PR #146），落地独占 `Rewinding` 槽位、`TurnFileSnapshotHook`、`preview_rewind` / `rewind_session` 三阶段编排、时间戳投影与双端 IPC 契约。
- 2026-12-09：完成 T-072，落地消息 24 小时制时间戳、用户消息复制/回退操作行、回退确认弹窗、回填聚焦与终态缓存清理，并将 ADR-0023 状态更新为 `accepted`。
