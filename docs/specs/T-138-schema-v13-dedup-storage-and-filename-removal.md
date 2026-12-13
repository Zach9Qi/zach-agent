---
status: todo
updated: 2026-12-13
task: T-138
---

# T-138：SQLite Schema v13、`ImageRef` 定稿、`Storage` SPI 收口与清除 `filename`

依据 [ADR-0031](../architecture/adr/0031-minimal-dedup-image-pipeline.md) 与 [ADR-0008](../architecture/adr/0008-sqlite-storage-schema-and-trace-redaction.md)；前置依赖 [T-137](T-137-attachment-url-cutover-and-drop-get-data.md)。

## 目标

完成 SQLite Schema v13 极简两表重建、同步从 `ContentBlock::ImageRef` 移除旧字段（定稿为 `{ sha256, media_type, byte_size, width, height }`）、收口 `Storage` SPI 与 `InMemoryStorage`、两层引用回收 + 500 MiB LRU 与孤儿清扫，并彻底移除全链路残余 `filename`、`AttachmentOrigin` 与 `attachment_seq_counter`。

## 范围

- 做：
  - `crates/agent-core`：将 `ContentBlock::ImageRef` 定稿为 `{ sha256, media_type, byte_size, width, height }`（移除 `attachment_id`/`seq_no`/`filename`），同步收口 `context-manager` 与三家 `provider-*/src/encode.rs`；删除 `AttachmentOrigin`、`AttachmentContent`、`MAX_ATTACHMENT_FILENAME_CHARS`、`sanitize_attachment_filename`、`Storage::list_session_attachments` 与 `Storage::load_attachment`；简化 `NewAttachment { media_type, bytes }`、`ValidatedAttachment`（无 `filename`）、`SessionAttachmentRecord { sha256, media_type, byte_size, width, height, created_at_ms }` 与 `NoopStorage`。
  - `crates/storage-sqlite`：
    - `schema.rs` 升至 `CURRENT_SCHEMA_VERSION = 13`（发布前直接删库重建，零迁移兼容代码）：`sessions` 移除 `attachment_seq_counter`；`session_attachments` 收敛为 `(session_id, message_seq, sha256)`（`PRIMARY KEY (session_id, message_seq, sha256)`，外键 `session_id REFERENCES sessions(id) ON DELETE CASCADE`、`sha256 REFERENCES attachment_blobs(sha256)`，删 `id`、`origin`、`seq_no`、`filename` 与复合 `CHECK`）；
    - `attachments.rs` 使用 `INSERT OR IGNORE INTO session_attachments` 实现同消息重复图安全入库与跨会话/跨来源 `SHA-256` 全局单份去重；
    - `attachment_cleanup.rs` 收敛为 2 层与启动孤儿清扫：① `delete_session` / `rewind_session` 立即删关联引用行并回收零引用 blob 与磁盘文件；② 启动异步执行 `500 MiB` 配额 LRU（跳过 `running_session_ids`，按 `sessions.updated_at_ms ASC` 删最旧会话关联行并先删子行再回收零引用 `attachment_blobs` 与文件）+ 清扫 `.tmp` 与孤儿磁盘文件；
    - `sessions.rs` 与 `snapshots.rs` 移除 `attachment_seq_counter` 读写与回退重算。
  - `crates/agent-runtime`：`memory_storage/*` 与 Schema v13 精确对拍；`turn_runner.rs`、`prep.rs`、`session_ops.rs`、`image_intake.rs` 删除 `first_attachment_name`（纯图片首轮新会话标题回退 `"图片消息"`）、`NewAttachment.filename` 与 `sanitize_attachment_filename` 调用；移除 `attachment_ops.rs` 空壳（`pick_image_files` 由 `image_intake` / `commands.rs` 直接承载）。
  - `crates/runtime-dto/src/attachments.rs`、`src/types/ipc-chat.generated.ts`、`src/services/`、`src/types/ui-chat.ts`、`src/features/chat/attachments/image-attachments.ts`、`use-composer-attachments.ts`、`use-chat-stream-runner.ts` 与测试/mock（含 `image-attachments.test.{ts,tsx}`、`use-chat-stream-runner.test.tsx`、`src/test/tauri-mock/session-stream.ts`）：从 `ImageAttachmentInput`、`PickedImageFileDto`、`PendingImageAttachment`、`makePending` 与校验错误文案中彻底清除 `filename`，执行 `bun run ipc:sync`（零 React JSX 修改）。
  - 完成后更新 ADR 状态与执行计划归档（将 ADR-0030 改为 `superseded`、ADR-0031 改为 `accepted`，并将执行计划移至 `docs/exec-plans/completed/`）。
- 不做：
  - 不编写 v12 -> v13 数据迁移逻辑；不修改 UI 布局样式。

## 行为规格

1. **Schema v13 单轨去重与同消息重复引安全**：
   - 给定用户上传与 `read` 工具读到同一张图片（相同字节）或同条消息附带两份同图，那么 `attachment_blobs` 与磁盘 `attachments/{sha256}.{ext}` 全局仅存一份，`session_attachments` 按 `(session_id, message_seq, sha256)` 去重入库不报错，且 `append_messages`/`append_traces` 仍拒绝任何内联 Base64。
2. **两层精确回收与外键安全**：
   - 给定 A/B 两会话共同引用同一 `sha256`，当删除或回退 A 时，A 的关联行删除但 B 仍在用故原件保留；当 B 也被删除、回退或被 500 MiB LRU（按 `sessions.updated_at_ms ASC` 跳过运行中会话）淘汰时，立即回收零引用 `attachment_blobs` 与磁盘文件；启动清理同步清除 `.tmp` 与孤儿文件。
3. **无迁移重建约束**：
   - 给定打开旧版（`user_version != 13`）数据库文件，那么 `SqliteStorage::open` 拒绝打开且不改写原文件。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `storage-sqlite` Schema v13、重复图入库、级联/回退回收、LRU 跳过运行中会话与孤儿清扫及 `InMemoryStorage` 对拍通过 | `cargo test -p storage-sqlite`; `cargo test -p agent-runtime` |
| A2 | `agent-core`、`context-manager`、三协议、`runtime-dto --features ts-export`、`src-tauri` 集成测试、`bun run ipc:check`、前端单测/类型/lint 与全仓门禁通过 | `cargo test -p agent-core -p context-manager -p provider-anthropic -p provider-openai-chat -p provider-openai-responses`; `cargo test -p runtime-dto --features ts-export`; `cargo test -p zach-agent`; `bun run ipc:check`; `bun run test`; `bun run typecheck`; `python harness/bin/hx.py gate` |

## 设计要点

- `session_attachments` 的 `PRIMARY KEY (session_id, message_seq, sha256)` 配合 `INSERT OR IGNORE` 既满足多会话/多消息/工具来源的引用计数，又确保 `delete_session` 级联与 `rewind_session` 按 `message_seq >= target_seq` 删引用时绝不误删早先消息仍持有的同内容图片。

## 待澄清

无。
