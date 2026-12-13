---
status: todo
updated: 2026-12-13
task: T-129
---

# T-129：统一媒体外置底座、Schema v12、禁用 Base64 落盘与 `read` 安全读图

依据 [ADR-0030](../architecture/adr/0030-multimodal-image-attachments-and-retention.md) 与 [ADR-0008](../architecture/adr/0008-sqlite-storage-schema-and-trace-redaction.md)；承接并收敛 [T-122](T-122-image-storage-and-lifecycle.md) 的媒体存储体系。

## 目标

建成统一媒体外置底座：SQLite 升至 Schema v12（泛化 `session_attachments.origin`、去除 `expired_at_ms` 墓碑与 TTL、实现先 `tool` 后 `user` 的 500 MiB LRU 与 Mark-and-Sweep），`tool-fs/src/read.rs` 增加魔数与宽高校验并输出 `LocalFile` 引用，内核自动外置工具二进制图并严禁 SQLite `messages` 与 `traces` 落盘原始 Base64。

## 范围

- 做：
  - `agent-core`：
    - `ContentBlock::ImageRef` 增 `byte_size: u64`、`width: u32`、`height: u32`（`#[serde(default)]`）；
    - 新增 `ToolImageRef`（`LocalFile { path, display_path, media_type, width, height, byte_size }` | `Attachment { attachment_id, media_type, width, height, byte_size, source_label? }`）与 `ToolResultContent::ImageRef(ToolImageRef)`；
    - 新增 `AttachmentOrigin { User, Tool }`、`SessionAttachmentRecord` 改为 `origin` + `seq_no: Option<u32>` 并移除 `expired_at_ms`、`AttachmentContent` 简化为二态（`Active` | `Missing`）、`AttachmentCleanupReport` 移除 `expired_attachments` 改为 `deleted_attachments`；
    - `Storage` 新增默认实现方法 `persist_tool_attachment` 并精简 `cleanup_attachments(max_total_bytes, running_session_ids)`（移除 `retention_days`/`now_ms`），同步 `NoopStorage`；
    - `ir/image.rs` 新增零依赖纯 Rust `decode_base64_strict`；`tool_dispatch.rs` 在工具结束且 `after_tool` Hook 后（先于 `ToolCallFinished`/`record_tool`/`tool_result_blocks`）将 `ToolResultContent::Image(ImageSource::Base64)` 经魔数/尺寸/大小校验外置落盘为 `ToolImageRef::Attachment`（坏图/超限降级文本，防止会话毒化）。
  - `tool-fs`：`read.rs` 复用 `agent_core::inspect_image_bytes` 校验魔数、非零宽高与扩展名一致性，返回 `Text` 摘要 + `ToolResultContent::ImageRef(ToolImageRef::LocalFile { .. })`，不再生成 Base64；移除 `base64` 无用依赖。
  - `storage-sqlite`：Schema 升至 `CURRENT_SCHEMA_VERSION = 12`（`sessions.attachment_seq_counter`、`session_attachments.origin`/`seq_no` CHECK、移除 `expired_at_ms`）；实现 `persist_tool_attachment`、LRU 按 `updated_at_ms ASC` 同级先 `tool` 后 `user` 淘汰（不重置 `attachment_seq_counter`）及 `rewind_session_to` 重算 `attachment_seq_counter`；`messages.rs`、`traces.rs` 与 `redact.rs` 拒绝并禁止持久化任何 `ImageSource::Base64`。
  - `agent-runtime`：`InMemoryStorage` 与 `memory_storage_parity` 100% 对拍；下游 `context-manager`/`provider-*`/`runtime-dto`/`attachment_ops.rs` 仅做最小编译与二态匹配适配（功能演进归 [T-130](T-130-tool-image-hydration-openai-and-micro-prune.md) 与 [T-131](T-131-remove-retention-ttl-ipc-zero-base64.md)）。
- 不做：
  - 不实现 `ImageHydrationHook` 工具图水化、OpenAI 工具图编码或 `micro_prune` 裁剪（归 [T-130](T-130-tool-image-hydration-openai-and-micro-prune.md)）。
  - 不移除 `runtime-config` `attachmentRetentionDays`、`set_attachment_retention_days` IPC、黄金夹具或前端保留期 UI（归 [T-131](T-131-remove-retention-ttl-ipc-zero-base64.md)）。

## 行为规格

1. **`read` 工具魔数校验与 `LocalFile` 引用（`tool-fs`）**：
   - `read.rs` 读取图片字节（`<= MAX_IMAGE_FILE_BYTES` 且非空）后调用 `inspect_image_bytes` 并校验扩展名对应格式与真实魔数一致；伪造扩展名、坏图或尺寸为 `0` 返回可执行工具错误；合法图片返回 `[Text("[image <display_path> <w>x<h> <len>B]"), ImageRef(LocalFile { .. })]`，不产生 Base64。
2. **工具二进制图外置与禁存 Base64 边界（`agent-core` + `storage-sqlite` + `InMemoryStorage`）**：
   - 工具返回 `ToolResultContent::Image(ImageSource::Base64)` 时，`tool_dispatch.rs` 解码并校验魔数/宽高/`<= MAX_IMAGE_FILE_BYTES` 后调用 `Storage::persist_tool_attachment` 写入 `attachment_blobs`（SHA-256 去重）与 `session_attachments(origin = 'tool', seq_no = NULL)` 并替换为 `ToolResultContent::ImageRef(ToolImageRef::Attachment)`；坏图降级为文本占位。
   - `append_messages` 与 `append_traces` 遇到任何 `ImageSource::Base64` 一律返回 `CoreError::InvalidInput`，绝不落盘。
3. **Schema v12 与三级清理（`storage-sqlite` + `InMemoryStorage`）**：
   - `delete_session` 级联删除用户与工具引用并回收零引用 blob 与磁盘文件；`rewind_session_to` 同事务按 `message_seq >= from_seq` 清理两类引用、重算 `attachment_seq_counter` 并回收 blob；
   - `cleanup_attachments` 跳过运行中会话，超配额时按 `sessions.updated_at_ms ASC` 与 `origin = 'tool'` 优先于 `origin = 'user'` 直接删引用与零引用 blob（不改 `attachment_seq_counter`，无墓碑），最后扫描清理孤儿文件与 `.tmp`。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core` 零新增依赖、纯 Rust `decode_base64_strict`、IR 与 `tool_dispatch` 工具图外置及坏图降级通过 | `cargo test -p agent-core` |
| A2 | `tool-fs` `read` 魔数/宽高校验、伪造扩展名拒绝与 `LocalFile` `ImageRef` 输出（零 Base64）通过 | `cargo test -p tool-fs` |
| A3 | `storage-sqlite` Schema v12、拒绝 Base64 落盘、`persist_tool_attachment`、`attachment_seq_counter` 续编与三级清理通过 | `cargo test -p storage-sqlite` |
| A4 | `InMemoryStorage` 与 `SqliteStorage` 对拍测试及工作区分层/门禁全绿 | `cargo test -p agent-runtime memory_storage_parity`; `python harness/bin/hx.py gate` |

## 设计要点

- `sessions.attachment_seq_counter` 仅驻留数据库与 `InMemoryStorage` 内部，不污染 `SessionRecord` 公开 DTO/记录结构；LRU 删除老会话引用行后新发用户图仍严格从原最大 `#N + 1` 续编。
- `persist_tool_attachment` 使用 `tool_message_seq = state.next_seq + 1` 与唯一 ID `{session_id}:tool:{tool_use_id}:{idx}:{nonce}`，消除并发/重试主键冲突。

## 待澄清

无。
