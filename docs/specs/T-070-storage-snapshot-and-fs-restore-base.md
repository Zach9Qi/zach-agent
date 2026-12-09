---
status: done
updated: 2026-12-09
task: T-070
---

# T-070：内核锚点事件、存储 SPI、SQLite Schema v5 文件快照与安全还原原语

## 目标

落实现成可用的底层契约与原语：在 `agent-core` 透出用户消息落盘锚点与同源助手终态精确时间戳，升级 `storage-sqlite` 至 Schema v5 支持文件变更快照存储与单事务截断，在 `tool-fs` 实现写前原状采集与两阶段安全磁盘还原，确保上层能在不动摇分层边界的前提下组装回退流程。完整契约与冻结定义见 [ADR-0023](../architecture/adr/0023-message-timestamps-and-session-rewind.md) 第 1～3 节。

## 范围

- **含**：
  - `crates/agent-core`：
    - `ir.rs` 新增 `FileSnapshotPreState`（`Absent` / `Bytes(Vec<u8>)` / `Oversized { byte_len: u64 }`）、`CapturedFileChange`、`FileSnapshotRecord`、`AgentEvent::UserMessagePersisted { session_id, message_id, turn_seq, created_at_ms }`，以及 `AgentEvent::RunFinished.finished_at_ms: i64`。
    - `spi.rs` 新增同步 trait `FileSnapshotRecorder::record_file_change(&self, change: CapturedFileChange) -> Result<(), CoreError>`，以及 `Storage` 3 个异步方法（`append_file_snapshots`、`load_file_snapshots_from`、`rewind_session_to -> Result<SessionRecord, CoreError>`）。
    - `runtime/{mod,step,tool_dispatch,trace,defaults}.rs`：`init_turn_state` 落盘含 `Role::User` 消息后发出 `UserMessagePersisted`；`TurnState` 拆分为 `last_trace_persisted_at_ms` 与 `last_assistant_msg_persisted_at_ms`，按 `last_trace_persisted_at_ms.or(last_assistant_msg_persisted_at_ms).unwrap_or_else(now_unix_ms)` 计算 `RunFinished.finished_at_ms`；`abort_step_and_finish` 改为接收 `&mut TurnState`，`record_aborted_step` 返回 `Option<i64>` 并在写库成功时刷新 `last_trace_persisted_at_ms`；同步 `NoopStorage` 与单测。
  - `crates/storage-sqlite`：`schema.rs` 升至 `CURRENT_SCHEMA_VERSION = 5` 并按 ADR-0023 第 2 节冻结 DDL 建立 `file_snapshots` 表与 `idx_file_snapshots_session_turn` 索引；新建 `snapshots.rs` 实现 `append_file_snapshots`、`load_file_snapshots_from`、`rewind_session_to`（含 `COALESCE` 重算 `updated_at_ms`）；补充 Schema 与快照/截断单测。
  - `crates/tool-fs`：`FsSandboxConfig` 增加可选 `snapshot_recorder: Option<Arc<dyn FileSnapshotRecorder>>`；`sandbox.rs` 让 `create_missing_parents_safely` 返回实际新建父目录列表 `created_parents`，并提供复用 `workspace_sandbox` 的 `snapshot_path_key` 与 2 MiB 有界读原状辅助；`write.rs` 与 `edit.rs` 在写前采集原状、写盘 `flush()` 成功后调用同步 recorder；新建 `restore.rs` 实现 Phase 1 全量预检（工作区内/外全祖先重解析点校验与缺失父目录兼容）与 Phase 2 内存备份写回、新建删除及 `created_parents` 深度降序重解析点安全清理。
  - 全仓最小编译与测试同步：`crates/approval-policy/tests/runtime_integration.rs`（`event_labels` 穷举匹配与事件序列断言）、`crates/context-budget/tests/runtime_integration.rs`（测试 `Storage` 实现）、`src-tauri`（`InMemoryStorage` 实现 3 个新方法、测试桩与 `AgentEvent` 穷举匹配同步；不新增 IPC 命令、不改前端代码）。
- **不含**：
  - 不新增 Tauri 命令、运行期 `TurnFileSnapshotHook` 与 `SessionSlot::Rewinding`（归 [T-071](T-071-rewind-runtime-timestamps-and-ipc.md)）。
  - 不改前端类型、服务层与 UI（归 [T-071](T-071-rewind-runtime-timestamps-and-ipc.md) 与 [T-072](T-072-message-timestamps-copy-and-rewind-ui.md)）。
  - 不做 SQLite v4→v5 旧库迁移或兼容层（遵循发布前直接建新库原则）。

## 行为规格

1. **实时锚点与同源终态时间**：
   - `init_turn_state` 调用 `append_messages` 写入含 `Role::User` 的首批消息成功后，立即发出 `AgentEvent::UserMessagePersisted { session_id, message_id, turn_seq, created_at_ms }`（位于 `RunStarted` 之后、`StepStarted` 之前），`message_id` 等于已落盘的 `{session_id}:msg:{seq}`、`turn_seq` 等于 `seq`；空入参续跑不发出。
   - `TurnState` 分别追踪 `last_trace_persisted_at_ms`（`commit_step_trace` 与 `record_aborted_step` 写库成功时刷新）与 `last_assistant_msg_persisted_at_ms`（助手消息批 `append_messages` 写库成功时刷新）；所有终态分支发出的 `RunFinished.finished_at_ms` 严格按 `last_trace_persisted_at_ms.or(last_assistant_msg_persisted_at_ms).unwrap_or_else(now_unix_ms)` 计算，杜绝“助手消息落盘后轨迹写入失败”导致的实时与历史毫秒级撕裂。
2. **文件写前快照采集与上限保护**：
   - `tool-fs` 在 `file_write` / `file_edit` 通过全部沙箱校验、禁用模式与重解析点检测后、修改目标文件前采集原状：`Absent`、`Bytes(Vec<u8>)`（无损保留非 UTF-8 与换行符）、`Oversized { byte_len }`（覆盖已存在且超过 `2 MiB` 上限的文件时立即中止读取，防 OOM）。
   - `file_write` 同步收集 `create_missing_parents_safely` 本次实际新建的父目录列表 `created_parents`。
   - 仅当目标文件写入并 `flush()` 成功后才调用 `FileSnapshotRecorder::record_file_change`；失败、审批拒绝、写前取消或 `record_file_change` 前中止均不产生虚假快照；若 `record_file_change` 返回错误，向上返回 `CoreError` 不静默吞错。
3. **快照持久化去重与单事务截断**：
   - `file_snapshots` 建有 `ON DELETE CASCADE` 外键与 `UNIQUE (session_id, turn_seq, path_key)` 约束（`path_key` 剥离 Windows `\\?\` 且 Windows 下大小写折叠）；`append_file_snapshots` 使用 `INSERT OR IGNORE`，确保同轮同路径多次修改只留首次变更前原状。
   - `load_file_snapshots_from(session_id, from_turn_seq)` 返回 `turn_seq >= from_turn_seq` 并按 `turn_seq ASC, created_at_ms ASC, id ASC` 排序。
   - `rewind_session_to(session_id, from_seq, from_turn_seq)` 在单个 `BEGIN IMMEDIATE` 事务中验证会话存在（缺失返回 `CoreError::InvalidInput`），删除 `messages(seq >= from_seq)`、`traces(turn_seq >= from_turn_seq)`、`file_snapshots(turn_seq >= from_turn_seq)`，并用 `COALESCE` 重算 `sessions.updated_at_ms`（首轮清空三表后安全回落至 `sessions.created_at_ms`，绝不写入 `NULL`），返回最新 `SessionRecord`。
4. **两阶段安全磁盘还原原语（`crates/tool-fs/src/restore.rs`）**：
   - Phase 1（全量预检）：
     - 检验每条可还原目标不命中当前 `denied_path_patterns` 与硬拒绝路径；
     - `inside_workspace = true` 时从命中的允许根目录（`workspace_root` 或 `extra_allowed_roots`）向下逐级到最高现存祖先（含目标本身，如存在）检测符号链接/Windows 目录联接（reparse point）；
     - `inside_workspace = false` 时从文件系统根向下逐级到最高现存祖先（含目标本身，如存在）检测符号链接/Windows 目录联接；
     - 对最高现存祖先 `canonicalize` 并拼接尾部相对组件，校验最终规范路径与快照 `path_key` 一致；
     - 兼容父目录缺失：`Absent` 目标或父目录已不存在且现存祖先链安全时视为幂等通过；`Bytes` 父目录缺失时只要最高现存祖先安全即通过预检；目标为目录或重解析点时整体报错且零磁盘改动；`Oversized` 跳过不改盘。
   - Phase 2（内存备份 + 磁盘还原 + 安全空目录清理）：
     - 预读待修改/删除的现存目标至内存回滚缓冲；
     - `Bytes` 按需经 `create_missing_parents_safely` 安全重建父目录并复核后写回原字节；`Absent` 二次核验非重解析点后删除（已不存在幂等跳过）；`Oversized` 跳过；
     - 合并的 `created_parents` 按 `path_key` 去重并按路径组件深度**由深到浅**排序，逐层经 `symlink_metadata` + `is_symlink_or_reparse_link` 确认是真实普通目录后仅调用 `fs::remove_dir`（严禁 `remove_dir_all`），遇非空/不存在/重解析点静默跳过；
     - 中途任一步写/删失败时先尽力用内存缓冲回滚本批已改文件再返回错误。

## 验收项

| 项 | 期望 | check |
|---|---|---|
| 内核锚点、双字段终态时间与分层守卫 | `UserMessagePersisted` 精确携带 `id/seq/created_at_ms`，`RunFinished.finished_at_ms` 严格优先末条轨迹时间（含中止步与轨迹写失败回退），`agent-core` 无违禁依赖 | `cargo test -p agent-core` |
| Schema v5、同轮去重与首轮 `COALESCE` 事务回退 | `CURRENT_SCHEMA_VERSION == 5`，同轮同路径仅存首次快照，首轮截断清空三表后 `updated_at_ms` 安全回落 `created_at_ms` 且原子一致 | `cargo test -p storage-sqlite` |
| `tool-fs` 采集、区内外安全还原与目录联接防护 | 覆盖 `Absent`/`Bytes`(含非 UTF-8)/`Oversized`、父目录被手删的 `Absent` 幂等与 `Bytes` 重建、区内外祖先符号链接/目录联接拦截、`created_parents` 深度降序与重解析点跳过、依赖白名单通过 | `cargo test -p tool-fs` |
| 下游全仓同步编译与测试 | `approval-policy`、`context-budget`、`src-tauri` 全部 `Storage` 实现与 `AgentEvent` 穷举匹配编译且单测全绿 | `cargo test -p approval-policy; cargo test -p context-budget; cargo check -p zach-agent --tests` |
| PR 门禁 | 静态与相关域单测门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点

- 完整 DDL、SPI 签名与安全不变量见 [ADR-0023](../architecture/adr/0023-message-timestamps-and-session-rewind.md) 第 1～3 节。
- **单文件行数基线注意**：`crates/storage-sqlite/src/lib.rs` 生产代码受 `harness/arch-baseline.json` `949` 行棘轮约束，新增快照与截断 SQL 逻辑须放在新模块 `crates/storage-sqlite/src/snapshots.rs` 中；`tool-fs` 还原逻辑放于 `crates/tool-fs/src/restore.rs` 并维持顶部 `#![forbid(unsafe_code)]`。
- **路径与脱敏原语复用**：剥离 `\\?\`、大小写等价与匹配禁用路径模式须复用 `workspace_sandbox` 导出函数，遵守 `workspace_layering.rs` G-07 防复制守卫。

## 待澄清

- 无。
