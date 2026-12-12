---
status: todo
updated: 2026-12-12
task: T-119
---

# T-119：图片存储生命周期、纯 Rust 魔数校验与视觉模型目录契约

依据 [ADR-0030](../architecture/adr/0030-multimodal-image-attachments-and-retention.md)、[ADR-0008](../architecture/adr/0008-sqlite-storage-schema-and-trace-redaction.md) 与 [ADR-0027](../architecture/adr/0027-model-catalog-and-provider-overrides.md)。

## 目标

建成多模态图片附件的底层数据契约、纯 Rust 校验、SQLite Schema v10 内容寻址持久化、4 重防膨胀清理闭环与 `supportsVision` 模型能力目录，并保持 `InMemoryStorage` 与 `SqliteStorage` 行为对拍一致，为上层运行期水化与 IPC 接线提供可独立验证的基础设施。

## 范围

- 做：
  - `agent-core`：纯 Rust 魔数与文件头尺寸校验模块、附件记录结构及 `Storage` SPI 方法扩展；同步 `NoopStorage` 与受影响工作区测试桩实现（禁止 `todo!()` / `unimplemented!()`）。
  - `storage-sqlite`：Schema 升至 `CURRENT_SCHEMA_VERSION = 10`（`attachment_blobs`、`session_attachments`）；SHA-256 内容寻址落盘 `<db_dir>/attachments/<sha256>.<ext>`（`open_in_memory` 走内存映射）；`delete_session` 级联回收、`rewind_session_to` 裁剪回收、TTL + `500 MiB` LRU + 孤儿/临时文件清理。
  - `agent-runtime`：`InMemoryStorage` 完整实现附件存储与 4 重清理并在 `memory_storage_parity` 补对拍测试。
  - `runtime-config` / `runtime-dto` / `scripts`：`AppSettingsConfig.attachmentRetentionDays`（默认 `30`，允许 `0..=365`）；`CatalogModelSpec` / `ModelOverrideDto` / `ResolvedModelMetaDto` 新增 `supportsVision: Option<bool>`；扩展 `scripts/sync-model-catalog.ts`、`scripts/model-catalog-overrides.json` 并重生成目录与 `ipc-provider.generated.ts`。
- 不做：
  - 不修改 `ContentBlock` 枚举新增 `ImageRef` 变体（延后至 [T-120](T-120-image-anchoring-rehydration-and-ipc.md) 与 `context-manager`、三协议适配器及 `ts_export.rs` 的穷举匹配同批落地，避免跨 crate 占位分支与重复改文件）。
  - 不新增 `get_attachment_data` / `read_image_file` / `set_attachment_retention_days` Tauri 命令及 `SendMessageInput` 附件上传（归 [T-120](T-120-image-anchoring-rehydration-and-ipc.md)）。
  - 不实现 `ImageHydrationHook`、三协议水化编码与 `context-manager` 摘要调整（归 [T-120](T-120-image-anchoring-rehydration-and-ipc.md)）。
  - 不修改任何前端界面组件（归 [T-121](T-121-chat-image-composer-and-reference-ui.md)）。

## 行为规格

1. **纯 Rust 图像校验与附件 `Storage` SPI（`agent-core`）**：
   - 新增独立图像字节校验模块（不引入新外部 crate，保持仅 `futures-core`、`serde`、`serde_json`）：验证魔数仅允许 `image/png`、`image/jpeg`、`image/webp`、`image/gif`，解析精确 `(width, height)`；强制单图 `<= 5 MiB`（与 [crates/tool-fs/src/read.rs](../../crates/tool-fs/src/read.rs) `MAX_IMAGE_FILE_BYTES` 保持同值）、单消息 `<= 10` 张，尺寸为 0 或头损坏立即返回校验失败。
   - 扩展附件记录结构（`NewImageAttachmentInput`、`SessionAttachmentRecord`、`LoadedAttachment`、`AttachmentCleanupReport`）与 `Storage` SPI（保存并分配 `#N`、列举会话附件、加载原件或墓碑状态、按 `message_seq` 回滚附件、执行保留期与配额清理）。
2. **Schema v10 与内容寻址磁盘存储（`storage-sqlite`）**：
   - 首个正式版本前不设迁移，`CURRENT_SCHEMA_VERSION` 由 `9` 升至 `10`，非 `0/10` 数据库直接报错拒绝打开。
   - `attachment_blobs` 记录 `sha256` 主键、`media_type`、`byte_size`、`width`、`height`、`created_at_ms`；`session_attachments` 含 `id`、`session_id (REFERENCES sessions(id) ON DELETE CASCADE)`、`seq_no`、`message_seq`、`sha256`、`filename`、`media_type`、`byte_size`、`width`、`height`、`created_at_ms`、`expired_at_ms` 与 `UNIQUE(session_id, seq_no)`。
   - 同 `sha256` 跨会话或跨消息仅存一份磁盘原件 `<db_dir>/attachments/<sha256>.<ext>`；写入经 `.tmp` 落盘后原子重命名。
   - `save_session_attachments` 在写入前计算现有会话 `COALESCE(MAX(seq_no), 0) + 1`，按序分配连续不重置的 `seq_no`（回退后仍按保留附件最大序号续编）。
3. **4 重清理闭环与墓碑语义（`storage-sqlite` + `InMemoryStorage`）**：
   - `session_attachments.sha256` 不设 `ON DELETE CASCADE` 外键；原件淘汰或过期时删除不再被任何未过期记录引用的 `attachment_blobs` 与磁盘文件，并在对应 `session_attachments` 行写入 `expired_at_ms`。
   - **闭环 ①（会话删除）**：`delete_session` 触发级联删除 `session_attachments` 后回收零活跃引用 blob 与文件。
   - **闭环 ②（回退裁剪）**：`rewind_session_to` 在同事务删除 `message_seq >= from_seq` 的附件记录，并回收零活跃引用 blob 与文件。
   - **闭环 ③（启动 TTL）**：`cleanup_attachments(retention_days, max_total_bytes, running_session_ids, now_ms)` 对 `retention_days > 0` 且 `now_ms - sessions.updated_at_ms > retention_days * 86_400_000` 的非运行会话附件写入 `expired_at_ms` 并回收无引用的 blob 与文件；`retention_days == 0` 时不做基于时间的过期。
   - **闭环 ④（500 MiB LRU 与孤儿清理）**：当活跃 blob 总字节超过 `500 MiB` 时，按 `sessions.updated_at_ms ASC` 逐会话淘汰非运行会话原件并写墓碑直到总字节回落至上限内；同步清扫 `attachments/` 目录下无数据库活跃记录的孤儿文件及残留 `.tmp` 临时文件。
4. **设置与视觉能力目录（`runtime-config` / `runtime-dto` / `scripts`）**：
   - `AppSettingsConfig` 新增 `attachmentRetentionDays: u32`（默认值 `30`，允许范围 `0..=365`，越界配置在保存/校验时返回配置错误）。
   - `scripts/sync-model-catalog.ts` 从 `models.dev` `modalities.input` 与 OpenRouter `architecture.input_modalities` 采集是否含 `"image"` 写入 `supportsVision: boolean | null`；`scripts/model-catalog-overrides.json`、`ModelOverridesConfig` 与 `CatalogIndex::resolve_model_meta` 支持用户覆盖 `ModelOverrideDto.supportsVision`；同步更新 `crates/runtime-config/data/model-catalog.generated.json` 与 `src/types/ipc-provider.generated.ts`。

## 验收项

遵循 [测试策略](../quality/testing-strategy.md) 单一归属层原则：核心解析、存储生命周期与目录规则由最贴近所属 crate 的单测与集成测试验证。

| # | 验收标准 | 检验方式 |
|---|---|---|
| 1 | 4 种图像魔数与精确尺寸解析、超 `5 MiB`/超 `10` 张/伪造扩展名拒绝、`Storage` SPI 与 `agent-core` 零新增依赖均通过 | `cargo test -p agent-core` |
| 2 | SQLite Schema v10 建库、SHA-256 跨会话去重、单调 `#N` 分配、`delete_session` 与 `rewind_session_to` 回收、TTL/500MiB LRU 墓碑留存与孤儿文件清理通过 | `cargo test -p storage-sqlite` |
| 3 | `InMemoryStorage` 与 `SqliteStorage` 附件持久化、回退裁剪及清理行为 100% 对拍一致 | `cargo test -p agent-runtime memory_storage_parity` |
| 4 | `attachmentRetentionDays` 范围校验、`supportsVision` 目录提取与 `ModelOverrideDto` 覆盖合并、目录同步校验及生成的 `ipc-provider.generated.ts` 契约全绿 | `cargo test -p runtime-config`; `cargo test -p runtime-dto --features ts-export`; `bun run catalog:check`; `bun run ipc:check` |
| 5 | 全工作区依赖分层白名单（[workspace_layering](../../src-tauri/tests/workspace_layering/support.rs)）与门禁脚本全绿 | `cargo test -p zach-agent --test integration workspace_layering`; `cargo test -p zach-agent --test integration layering`; `python harness/bin/hx.py gate` |

## 设计要点

- 尽量减少单 PR 变更文件数（目标 `<= 25` 个、生产代码 `<= 800` 行）：共享附件类型集中于 `agent-core/src/records.rs` 与 `ir/image.rs`，`Storage` 方法粒度克制（保存、列举、读取、按轮回滚删除、统一清理），避免在 10 余个仅测试其余能力的桩结构体中引入冗长样板；确保生成产物 `crates/runtime-config/data/model-catalog.generated.json` 经 `bun run catalog:sync` 一次性更新。
- 磁盘 IO 严格在 `SqliteStorage::run_blocking` 互斥通道内先完成写盘或与 DB 事务协调回收，防止并发请求触发文件删除竞态。
- `storage-sqlite` 复用 `Cargo.lock` 已有 `sha2`；本任务不向 `runtime-dto` 或 `runtime-config` 添加任何白名单外依赖。

## 待澄清

无。
