---
status: todo
updated: 2026-12-09
task: T-070
---

# T-070：内核锚点事件、存储 SPI、SQLite Schema v5 文件快照与安全还原原语

## 目标

落实现成可用的底层契约与原语：在 `agent-core` 透出用户消息落盘锚点与助手终态精确时间戳，升级 `storage-sqlite` 至 Schema v5 支持文件变更快照存储与单事务截断，在 `tool-fs` 实现写前原状采集与两阶段安全磁盘还原，确保上层能在不动摇分层边界的前提下组装回退流程。

## 范围

- **含**：
  - `crates/agent-core`：`FileSnapshotPreState`、`FileSnapshotRecord`、`CapturedFileChange`、`FileSnapshotRecorder`、`Storage` 三个快照/回退方法、`AgentEvent::UserMessagePersisted` 与 `AgentEvent::RunFinished.finished_at_ms`、`TurnState` 末次助手落盘时间追踪、`NoopStorage` 与本 crate/context-budget 测试存储同步。
  - `crates/storage-sqlite`：`schema.rs` 升至 `CURRENT_SCHEMA_VERSION = 5` 并建 `file_snapshots` 表与索引；新建 `snapshots.rs` 实现 `append_file_snapshots`、`load_file_snapshots_from`、`rewind_session_to`；更新 Schema 与快照单测。
  - `crates/tool-fs`：`FsSandboxConfig` 可选 `snapshot_recorder`；`sandbox.rs` 返还 `created_parents` 与提供 `snapshot_path_key` / 有界读原状；`write.rs` 与 `edit.rs` 落盘前采原状、写盘 `flush()` 成功后上报；新建 `restore.rs` 实现 Phase 1 全量预检 + Phase 2 内存备份写回与空父目录安全清理。
  - `src-tauri` 仅做最小编译同步：`InMemoryStorage` 实现 3 个新方法、测试用 `Storage` mock 补全、既有 `AgentEvent` 穷举匹配同步（不新增 IPC 命令，不改前端代码）。
- **不含**：
  - 不新增 Tauri 命令、运行期 `Hook` 与 `SessionSlot::Rewinding`（归 [T-071](T-071-rewind-runtime-timestamps-and-ipc.md)）。
  - 不改前端 UI（归 [T-072](T-072-message-timestamps-copy-and-rewind-ui.md)）。
  - 不做 SQLite v4→v5 旧库迁移或兼容层（遵循发布前直接建新库原则）。

## 行为规格

1. **实时锚点与终态时间对齐**：
   - `init_turn_state` 调用 `append_messages` 写入包含 `Role::User` 的首批消息成功后，立即发出 `AgentEvent::UserMessagePersisted { session_id, message_id, turn_seq, created_at_ms }`，其中 `message_id` 等于已落盘的 `{session_id}:msg:{seq}`、`turn_seq` 等于 `seq`。
   - `TurnState` 仅在助手消息或 `TraceEntry` 写库成功时刷新 `last_assistant_persisted_at_ms`；所有终态分支发出 `AgentEvent::RunFinished` 时优先携带该时间戳（若未写过助手消息或轨迹则取 `now_unix_ms()`）。
2. **文件写前快照采集与上限保护**：
   - `tool-fs` 在 `file_write` / `file_edit` 通过沙箱校验、禁用模式与重解析点检测后、修改目标文件前采集原状：`Absent`（文件原不存在）、`Bytes(Vec<u8>)`（原文二进制字节，支持非 UTF-8 与任意换行符）、`Oversized { byte_len }`（覆盖已存在且超过 `2 MiB` 上限的文件时记录超限标记并中止读取，避免 OOM）。
   - `file_write` 同步记录 `create_missing_parents_safely` 实际新建的父目录路径列表 `created_parents`（由浅到深）。
   - 仅当目标文件写入并 `flush()` 成功后才调用 `FileSnapshotRecorder::record_file_change`；失败、审批拒绝或写前取消不产生快照。
3. **快照持久化去重与单事务截断**：
   - `file_snapshots` 以 `(session_id, turn_seq, path_key)` 为唯一约束；`append_file_snapshots` 使用 `INSERT OR IGNORE`，确保同轮对同一规范路径的多次修改只保留第一次变更前原状。
   - `rewind_session_to(session_id, from_seq, from_turn_seq)` 在单个 `BEGIN IMMEDIATE` 事务中验证会话存在、删除 `messages(seq >= from_seq)`、`traces(turn_seq >= from_turn_seq)`、`file_snapshots(turn_seq >= from_turn_seq)`，并将 `sessions.updated_at_ms` 重算为 `MAX(created_at_ms, 剩余 messages 与 traces 最大 created_at_ms)`。
4. **两阶段安全磁盘还原原语**：
   - Phase 1（全量预检）：对每个可还原目标校验不命中 `denied_path_patterns`、目标及工作区根向下现存祖先均非符号链接/Windows 目录联接、目标非目录，并按 `inside_workspace` 复核 `WorkspacePathValidator`；任一条不通过即刻报错返回且零磁盘改动。
   - Phase 2（写回、删新建与空父目录清理）：预读待还原目标当前内容至内存回滚缓冲；`Bytes` 写回原字节，`Absent` 删除文件（若文件已提前被删则视作幂等完成），`Oversized` 跳过不改盘；随后对 `created_parents` 按由深到浅仅调用 `remove_dir` 清理变为空且非符号链接的新建目录（非空或已不存在静默跳过，严禁 `remove_dir_all`）。任一步写入失败时尝试用内存缓冲回滚本批文件并返回错误。

## 验收项

| 项 | 期望 | check |
|---|---|---|
| 内核锚点、终态时间与分层守卫 | `UserMessagePersisted` 精确携带库中 `id/seq/created_at_ms`，`RunFinished.finished_at_ms` 与末条轨迹一致，`agent-core` 无违禁依赖 | `cargo test -p agent-core` |
| Schema v5、同轮去重与事务回退 | `CURRENT_SCHEMA_VERSION == 5`，同轮同路径仅存首次快照，截断后消息/轨迹/快照与 `updated_at_ms` 原子一致 | `cargo test -p storage-sqlite` |
| `tool-fs` 采集、二进制保真与安全还原 | 覆盖 `Absent`/`Bytes`(含非 UTF-8)/`Oversized`、`created_parents` 仅清新建空目录、符号链接/禁用路径预检拦截、依赖白名单通过 | `cargo test -p tool-fs` |
| 全仓 `Storage` trait 同步编译 | `context-budget`、`InMemoryStorage` 与各测试桩通过编译且单测全绿 | `cargo test -p context-budget; cargo check -p zach-agent --tests` |
| PR 门禁 | 静态与相关域单测门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点

- 参考 [ADR-0023](../architecture/adr/0023-message-timestamps-and-session-rewind.md) 第 1、3、4 节。
- **单文件行数基线注意**：`crates/storage-sqlite/src/lib.rs` 生产代码受 `harness/arch-baseline.json` `949` 行棘轮约束，新增快照与截断 SQL 逻辑须放在新模块 `crates/storage-sqlite/src/snapshots.rs` 中，避免 `lib.rs` 增长；`tool-fs` 还原逻辑放于 `crates/tool-fs/src/restore.rs` 并维持顶部 `#![forbid(unsafe_code)]`。
- **路径与脱敏原语复用**：剥离 `\\?\` 与匹配禁用路径模式须复用 `workspace_sandbox` 导出函数，遵守 `workspace_layering.rs` G-07 防复制守卫。

## 待澄清

- 无。
