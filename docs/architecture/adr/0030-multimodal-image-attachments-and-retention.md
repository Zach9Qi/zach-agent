---
status: accepted
updated: 2026-12-13
---

# ADR-0030: 多张图片精确指代、分层保留生命周期与 Quiet Precision 多模态交互

演进 [ADR-0006](0006-ui-design-system-and-harness.md)、[ADR-0008](0008-sqlite-storage-schema-and-trace-redaction.md)、[ADR-0010](0010-tauri-ipc-streaming-and-window-shell.md)、[ADR-0025](0025-context-management-and-compaction.md)、[ADR-0027](0027-model-catalog-and-provider-overrides.md)、[ADR-0029](0029-runtime-crate-split-frontend-state-and-ts-codegen.md)。

## 背景

当前 `ContentBlock::Image` 支持单轮多图传输，但存在五个结构性缺口：

1. **指代失准**：发送多张图片或跨轮追问时，三家 provider 适配器仅按序列编码裸图片块，模型只能猜下标，用户在输入与历史气泡中也缺乏跨轮稳定编号。
2. **存储膨胀**：若把 Base64 直接写入 `messages.message_json`，单会话多图会快速撑爆 SQLite 与投影载荷；缺少磁盘原件去重、大小/数量硬上限与自动化回收。
3. **压缩失忆**：`/compact` 将历史图片压成匿名 `[image]`，压缩后模型丢失图片编号与视觉脉络，也无法在不破坏 Prompt Cache 的前提下按需回看磁盘原件。
4. **模型错配**：目录尚无 `supports_vision` 能力元数据，向纯文本模型发图或在含图会话切换纯文本模型时会触发上游 400。
5. **交互缺位**：输入舱缺少粘贴/拖拽/选图、缩放预处理、纯图发送、`#N` 候选引用与双向灯箱联动。

## 决策

### 1. 会话级单调编号、轻量化 IR 与三协议交错锚点

- **单调编号与原子用户轮落盘**：每个会话维护从 `1` 开始连续递增的附件序号 `seq_no`（`#1`、`#2`、`#3`…），跨轮递增且不每轮重置；`rewind_session_to` 裁剪后新发图片按剩余附件 `COALESCE(MAX(seq_no), 0) + 1` 续编，不重编号已有历史气泡。为消除 `StartRunAck` 与后台 `append_messages` 之间的取消/崩溃领养竞态，带图片或显式回注的用户轮在返回 `StartRunAck` 之前由 `Storage` 单事务（或单锁屏障）原子落盘：按与 `step.rs` 同源的规则计算 `next_seq`（空会话为 `0`，否则 `MAX(seq) + 1`），在同一事务写入 `attachment_blobs`、`session_attachments(message_seq = next_seq)` 与包含 `ImageRef` 的用户 `messages(seq = next_seq)`，再经 `TurnRequest.pre_persisted_user_seq = Some(next_seq)` 告知 `AgentRuntime` 复用已落盘用户轮并照常发射 `AgentEvent::UserMessagePersisted`。
- **轻量化消息 IR**：`ContentBlock` 新增 `ImageRef { attachment_id: String, seq_no: u32, filename: String, media_type: String, #[serde(default, skip_serializing_if = "is_false")] reattached: bool }`，`messages.message_json` 仅存 `ImageRef`，严禁写入 Base64 字节。`agent-core` 保持仅依赖 `futures-core` / `serde` / `serde_json`。
- **交错锚点与文件名清洗**：`agent-core` 提供 `sanitize_attachment_filename`（仅保留基名、剔除控制字符与 `[` `]` `|`、UTF-8 安全截断至 `<= 128` 字符、空时回退 `image.<ext>`），防止文件名注入破坏锚点格式。运行期送模前，每张有效 `ImageRef` 就地展开为紧邻的文本锚点与图片块：`reattached == false` 展开为 `[Text("[Image #N | filename: <name>]"), Image(Base64)]`，`reattached == true` 展开为 `[Text("[Re-attached Image #N | filename: <name>]"), Image(Base64)]`，用户原始正文 `Text`（非空时）保留在其后。三家 provider `encode` 对未水化的 `ContentBlock::ImageRef` 一律 fail-closed 返回 `CoreError::Internal`。
- **纯图片消息**：当 `attachments` 非空时允许 `content` 为空字符串（`content.trim().is_empty() && attachments.is_empty()` 仍返回 `InvalidInput`）；新会话首条纯图消息的会话标题回退为首张清洗后文件名（空时回退 `图片 #1`）。

### 2. 入库规范化、纯 Rust 校验与 Schema v11 内容寻址存储

- **前端预处理**：WebView 发送前使用 Canvas 将最长边 `> 2048px` 的静态大图等比缩放到 `<= 2048px`（含 Alpha 透明的 PNG 保持 `image/png`，无透明静态大图压缩导出；GIF 保持原字节以保留动图帧），再经 IPC 传入后端。
- **后端纯 Rust 校验与单一常量源**：`agent-core` 定义唯一真相源常量 `MAX_IMAGE_FILE_BYTES = 5 * 1024 * 1024`（`crates/tool-fs/src/read.rs` 直接复用）、`MAX_IMAGES_PER_MESSAGE = 10`、`MAX_RAW_IMAGE_INTAKE_BYTES = 20 * 1024 * 1024`；内置纯字节魔数与文件头尺寸解析，仅放行 `image/png`、`image/jpeg`、`image/webp`、`image/gif` 且 `(width > 0 && height > 0)`，存储期强制单图 `<= 5 MiB`、单消息 `<= 10` 张。
- **Schema v11 与磁盘内容寻址**：发布前不做迁移，在 `T-119`（`CURRENT_SCHEMA_VERSION = 10`）基础上直接将 [ADR-0008](0008-sqlite-storage-schema-and-trace-redaction.md) 的 `CURRENT_SCHEMA_VERSION` 升至 `11`，旧版本库清库重建：
  - `attachment_blobs(sha256 PRIMARY KEY, media_type, byte_size, width, height, created_at_ms)`：磁盘原件按 SHA-256 存 `<db_dir>/attachments/<sha256>.<ext>`（先写 `.tmp` 再原子重命名；`open_in_memory()` 用内存字节表实现等价语义）。
  - `session_attachments(id PRIMARY KEY, session_id NOT NULL REFERENCES sessions(id) ON DELETE CASCADE, seq_no, message_seq, sha256 NOT NULL, filename, media_type, byte_size, width, height, created_at_ms, expired_at_ms)`，附 `UNIQUE(session_id, seq_no)` 与 `(session_id, message_seq)`、`(sha256)` 索引。
  - **墓碑设计**：`session_attachments.sha256` 刻意不设 `ON DELETE CASCADE` 外键。原件过期或 LRU 淘汰时，删除无活跃引用的 `attachment_blobs` 与磁盘文件，仅在对应 `session_attachments` 写入 `expired_at_ms`，保留历史气泡与文本引用的元数据墓碑。
  - **`Storage` SPI 默认实现**：新增附件 SPI 方法在 `agent-core::Storage` 提供默认实现（返回明确不支持错误），由 `SqliteStorage`、`InMemoryStorage` 与 `NoopStorage` 覆写，避免波及无关测试桩。

### 3. 轴 1：上下文保留、持久化回注与视觉模型守卫

- **持久化跨压缩回注（保预算与 Prompt Cache）**：
  - 跨压缩回注与非视觉拦截**仅依据结构化 `referencedAttachmentIds`**（由前端 `@`/`#` 选择器或点击缩略图显式产生），禁止解析自由正文 `#N`（避免“修复 PR #1”误触发回注或拦截）。
  - 在 `send_message` 原子落盘用户轮前，读取当前有效未压缩窗口内已出现的 `attachment_id` 集合；对 `referencedAttachmentIds` 中属于本会话且已随 `/compact` 退出窗口的附件（去重保序，单轮上限 `10` 张），直接写入带 `reattached: true` 的 `ContentBlock::ImageRef` 到本轮持久化用户消息中（不新增 `session_attachments` 行，不重分配 `#N`）。
  - 由此，`context-manager` 在预算统计与 85% 自动压缩前即准确计入每张回注图的 `IMAGE_TOKEN_ESTIMATE`；后续第 N+1 轮复用同一持久化消息，`ImageHydrationHook` 始终产出逐字节一致的前缀，严守 [ADR-0025](0025-context-management-and-compaction.md) 第 1 层零前缀扰动，并兼容轮内 `OverflowRecovery` 与 `T-119` 上下文指纹契约。
- **压缩摘要**：`context-manager` 的 `estimate_block_tokens` 对 `ImageRef` 按 `IMAGE_TOKEN_ESTIMATE` 计费；`is_non_empty_user_content` 视 `ImageRef` 为有效内容；`format_message_for_transcript` 将 `ImageRef` 转为 `[Image #N | filename]`；`SUMMARY_SYSTEM_PROMPT` 要求保留关键 `#N` 编号与视觉结论。
- **水化与视觉能力守卫**：
  - 按 [ADR-0027](0027-model-catalog-and-provider-overrides.md) 扩展 `CatalogModelSpec`、`ModelOverrideConfig`、`ModelOverrideDto`、`ResolvedModelMetaDto` 新增 `supports_vision: Option<bool>`（全部带 `#[serde(default, skip_serializing_if = "Option::is_none")]` 与 `#[ts(optional)]`，严禁序列化 JSON `null`；缺模态元数据保持 `None` 而非 `false`），同步更新 `ModelOverrideDto::is_empty` 与 `ModelOverrideConfig::is_empty`。
  - 当前模型 `supports_vision == Some(false)` 时：若 `attachments` 非空，或 `referencedAttachmentIds` 包含需要回注的未过期历史附件，入口前置拒绝并提示切换视觉模型；未知/自定义模型（`None`）默认放行；含历史图片的会话切至 `Some(false)` 模型仅发纯文本追问时，`ImageHydrationHook`（`Hook::before_model`）将窗口内 `ImageRef` 降级为 `[Image #N | filename: <name> | omitted: active model does not support vision]`；磁盘原件已过期或缺失的 `ImageRef` 统一替换为 `[Image #N | filename: <name> | local image expired and cleaned up]`。

### 4. 轴 2：本地磁盘 4 重防膨胀闭环

1. **会话删除回收**：`delete_session` 级联删除 `session_attachments`，在同事务/串行写锁内回收零活跃引用 `attachment_blobs` 与磁盘文件。
2. **回退裁剪回收**：`rewind_session_to` 在同事务删除 `message_seq >= from_seq` 的 `session_attachments`，并回收零活跃引用 blob 与文件。
3. **启动保留期清理（TTL）**：`AppSettingsConfig` 与 `LoadedAppSettingsConfig` 新增 `attachmentRetentionDays: u32`（默认 `30`，校验范围 `0..=365`，`0` 表示永久保留；磁盘加载越界单字段回落 `30` 不波及其余设置）。应用启动后异步执行清理：按 `sessions.updated_at_ms` 对超期且非运行中会话附件写 `expired_at_ms` 并删除无活跃引用磁盘文件。
4. **总配额 LRU 与孤儿扫描**：总活跃附件硬上限 `500 MiB`。超配额时按 `sessions.updated_at_ms ASC` 逐批淘汰非运行会话原件并写墓碑至回落上限内，并清扫 `attachments/` 下无数据库活跃记录的孤儿文件与残留 `.tmp` 文件。

### 5. 受控 IPC 契约（40 命令）与 Quiet Precision 界面基线

- **严禁任意路径读图命令与 `core:event:*`**：不提供接受任意本地路径的读图命令，不启用 `tauri-plugin-fs`，也不放开被既有 ACL 禁用的 `core:event:*` / `onDragDropEvent`（`plugin:event|listen`）。所有本地文件校验与受限读入统一下沉至 `crates/agent-runtime`（直接复用已有的 `workspace-sandbox` 与 `policy.protected_paths`）：打开任何文件前先拒绝相对路径、`..`、控制字符、Windows UNC 与设备命名空间，再经 `symlink_metadata` 拒绝符号链接/重解析点、校验受保护路径、光栅图后缀与魔数并限额读取 `<= 20 MiB`（供前端 Canvas 缩放后再按 `<= 5 MiB` 入库）；`src-tauri` 仅保留原生对话选图与 `WindowEvent::DragDrop` 转发。
- **冻结 4 项新增 IPC 命令（白名单自 36 扩至 40，带参命令统一 `input: *Input`、推送流走 `Channel`、输出零 `null`）**：
  1. `get_attachment_data(input: GetAttachmentDataInput { sessionId, attachmentId }) -> AttachmentDataDto { status: "active" | "expired" | "missing", dataUrl? }`（校验会话归属；`dataUrl` 满足现有 `img-src 'self' asset: data:`，不放宽 CSP）；
  2. `pick_image_files(input: PickImageFilesInput { maxCount? }) -> PickedImageFilesDto { files, rejectedCount, errors? }`（Rust 侧直接调用系统原生多选框并交由 `agent-runtime` 校验读入，渲染层不触碰路径）；
  3. `watch_image_drops(on_event: Channel<ImageDropEventDto>) -> ()`（对齐 `terminal_watch_status` 推送模式；`src-tauri` 在 `WindowEvent::DragDrop` 回调中转发 `enter`/`leave`，并在 `Drop` 时直接调用 `agent-runtime` 安全读图后推送 `{ kind: "drop", files, rejectedCount, errors? }`，零路径字符串跨越 IPC，亦无需 `core:event:*`）；
  4. `set_attachment_retention_days(input: SetAttachmentRetentionDaysInput { retentionDays }) -> RuntimeStatusDto`（更新 `settings.json` 并返回含 `attachmentRetentionDays: u32` 的最新状态）。
- **扩展已有 DTO**：`SendMessageInput` 增可选 `attachments?: ImageAttachmentInput[]` 与 `referencedAttachmentIds?: string[]`；`StartRunAck` 与 `ChatMessageDto` 增可选 `attachments?: SessionAttachmentDto[]`（`skip_serializing_if = "Vec::is_empty"`，`ChatMessageDto.attachments` 仅投影本条消息新上传附件，不含 `reattached` 内部回注块）。
- **界面规范（不改动 [patterns.md](../../design/patterns.md)）**：遵循 [设计规范总览](../../design/README.md)、[tokens.md](../../design/tokens.md) 与 [anti-patterns.md](../../design/anti-patterns.md)。用户气泡内 `#N` 芯片使用 `bg-surface-raised border-hairline text-fg`（悬停/联动激活 `bg-surface-raised border-accent text-accent`），避免与气泡底色 `bg-accent-tint` 撞色；助手画布 `#N` 芯片使用 `bg-surface-subtle border-hairline text-fg`（激活 `bg-accent-soft border-accent-border text-accent`），且 `MarkdownContent` 必须跳过 `code`/`pre`/`a` 节点并仅高亮会话已存在 `#N`。

## 备选方案与放弃原因

- **备选 A：把 Base64 留在 `messages.message_json` 中**。放弃：SQLite 与投影体积膨胀，无法去重与墓碑回收。
- **备选 B：引入 `image` Rust crate 做后端缩放**。放弃：增加重型传递依赖与构建/安全面；WebView Canvas 原生可缩放静态图，后端仅需零依赖魔数与头解析。
- **备选 C：暴露 `read_image_file(path)`、`tauri-plugin-fs` 或 `onDragDropEvent`（`core:event:*`）**。放弃：前两者存在任意本地读图与 Windows UNC/SMB 外泄风险，后者违反既有禁用 `core:event:*` ACL；改用宿主受控 `pick_image_files` 与 `watch_image_drops`（`tauri::ipc::Channel`），零路径跨越 IPC。
- **备选 D：在 `ImageHydrationHook` 中按“最新用户轮”临时注入回注图**。放弃：次轮失去回注图导致 Prompt Cache 前缀突变，且绕过 `context.prepare` 水位估算；改将显式回注持久化为 `ImageRef(reattached: true)`。

## 后果（好的和坏的）

- **好的**：多图跨轮与跨压缩精确指代零前缀扰动；原子用户轮落盘消除取消/崩溃孤儿领养；宿主受控读图封死任意路径与 UNC 风险；4 重清理将长期磁盘占用封顶在 `500 MiB`。
- **坏的**：`Storage` SPI 与 Schema v11 需重建本地 v10 开发库；`TurnRequest` 增加 `pre_persisted_user_seq` 分支（需复用已落盘消息并照常发射 `UserMessagePersisted`）及 Tauri 窗口拖放 `Channel` 订阅状态。

## 如何机械地守住这个决策

- `crates/agent-core/tests/{layering,manifest}.rs` 持续禁止 `agent-core` 新增外部 IO/图像依赖；`src-tauri/tests/workspace_layering/anti_copy_and_guards.rs` 将 `MAX_IMAGE_FILE_BYTES` 纳入唯一常量守卫。
- `src-tauri/tests/workspace_layering/` 守卫 `runtime-dto`/`runtime-config` 白名单与 `agent-runtime` 零 SQLite 边界；`src-tauri/tests/layering.rs` 静态检查桌面命令层不得绕过 `agent-runtime` 安全读图入口直调 `std::fs`；前端分层/ESLint 禁止在 `src/` 导入 `@tauri-apps/api/event` 或调用 `onDragDropEvent`。
- `src-tauri/tests/config_contract.rs` 锁定 40 项命令、禁 `core:event:*` ACL 与带参命令统一 `input: *Input`（流式命令另加 `Channel`）约束；`ipc_contract` 与 `bun run ipc:check` / `bun run catalog:check` 锁定零 JSON `null` 与契约同步。
- `storage-sqlite`、`agent-runtime`（含 `memory_storage_parity`）与三家 `provider-*` 单测覆盖 v11 原子落盘、墓碑/回退/TTL/500MiB LRU、前缀稳定、fail-closed 与 `is_empty()`；`design-guard` 与亮/暗双模式核验守卫界面基线。
