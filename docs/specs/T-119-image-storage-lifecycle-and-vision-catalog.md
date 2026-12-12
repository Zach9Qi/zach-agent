---
status: todo
updated: 2026-12-12
task: T-119
---

# T-119：图片存储生命周期、纯 Rust 魔数校验与视觉模型目录契约

依据 [ADR-0030](../architecture/adr/0030-multimodal-image-attachments-and-retention.md)、[ADR-0008](../architecture/adr/0008-sqlite-storage-schema-and-trace-redaction.md) 与 [ADR-0027](../architecture/adr/0027-model-catalog-and-provider-overrides.md)。

## 目标

建成多模态图片附件的纯 Rust 校验与清洗原语、`Storage` SPI（含默认不支持实现）、SQLite Schema v10 内容寻址持久化与 4 重防膨胀回收、`InMemoryStorage` 对拍实现，以及 `attachmentRetentionDays` 与 `supportsVision` 模型能力目录契约。

## 范围

- 做：
  - `agent-core`：定义共享常量 `MAX_IMAGE_FILE_BYTES`（`5 MiB`，同步让 [crates/tool-fs/src/read.rs](../../crates/tool-fs/src/read.rs) 复用并纳入 `anti_copy_and_guards.rs` 唯一常量守卫）、`MAX_IMAGES_PER_MESSAGE`（`10`）、`MAX_RAW_IMAGE_INTAKE_BYTES`（`20 MiB`）；新增纯 Rust 魔数与文件头 `(width, height)` 解析及 `sanitize_attachment_filename` 清洗函数；扩展附件记录结构与 `Storage` SPI（新增方法在 trait 上提供明确报错的默认实现，由 `SqliteStorage`、`InMemoryStorage` 与 `NoopStorage` 覆写，不波及无关测试桩）。
  - `storage-sqlite`：Schema 升至 `CURRENT_SCHEMA_VERSION = 10`（`attachment_blobs`、`session_attachments`）；SHA-256 内容寻址落盘 `<db_dir>/attachments/<sha256>.<ext>`（先 `.tmp` 后原子重命名，`open_in_memory` 走内存映射）；实现原子用户消息+附件写入、`delete_session` 级联回收、`rewind_session_to` 同事务裁剪回收，以及 TTL + `500 MiB` LRU + 孤儿/`.tmp` 清理。
  - `agent-runtime`：`InMemoryStorage` 完整实现新 `Storage` 附件与清理方法，在 `memory_storage_parity` 补齐对拍测试。
  - `runtime-config` / `runtime-dto` / `scripts`：`AppSettingsConfig` 与 `LoadedAppSettingsConfig` 新增 `attachmentRetentionDays`（默认 `30`，校验 `0..=365`，磁盘加载越界仅单字段回落 `30`）；`CatalogModelSpec`、`ModelOverrideConfig`、`ModelOverrideDto`、`ResolvedModelMetaDto` 新增 `supports_vision: Option<bool>`（全部 `#[serde(default, skip_serializing_if = "Option::is_none")]` + `#[ts(optional)]`，严禁序列化 `null`）；同步更新 `ModelOverrideDto::is_empty` 与 `ModelOverrideConfig::is_empty`；扩展 `scripts/sync-model-catalog.ts`、`scripts/model-catalog-overrides.json` 并同步生成目录与 `src/types/ipc-provider.generated.ts`。
- 不做：
  - 不修改 `ContentBlock` 枚举新增 `ImageRef` 变体（延后至 [T-120](T-120-image-anchoring-rehydration-and-ipc.md) 与 `context-manager`、三协议适配器及运行期水化同批落地）。
  - 不新增 `get_attachment_data` / `pick_image_files` / `watch_image_drops` / `set_attachment_retention_days` Tauri 命令及 `SendMessageInput` 附件载荷（归 [T-120](T-120-image-anchoring-rehydration-and-ipc.md)）。
  - 不修改任何前端界面组件（归 [T-121](T-121-chat-image-composer-and-reference-ui.md)）。

## 行为规格

1. **纯 Rust 图像校验、文件名清洗与 `Storage` SPI（`agent-core`）**：
   - 不新增外部依赖（维持 `futures-core`/`serde`/`serde_json`）：验证魔数仅放行 `image/png`、`image/jpeg`、`image/webp`、`image/gif`，解析精确非零 `(width, height)`；强制入库单图 `<= MAX_IMAGE_FILE_BYTES`（`5 MiB`）、单消息 `<= 10` 张；伪造扩展名、坏头或尺寸为 0 立即返回 `CoreError::InvalidInput`。
   - `sanitize_attachment_filename` 剥离路径前缀（`/` 与 `\`）、移除控制字符与 `[` `]` `|`、按 UTF-8 边界截断至 `<= 128` 字符、空白时回退 `image.<ext>`。
   - `Storage` 新增带默认报错实现的方法：原子写入用户消息与附件 `persist_user_message_with_attachments(session_id, attachments, created_at_ms, build_message: Box<dyn FnOnce(&[SessionAttachmentRecord]) -> Message + Send>) -> BoxFuture<'_, Result<(StoredMessage, Vec<SessionAttachmentRecord>), CoreError>>`（`'static` 回调以兼容 `SqliteStorage::run_blocking` 的 `spawn_blocking` 约束，保持 `Storage` 对象安全；单事务内按空历史 `next_seq = 0` / 否则 `MAX(seq) + 1` 计算消息序号并分配连续 `seq_no = COALESCE(MAX(seq_no), 0) + 1`，与既有 [messages.rs](../../crates/storage-sqlite/src/messages.rs) 保持一致直接序列化写入 `messages.message_json`、不对用户正文做不对称 `security-redact`，仅对附件文件名执行 `sanitize_attachment_filename` 清洗）、列举会话附件、加载单个附件状态/字节、执行统一清理 `cleanup_attachments(retention_days, max_total_bytes, running_session_ids, now_ms)`。
2. **Schema v10 与内容寻址存储（`storage-sqlite`）**：
   - 发布前不做迁移，`CURRENT_SCHEMA_VERSION = 10`，非 `0/10` 数据库直接报错拒绝打开。
   - `attachment_blobs(sha256 PRIMARY KEY, media_type, byte_size, width, height, created_at_ms)` 与 `session_attachments(id PRIMARY KEY, session_id NOT NULL REFERENCES sessions(id) ON DELETE CASCADE, seq_no, message_seq, sha256 NOT NULL, filename, media_type, byte_size, width, height, created_at_ms, expired_at_ms)`，附 `UNIQUE(session_id, seq_no)` 与索引；`sha256` 不设 `ON DELETE CASCADE` 外键以保留墓碑。
   - 同 `sha256` 跨会话或跨消息仅写一份磁盘原件；原子事务保证用户消息与 `session_attachments` 同时落盘或同时失败。
3. **4 重清理闭环与墓碑语义（`storage-sqlite` + `InMemoryStorage`）**：
   - **闭环 ①（会话删除）**：`delete_session` 级联删除 `session_attachments` 并回收零活跃引用 `attachment_blobs` 与磁盘文件。
   - **闭环 ②（回退裁剪）**：`rewind_session_to` 同事务删除 `message_seq >= from_seq` 附件并回收零活跃引用 blob 与文件；后续发图按剩余最大 `seq_no + 1` 续编。
   - **闭环 ③（启动 TTL）**：`retention_days > 0` 时对 `now_ms - sessions.updated_at_ms > retention_days * 86_400_000` 且不在 `running_session_ids` 的会话附件写 `expired_at_ms` 并回收无引用原件；`retention_days == 0` 跳过时间过期。
   - **闭环 ④（500 MiB LRU 与孤儿清理）**：活跃 blob 总字节超 `500 MiB` 时，按 `sessions.updated_at_ms ASC` 逐会话淘汰非运行会话原件并写墓碑至上限内；同步清扫 `attachments/` 下无活跃数据库记录的孤儿文件与残留 `.tmp`。
4. **设置容错与视觉能力目录（`runtime-config` / `runtime-dto` / `scripts`）**：
   - `AppSettingsConfig.attachment_retention_days` 默认 `30`，写盘校验 `0..=365`；`LoadedAppSettingsConfig` 加载期单字段越界回落 `30` 且不重置同文件其余有效设置。
   - `scripts/sync-model-catalog.ts` 从 `models.dev` `modalities.input` 与 OpenRouter `architecture.input_modalities` 判定是否含 `"image"`：明确含则写 `supportsVision: true`，明确有输入模态数组且不含则写 `supportsVision: false`，缺失输入模态元数据时省略该字段（不误写 `false` 也不序列化 `null`）。
   - `ModelOverrideDto::is_empty` 与 `ModelOverrideConfig::is_empty` 纳入 `supports_vision.is_none()` 判空；同步生成 `crates/runtime-config/data/model-catalog.generated.json` 与 `src/types/ipc-provider.generated.ts`。

## 验收项

遵循 [测试策略](../quality/testing-strategy.md) 单一归属层原则：

| # | 验收标准 | 检验方式 |
|---|---|---|
| 1 | 4 种图像魔数与精确尺寸解析、文件名注入清洗、超 `5 MiB`/超 `10` 张拒绝、`tool-fs` 复用 `agent_core::MAX_IMAGE_FILE_BYTES` 与 `agent-core` 零新增依赖均通过 | `cargo test -p agent-core -p tool-fs` |
| 2 | SQLite Schema v10、空会话 `seq = 0` 原子落盘、SHA-256 去重、单调 `#N`、`delete_session`/`rewind_session_to` 回收、TTL/500MiB LRU 墓碑与孤儿文件清理通过 | `cargo test -p storage-sqlite` |
| 3 | `InMemoryStorage` 与 `SqliteStorage` 附件原子落盘、回退裁剪及清理行为 100% 对拍一致 | `cargo test -p agent-runtime memory_storage_parity` |
| 4 | `attachmentRetentionDays` 校验与单字段容错、仅设 `supportsVision: false` 时 `is_empty() == false`、零 JSON `null`、`catalog:check` 与 `ipc:check` 全绿 | `cargo test -p runtime-config`; `cargo test -p runtime-dto --features ts-export`; `bun run catalog:check`; `bun run ipc:check` |
| 5 | 全工作区依赖分层白名单、`MAX_IMAGE_FILE_BYTES` 唯一常量守卫与门禁全绿 | `cargo test -p zach-agent --test integration workspace_layering`; `cargo test -p zach-agent --test integration layering`; `python harness/bin/hx.py gate` |

## 设计要点

- 严控单 PR 生产代码 `<= 800` 行、变更文件 `<= 25` 个：`Storage` 新增方法提供默认不支持实现，避免修改 10 个无关测试桩文件；图像校验与清洗集中于 `agent-core/src/ir/image.rs`。
- `storage-sqlite` 复用 `Cargo.lock` 已有 `sha2`，并在 `SqliteStorage::run_blocking` 串行互斥内协调磁盘写/删与事务，防止文件竞态；不向 `runtime-dto` 或 `runtime-config` 添加白名单外依赖。

## 待澄清

无。
