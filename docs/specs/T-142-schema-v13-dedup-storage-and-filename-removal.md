---
status: todo
updated: 2026-12-13
task: T-142
---

# T-142：SQLite Schema v13、`ImageRef` 删旧字段、`Storage` SPI 收口与全链路去 `filename`

依据 [ADR-0031](../architecture/adr/0031-minimal-dedup-image-pipeline.md) 与 [ADR-0008](../architecture/adr/0008-sqlite-storage-schema-and-trace-redaction.md)；前置依赖 [T-141](T-141-attachment-url-cutover-and-drop-get-data.md)。

## 目标

升级 SQLite 至 Schema v13 极简两表重建、从 `ContentBlock::ImageRef` 删除旧字段、收口 `Storage` SPI 与 `InMemoryStorage`、落地两层零引用回收与 500 MiB LRU，并清除全链路残余 `filename`、`AttachmentOrigin` 与 `attachment_seq_counter`。

## 范围

- 做：
  - `crates/agent-core`：从 `ContentBlock::ImageRef` 删除 `attachment_id`、`seq_no`、`filename` 与 `sha256` 上的临时 `#[serde(default)]`（定稿 `{ sha256, media_type, byte_size, width, height }`）；删除 `AttachmentOrigin`、`AttachmentContent`、`MAX_ATTACHMENT_FILENAME_CHARS`、`sanitize_attachment_filename`、`Storage::list_session_attachments` 与 `Storage::load_attachment`；简化 `NewAttachment { media_type, bytes }`、`ValidatedAttachment`、`SessionAttachmentRecord { sha256, media_type, byte_size, width, height, created_at_ms }` 与 `NoopStorage`，同步更新构造二者的 `runtime/tool_image_ext.rs` 与 `tests/common/mocks.rs`。同步收口 `crates/context-manager` 与三家 `crates/provider-*/src/encode.rs`（`unhydrated_image_ref_error(sha256)`）。
  - `crates/storage-sqlite`：
    - `schema.rs` 升至 `CURRENT_SCHEMA_VERSION = 13`（直接删库重建，零迁移兼容）：`sessions` 移除 `attachment_seq_counter`；`session_attachments` 收敛为 `(session_id, message_seq, sha256)`（`PRIMARY KEY (session_id, message_seq, sha256)`，外键 `session_id REFERENCES sessions(id) ON DELETE CASCADE`、`sha256 REFERENCES attachment_blobs(sha256)`，删除 `id`/`origin`/`seq_no`/`filename`/复合 `CHECK`）；
    - `attachments.rs` 使用 `INSERT OR IGNORE INTO session_attachments` 实现同消息重复图安全入库与跨会话/跨来源 `SHA-256` 全局单份去重；
    - `attachment_cleanup.rs` 收敛为 2 层与启动孤儿清扫：① `delete_session`/`rewind_session` 立即删关联行并先删子行再回收零引用 `attachment_blobs` 与磁盘文件；② 启动异步执行 `500 MiB` 配额 LRU（跳过 `running_session_ids`，按 `sessions.updated_at_ms ASC` 删最旧会话关联行并回收零引用 blob）+ 清扫 `.tmp` 与孤儿文件；
    - `sessions.rs` 与 `snapshots.rs` 删除 `attachment_seq_counter` 读写与回退重算。
  - `crates/agent-runtime`：`memory_storage/*` 与 Schema v13 精确对拍；`image_intake.rs`、`turn_runner.rs` 与 `prep.rs` 移除 `NewAttachment.filename` 与 `sanitize_attachment_filename` 调用；将 `attachment_ops.rs` 剩余的 `ChatRuntime::cleanup_attachments_now` 与 `ChatRuntime::intake_image_files` 收拢至 `image_intake.rs`（保持 `ChatRuntime` 方法签名与 `src-tauri` 调用不变）后再删除 `attachment_ops.rs`。
  - `crates/runtime-dto/src/attachments.rs`、`src/types/ipc-chat.generated.ts`、`src/types/ui-chat.ts`、`src/features/chat/attachments/{image-attachments.ts, use-composer-attachments.ts}`、`src/features/chat/state/use-chat-stream-runner.ts` 与测试/mock（含 `image-attachments.test.{ts,tsx}`、`use-chat-stream-runner.test.tsx`、`src/test/tauri-mock/session-stream.ts`）：从 `ImageAttachmentInput` 与 `PickedImageFileDto` 移除 `filename` 并执行 `bun run ipc:sync`；移除 `image-attachments.ts` 的 `alignFilenameExtension`、`makePending` 与错误提示中的 `filename`（保留 `#253` 基于 `naturalWidth`/`naturalHeight` 的 EXIF 方向缩放及对应单测）与 `PendingImageAttachment.filename` / mock 残余 `filename`（零 React JSX 修改）。
  - 完成后更新文档状态：将 `docs/architecture/adr/0030-multimodal-image-attachments-and-retention.md` 标为 `superseded`，将 `ADR-0031` 标为 `accepted`，并将执行计划移至 `docs/exec-plans/completed/`。
- 不做：
  - 不编写 v12 -> v13 数据迁移逻辑；不修改 React UI 视觉布局。

## 行为规格

1. **Schema v13 单轨去重与同消息重复引安全**：
   - 给定用户上传与 `read` 工具读到相同字节图片或同条消息附带两份相同图片，那么 `attachment_blobs` 与 `attachments/{sha256}.{ext}` 全局仅存一份，`session_attachments` 按 `(session_id, message_seq, sha256)` 去重入库不报错，且 `append_messages`/`append_traces` 仍拒绝内联 Base64。
2. **两层零引用回收、500 MiB LRU 与旧库拒开**：
   - 给定 A/B 两会话共用同一 `sha256`，删除或回退 A 时 B 仍保留原件，待 B 也释放或被 `sessions.updated_at_ms ASC` 500 MiB LRU（跳过运行中会话）淘汰后立即回收零引用 blob 与磁盘文件并清扫 `.tmp`/孤儿文件；打开 `user_version != 13` 的旧库文件直接拒绝且不改写原文件。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `storage-sqlite` Schema v13（去重、外键、级联/回退回收、LRU 跳过运行中会话、孤儿清扫、旧库拒开）与 `agent-runtime` 对拍全绿 | `cargo test -p storage-sqlite`; `cargo test -p agent-runtime` |
| A2 | `agent-core`、`context-manager`、三家 `provider-*`、`runtime-dto --features ts-export`、`src-tauri`、`bun run ipc:check`、前端（含 EXIF 方向缩放单测）与全仓门禁通过 | `cargo test -p agent-core -p context-manager -p provider-anthropic -p provider-openai-chat -p provider-openai-responses -p zach-agent`; `cargo test -p runtime-dto --features ts-export`; `bun run ipc:check`; `bun run test`; `bun run typecheck`; `python harness/bin/hx.py gate` |

## 设计要点

- 待所有旧字段、旧 SPI 与 `filename` 同步清除后再收尾 ADR-0030 为 `superseded`，确保迁移前后的单轨收口一次成形、不遗留任何无用字段或空壳模块。

## 待澄清

无。
