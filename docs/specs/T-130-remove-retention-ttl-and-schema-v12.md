---
status: done
updated: 2026-12-13
task: T-130
---

# T-130：移除按天保留期设置、Schema v12 统一媒体底座与缺失态适配

依据 [ADR-0030](../architecture/adr/0030-multimodal-image-attachments-and-retention.md)、[ADR-0008](../architecture/adr/0008-sqlite-storage-schema-and-trace-redaction.md) 与 [ADR-0010](../architecture/adr/0010-tauri-ipc-streaming-and-window-shell.md)；前置依赖 [T-129](T-129-tool-read-magic-openai-and-micro-prune.md)。

## 目标

端到端移除按天 TTL、`expired_at_ms` 显式墓碑与设置页保留期开关，将 IPC 命令收敛至 39 项并二态化 `AttachmentDataDto`，同时将 SQLite 升级至 Schema v12（统一 `origin`、防碰撞 `attachment_seq_counter`、先 `tool` 后 `user` 500 MiB LRU 与 Mark-and-Sweep）并适配前端历史缺失降级态。

## 范围

- 做：
  - `runtime-config`：移除 `attachmentRetentionDays`、默认常量、校验函数与加载单字段容错分支。
  - `agent-core`：新增 `AttachmentOrigin { User, Tool }`；`SessionAttachmentRecord` 改为 `origin` + `seq_no: Option<u32>` 并移除 `expired_at_ms`；`AttachmentContent` 简化为二态（`Active` | `Missing`）；`AttachmentCleanupReport` 改为 `deleted_attachments`；`ContentBlock::ImageRef` 增 `byte_size: u64`、`width: u32`、`height: u32`（`#[serde(default)]`，同步全仓字面量如 `ir_capability.rs`、`react_loop.rs` 等）；`Storage` 新增 `persist_tool_attachment`（带默认不支持实现）并精简 `cleanup_attachments(max_total_bytes, running_session_ids)`（同步 `NoopStorage`）。
  - `storage-sqlite`：Schema 升至 `CURRENT_SCHEMA_VERSION = 12`（`sessions.attachment_seq_counter`、`session_attachments.origin` 与 `seq_no` CHECK、移除 `expired_at_ms`）；实现 `persist_tool_attachment`；`cleanup_attachments` 跳过运行中会话，按 `updated_at_ms ASC` 同级先 `tool` 后 `user` 直接删除引用/零引用 blob 与磁盘文件（不重置 `attachment_seq_counter`）并执行 Mark-and-Sweep；`delete_session` 级联与 `rewind_session_to`（删除 `message_seq >= from_seq` 两类引用并重算 `attachment_seq_counter`）同事务回收 blob。
  - `runtime-dto` & `src-tauri`：移除 `SetAttachmentRetentionDaysInput`、`set_attachment_retention_days`（40 -> 39 命令）、`RuntimeStatusDto.attachmentRetentionDays`、`SessionAttachmentDto.expiredAtMs` 与 `AttachmentDataStatusDto::Expired`；同步 `build.rs`、`commands.rs`、`lib.rs`、`capabilities/default.json`、自动生成权限、`config_contract.rs`、`ipc_contract/`、`session-ipc-golden.json` 及 `bun run ipc:sync`。
  - `agent-runtime`：`InMemoryStorage` 与 `memory_storage_parity` 100% 对拍；更新 `prep.rs`（`resolve_reattached_attachments` 在 `supports_vision == Some(false)` 时调用 `load_attachment` 判定活跃状态）、`attachment_ops.rs`（`get_attachment_data` 当 `load_attachment` 返回 `None` 时回查会话消息历史，命中返回 `{ status: "missing" }`，跨会话或未知 ID 仍返回 `InvalidInput`）、`profile_ops.rs`、`session_projection.rs`（LRU 删除引用后仍从用户 `ImageRef` 重建 `SessionAttachmentDto`）及 `image_intake_and_hydration.rs`、`image_hydration.rs`（`Expired` 文案收敛为 `"local image cleaned up or missing"`）。
  - `src/`：移除 `AttachmentRetentionGroup.tsx` 及 `SettingsView.tsx`、`settings-index.ts`、`services/settings.ts`、`use-runtime-settings.ts`、`tauri-mock` 相关条目；`AttachmentViews.tsx` 与 `image-attachments.ts` 移除 `expiredAtMs` 分支并适配 `"active" | "missing"` 历史气泡与灯箱降级态（遵守 [tokens.md](../design/tokens.md) 与 [anti-patterns.md](../design/anti-patterns.md)）。
- 不做：
  - 不切换 `tool-fs/src/read.rs` 为 `LocalFile`、不禁用 `messages`/`traces`/`ToolOutputDto` 的 `Base64`（归 [T-131](T-131-tool-image-externalization-hydration-zero-base64.md)）。

## 行为规格

1. **配置与 IPC 精简（39 命令）**：
   - `RuntimeStatusDto` 不再含 `attachmentRetentionDays`；`SessionAttachmentDto` 不再含 `expiredAtMs`；`AttachmentDataDto.status` 仅允许 `"active" | "missing"`；设置页移除保留期分组及检索词，无死导出或死 mock 路由。
2. **Schema v12 统一媒体表、防碰撞序号与三级静默清理**：
   - `session_attachments` 同时承载 `origin = 'user'`（`seq_no >= 1` 单调唯一）与 `origin = 'tool'`（`seq_no = NULL`，不占 `#N`）。
   - LRU 按 `sessions.updated_at_ms ASC` 优先删 `origin = 'tool'` 再删 `origin = 'user'`，直接删引用行与零引用 blob/文件而不改 `sessions.attachment_seq_counter`；后续发用户图按 `attachment_seq_counter + 1` 续编；`rewind_session_to` 裁剪后重算 `attachment_seq_counter`。
3. **LRU 清理后的历史投影、跨会话鉴权与前端缺失态**：
   - 历史用户图即使已被 LRU 删除 `session_attachments` 行，`get_session_detail` 仍还原气泡附件元数据；`get_attachment_data` 确认属于本会话历史后返回 `{ status: "missing" }`，跨会话越权仍返回 `InvalidInput`；前端气泡与灯箱统一展示“已清理或缺失”降级态。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `runtime-config`、`runtime-dto --features ts-export` 与 `bun run ipc:check`（零 `null`、零漂移）通过 | `cargo test -p runtime-config`; `cargo test -p runtime-dto --features ts-export`; `bun run ipc:check` |
| A2 | Schema v12、LRU 先 `tool` 后 `user`、`attachment_seq_counter` 防碰撞、回退与孤儿清扫及 `InMemoryStorage` 对拍通过 | `cargo test -p storage-sqlite`; `cargo test -p agent-runtime` |
| A3 | 39 项命令配置契约与 IPC 黄金契约通过 | `cargo test -p zach-agent --test integration config_contract`; `cargo test -p zach-agent --test integration ipc_contract` |
| A4 | 前端单测、类型检查、ESLint（含 `design-guard`）、全仓门禁通过，且内置浏览器亮/暗双模式核验设置页移除与缺失降级气泡/灯箱无回归 | `bun run test`; `bun run typecheck`; `bun run lint`; `python harness/bin/hx.py gate` |

## 设计要点

- 在 `T-130` 一次性跨 Config/Storage/IPC/UI 移除 `attachmentRetentionDays` 与 `expired_at_ms`，彻底避免中间态产生失效假开关；`sessions.attachment_seq_counter` 仅驻留存储层内部以保 `SessionRecord` 简洁。

## 待澄清

无。
