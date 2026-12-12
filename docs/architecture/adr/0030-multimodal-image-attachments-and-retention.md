---
status: accepted
updated: 2026-12-12
---

# ADR-0030: 多张图片精确指代、分层保留生命周期与 Quiet Precision 多模态交互

演进 [ADR-0006](0006-ui-design-system-and-harness.md)、[ADR-0008](0008-sqlite-storage-schema-and-trace-redaction.md)、[ADR-0025](0025-context-management-and-compaction.md)、[ADR-0027](0027-model-catalog-and-provider-overrides.md)、[ADR-0029](0029-runtime-crate-split-frontend-state-and-ts-codegen.md)。

## 背景

当前 `ContentBlock::Image` 支持单轮多图传输，但存在五个结构性缺口：

1. **指代失准**：发送多张图片或跨轮追问时，三家 provider 适配器仅按序列编码裸图片块，模型只能猜下标，用户在输入与历史气泡中也缺乏跨轮稳定编号。
2. **存储膨胀**：若把 Base64 直接写入 `messages.message_json`，单会话多图会快速撑爆 SQLite 与投影载荷；缺少磁盘原件去重、大小/数量硬上限与自动化回收。
3. **压缩失忆**：`/compact` 将历史图片压成匿名 `[image]`，压缩后模型丢失图片编号与视觉脉络，也无法在后续轮次按需回看磁盘原件。
4. **模型错配**：目录尚无 `supports_vision` 能力元数据，向纯文本模型发图或在含图会话切换纯文本模型时会触发上游 400。
5. **交互缺位**：输入舱缺少粘贴/拖拽/选图、缩放预处理、`#N` 候选引用与双向灯箱联动。

## 决策

### 1. 会话级单调编号与三协议交错锚点

- **单调编号**：每个会话维护从 `1` 开始连续递增的附件序号 `seq_no`（`#1`、`#2`、`#3`…），跨轮递增、绝不每轮重置。新轮附件序号由 `max(seq_no) + 1` 在会话锁内分配；`rewind_session_to` 裁剪之后新发图片按当前保留附件的 `max(seq_no) + 1` 续编（允许编号序列因撤销出现空洞，避免重编号污染已存在气泡文本）。
- **轻量化消息 IR**：`ContentBlock` 新增 `ImageRef { attachment_id: String, seq_no: u32, filename: String, media_type: String }`，`messages.message_json` 仅存 `ImageRef`，严禁写入 Base64 字节。`agent-core` 保持仅依赖 `futures-core` / `serde` / `serde_json`。
- **交错锚点格式**：运行期送往模型前，每张有效图片就地展开为紧邻的文本锚点与图片块：`[Text("[Image #N | filename: <name>]"), Image(Base64)]`，用户原始正文 `Text` 完整保留在其后。`provider-anthropic`、`provider-openai-chat`、`provider-openai-responses` 的 `encode` 模块对未水化的 `ContentBlock::ImageRef` 采取 fail-closed，直接返回 `CoreError::Internal`。

### 2. 入库规范化与 SHA-256 内容寻址存储（Schema v10）

- **前端预处理**：WebView 发送前使用 Canvas 将最长边 `> 2048px` 的静态大图等比缩放到 `<= 2048px`（含透明通道的 PNG 保持 PNG，无透明静态图按需转压缩格式；GIF 保持原字节以保留动图帧），再经 IPC 传入后端。
- **后端纯 Rust 校验**：`agent-core` 内置纯字节魔数与文件头尺寸解析，仅放行 `image/png`、`image/jpeg`、`image/webp`、`image/gif`，解析精确 `(width, height)`；强制单图 `<= 5 MiB`（与 `crates/tool-fs/src/read.rs` `MAX_IMAGE_FILE_BYTES` 对齐）、单消息 `<= 10` 张图片。
- **Schema v10 与磁盘内容寻址**：首个正式版本发布前不设迁移，[ADR-0008](0008-sqlite-storage-schema-and-trace-redaction.md) 的 `CURRENT_SCHEMA_VERSION` 直接从 `9` 升至 `10`，旧版本库清库重建：
  - `attachment_blobs(sha256 PRIMARY KEY, media_type, byte_size, width, height, created_at_ms)`：磁盘原件按 SHA-256 存入 `<app_data_dir>/attachments/<sha256>.<ext>`（`SqliteStorage::open(db_path)` 对应 `db_path.parent()/attachments`；`open_in_memory()` 使用内存字节表实现等价语义）。
  - `session_attachments(id PRIMARY KEY, session_id NOT NULL REFERENCES sessions(id) ON DELETE CASCADE, seq_no, message_seq, sha256 NOT NULL, filename, media_type, byte_size, width, height, created_at_ms, expired_at_ms)`，附 `UNIQUE(session_id, seq_no)` 与按 `(session_id, message_seq)`、`(sha256)` 的索引。
  - **墓碑设计**：`session_attachments.sha256` 刻意不设 `ON DELETE CASCADE` 外键。磁盘文件过期或 LRU 淘汰时，仅删除 `attachment_blobs` 与物理文件，并在对应 `session_attachments` 写入 `expired_at_ms`，保留历史气泡与文本引用的元数据墓碑。

### 3. 轴 1：上下文保留、压缩摘要与按需水化（`ImageHydrationHook`）

- **零前缀扰动**：遵守 [ADR-0025](0025-context-management-and-compaction.md) 第 1 层约束，低水位历史轮中的 `ImageRef` 每次送模均确定性展开为相同的 `[Text("[Image #N | filename: <name>]"), Image(Base64)]`，确保三协议 Prompt Cache 前缀稳定。
- **压缩与摘要**：`context-manager` 的 `estimate_block_tokens` 对 `ImageRef` 沿用 `IMAGE_TOKEN_ESTIMATE`；`is_non_empty_user_content` 视为有效内容；`format_message_for_transcript` 将 `ImageRef` 格式化为 `[Image #N | filename]`（替换匿名 `[image]`）；`SUMMARY_SYSTEM_PROMPT` 要求摘要保留关键 `#N` 图片编号与视觉结论。
- **按需水化与跨压缩回注**：在 `agent-runtime` 实现 `ImageHydrationHook`（挂接 `Hook::before_model`）：
  1. **窗口内图片**：按 `attachment_id` 读取活跃原件水化为交错锚点；若 `expired_at_ms` 非空或文件缺失，替换为 `[Image #N | filename: <name> | local image expired and cleaned up]`。
  2. **跨压缩显式回注**：当用户新轮通过结构化 `referencedAttachmentIds` 或正文 `#N` 显式引用已随压缩退出活跃窗口的会话历史附件时（单轮上限 `10` 张，去重），自动从本地附件按需回注 `[Re-attached Image #N | filename: <name>]` + `Image(Base64)`；若已清理则注入 `[Image #N | filename: <name> | local image expired and cleaned up]`，防止模型臆测。
- **视觉能力守卫**：按 [ADR-0027](0027-model-catalog-and-provider-overrides.md) 扩展 `model_catalog`、`scripts/sync-model-catalog.ts`、`scripts/model-catalog-overrides.json`、`ModelOverrideDto` 与 `ResolvedModelMetaDto`，新增 `supports_vision: Option<bool>`（来自 `models.dev` `modalities.input` 含 `image` 与 OpenRouter `architecture.input_modalities` 含 `image`，未知模型为 `None`）。当前模型 `supports_vision == Some(false)` 时：携带新图片或显式请求回注旧图由入口直接前置拒绝并提示切换模型；未知模型（`None`）默认放行；含历史图片会话中途切至纯文本模型仅发纯文本追问时，`ImageHydrationHook` 将窗口内历史 `ImageRef` 降级为 `[Image #N | filename: <name> | omitted: active model does not support vision]`，避免上游 400。

### 4. 轴 2：本地磁盘 4 重防膨胀闭环

1. **会话删除回收**：`delete_session` 级联删除 `session_attachments`，随后在同事务/串行写锁内回收零活跃引用的 `attachment_blobs` 与磁盘文件。
2. **回退裁剪回收**：`rewind_session_to` 在同事务删除 `message_seq >= from_seq` 的 `session_attachments`，并回收零活跃引用 blob 与文件。
3. **启动保留期清理（TTL）**：`AppSettingsConfig` 新增 `attachmentRetentionDays: u32`（默认 `30`，校验范围 `0..=365`，`0` 表示永久保留）。应用启动后异步执行一次清理：依据 `sessions.updated_at_ms` 对超期且非活跃运行中的会话附件标 `expired_at_ms` 并删除不再被引用的磁盘文件。
4. **总配额 LRU 与孤儿扫描**：本地附件总字节硬上限 `500 MiB`。清理阶段对超配额的非运行会话按 `sessions.updated_at_ms` 升序逐批淘汰最早未活跃会话的附件原件（保留墓碑），同时清扫 `attachments/` 目录下无数据库活跃记录的孤儿文件与残留 `.tmp` 临时文件。

### 5. 受控 IPC 契约与 Quiet Precision 界面基线

- **IPC 与 DTO**：新增 `SessionAttachmentDto` 与输入附件 DTO；扩展 `SendMessageInput`（含附件与 `referencedAttachmentIds`）、`StartRunAck.attachments`（乐观气泡即刻同步权威 `#N`）、`ChatMessageDto.attachments`、`RuntimeStatusDto.attachmentRetentionDays`。新增 3 个受控命令（命令白名单自 36 扩至 39）：`get_attachment_data`（返回满足现有 `img-src 'self' asset: data:` CSP 的 `data:` URI，不放宽 CSP）、`read_image_file`（仅限常见光栅图后缀且经魔数与 `5 MiB` 校验，不引入 `tauri-plugin-fs` 泛读）、`set_attachment_retention_days`。
- **界面规范（不改动 [patterns.md](../../design/patterns.md)）**：遵循 [设计规范总览](../../design/README.md)、[tokens.md](../../design/tokens.md) 与 [anti-patterns.md](../../design/anti-patterns.md)。使用既有语义 Token 组织输入舱缩略图条、`@`/`#` 带缩略图候选浮层（含本轮待发与历史附件）、用户气泡图片/过期占位（`#1 filename · 已清理`）、正文与助手 `#N` 芯片双向悬停高亮及 `Dialog` 灯箱放大预览、设置页通用分组保留期 `Select`（`7 天 / 30 天 / 90 天 / 永久保留`，即时保存）。

## 备选方案与放弃原因

- **备选 A：把 Base64 直接保留在 `messages.message_json` 中**。放弃：SQLite 体积与 `get_session_detail` 投影内存急剧膨胀，无法实现跨会话去重与墓碑化回收。
- **备选 B：引入 `image` Rust crate 做后端缩放与重编码**。放弃：会引入较重第三方传递依赖并增加桌面端构建体积与二进制安全面；前端 WebView Canvas 已原生具备静态图缩放与透明保留能力，后端仅用纯 Rust 魔数与头解析即可守住安全与契约边界。
- **备选 C：使用 `tauri-plugin-fs` + `asset://` 协议直接读本地路径**。放弃：会暴露工作区外路径读权限且需放宽能力与作用域治理；改用受控 `read_image_file` 与 `get_attachment_data` 在同一通道内完成校验、去重与权限约束。

## 后果（好的和坏的）

- **好的**：多图语义指代跨轮与跨压缩稳定；SHA-256 去重与 4 重清理将长期磁盘占用封顶在 `500 MiB`；纯文本模型切换与本地文件过期均有显式降级提示；保持 `agent-core` 与 `runtime-dto` 极简依赖树。
- **坏的**：`Storage` SPI 与 SQLite Schema v10 改动面跨越 `agent-core`、`storage-sqlite`、`agent-runtime` 及其测试替身，需严格先对齐契约再实施运行时与前端；运行前需重建本地 v9 开发库。

## 如何机械地守住这个决策

- `crates/agent-core/tests/layering.rs` 与 `manifest.rs` 持续禁止 `agent-core` 引入外部图像或 IO 依赖。
- `src-tauri/tests/workspace_layering/` 持续守卫 `agent-runtime` 不直接依赖 `storage-sqlite` / `rusqlite`，且 `runtime-dto` / `runtime-config` 白名单不被突破。
- `crates/storage-sqlite` 集成测试与 `agent-runtime` `memory_storage_parity` 共同验证 v10 墓碑、去重、回退裁剪与 TTL/500MiB LRU 语义。
- 三家 provider `encode` 单测断言未水化的 `ContentBlock::ImageRef` 必然 fail-closed。
- `bun run catalog:check`、`bun run ipc:check`、`src-tauri/tests/config_contract.rs`（39 个命令）与 `src-tauri/tests/ipc_contract/` 守卫目录、类型生成与能力边界。
- `design-guard` 与内嵌浏览器亮/暗双模式核验守卫界面语义 Token 与 [anti-patterns.md](../../design/anti-patterns.md) 第 2 节。
