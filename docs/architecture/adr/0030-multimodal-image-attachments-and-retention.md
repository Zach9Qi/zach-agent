---
status: superseded
updated: 2026-12-13
---

# ADR-0030: 统一多模态图片外置存储、工具读图全链路水化与三级静默清理

演进 [ADR-0006](0006-ui-design-system-and-harness.md)、[ADR-0008](0008-sqlite-storage-schema-and-trace-redaction.md)、[ADR-0010](0010-tauri-ipc-streaming-and-window-shell.md)、[ADR-0025](0025-context-management-and-compaction.md)、[ADR-0027](0027-model-catalog-and-provider-overrides.md)、[ADR-0029](0029-runtime-crate-split-frontend-state-and-ts-codegen.md)。

## 背景

上一版多模态方案（`T-122`～`T-125`）仅治理了用户上传图（`Role::User` 的 `ContentBlock::ImageRef`），存在六个结构性问题：

1. **工具读图双份 Base64 落盘与跨 IPC 膨胀**：`tool-fs/src/read.rs` 返回裸 `ToolResultContent::Image(Base64)`，经 `messages.rs` 与 `traces.rs`/`redact.rs` 双份写入 SQLite（`messages.message_json` + `traces.tool_calls_json`）并经 `ToolOutputDto` 整段跨 IPC 传输。
2. **工具读图缺少二进制魔数与宽高校验**：`tool-fs/src/read.rs` 仅凭扩展名判定图片类型，未调用 `agent_core::inspect_image_bytes`，坏图或伪装文件进入历史后会导致后续每轮上游 400（会话毒化）。
3. **水化与非视觉降级忽略工具图**：`ImageHydrationHook` 仅扫描 `Role::User` 的 `ImageRef`，忽略 `Role::Tool` 内工具图片，切换纯文本模型（`supports_vision == Some(false)`）追问时不会降级工具图。
4. **OpenAI 双协议丢弃工具图片**：`provider-openai-responses` 与 `provider-openai-chat` 均通过 `render_tool_result_text` 将工具图片降级为 `[image omitted: ...]`，仅 Anthropic 真正发送工具图片。
5. **第 1 层微裁剪跳过工具图片**：`context-manager` 第 1 层 `micro_prune` 仅裁剪超长文本，多步视觉工具循环会反复重传历史大截图。
6. **保留期 TTL 与显式墓碑机制过重**：按天 TTL、`expired_at_ms` 墓碑与设置页 `attachmentRetentionDays` 开关在引入高频工具图后形成运维与存储失衡。

## 决策

### 1. 用户图与工具图的统一轻量化 IR 及禁存 Base64 边界

- **用户上传图保留既有高价值契约**：保持会话级单调 `#N` 编号（`1` 起递增，`rewind_session_to` 后按剩余最大序号续编）、原子用户轮落盘（`TurnRequest.pre_persisted_user_seq` + `AgentEvent::UserMessagePersisted`）、交错文本锚点（`[Image #N | filename: <name>]` / `[Re-attached Image #N | filename: <name>]`）、`sanitize_attachment_filename`、纯图片发送与结构化 `referencedAttachmentIds` 持久化跨压缩回注（`reattached: true`）。`ContentBlock::ImageRef` 增补轻量标量元数据 `byte_size`、`width`、`height`，确保在 LRU 直接删除 `session_attachments` 引用行后，历史详情投影仍能完整还原用户气泡附件元数据。
- **区分两类工具图片引用（`ToolImageRef`）**：新增 `ToolResultContent::ImageRef(ToolImageRef)`：
  1. `ToolImageRef::LocalFile { path, display_path, media_type, width, height, byte_size }`：工作区或本地文件读图（`tool-fs/src/read.rs`）原件保留在原路径，不向 `attachment_blobs` 拷贝冗余副本；`read.rs` 读入后强制调用 `agent_core::inspect_image_bytes` 验证魔数、非零 `(width, height)` 与扩展名一致性，失败直接返回工具错误。
  2. `ToolImageRef::Attachment { attachment_id, media_type, width, height, byte_size, source_label? }`：无本地原件的工具二进制图（为未来浏览器截图、MCP 工具图打底）。工具若返回 `ToolResultContent::Image(ImageSource::Base64 { .. })`，由 `agent-core::tool_dispatch` 在所有保留工具输出的路径（正常完成、进度排空期 `DriveOutcome::Cancelled(Some(Ok(output)))`、`after_tool` 取消或报错）于写入 `ctx.step`/`ctx.tool_result_blocks` 或发射 `ToolCallFinished` 之前，使用纯 Rust 解码并经 `inspect_image_bytes` 与 `MAX_IMAGE_FILE_BYTES` 校验后调用 `Storage::persist_tool_attachment` 外置落盘为 `Attachment` 引用；坏图、超限图、取消路径无法写库或持久化失败时，一律确定性降级为诊断文本占位，绝不向 `messages`/`traces` 放行裸 `ImageSource::Base64`。
- **严禁 Base64 落盘与跨 IPC**：`Storage::append_messages` 与 `Storage::append_traces`（`SqliteStorage` 与 `InMemoryStorage`）拒绝包含任何 `ImageSource::Base64` 的记录；`runtime-dto::ImageSourceDto` 移除 `Base64` 变体，新增 `ToolImageRefDto`，`ToolOutputDto` 仅携带轻量图片元信息/引用（`mediaType`、尺寸/字节数、展示路径或 `attachmentId`），彻底杜绝双份 Base64 膨胀与大载荷跨 IPC。

### 2. SQLite Schema v12 统一引用表与三级静默清理

- **Schema v12（发布前不迁移，旧库清库重建）**：
  - `sessions` 表新增 `attachment_seq_counter INTEGER NOT NULL DEFAULT 0`，在原子写入用户附件时同步推进、在 `rewind_session_to` 时按剩余用户附件与历史 `ImageRef` 重算，确保 LRU 删除老会话 `session_attachments` 后新发用户图不发生 `#N` 序号碰撞。
  - `session_attachments` 泛化为统一会话媒体引用表：新增 `origin TEXT NOT NULL CHECK (origin IN ('user', 'tool'))`，移除 `expired_at_ms`；`seq_no` 改为可空（`CHECK ((origin = 'user' AND seq_no IS NOT NULL AND seq_no > 0) OR (origin = 'tool' AND seq_no IS NULL))`），保留 `UNIQUE (session_id, seq_no)` 使工具图不占用用户 `#N` 编号；`session_id` 外键保持 `ON DELETE CASCADE`。
  - `AttachmentContent` 与 `AttachmentDataStatusDto` 统一简化为二态：`Active` 与 `Missing`（`"active" | "missing"`）。
- **移除按天 TTL 与设置页开关**：移除 `runtime-config` 的 `attachmentRetentionDays` 及其默认常量/校验/容错、移除 `set_attachment_retention_days` Tauri IPC 命令及权限/契约（40 -> 39 命令）、移除 `RuntimeStatusDto.attachmentRetentionDays` 与 `SessionAttachmentDto.expiredAtMs`、移除前端 `AttachmentRetentionGroup.tsx` 及 `settings-index.ts` 对应索引项。
- **清理收敛为 3 层**：
  1. **强归属级联回收**：`delete_session`（`ON DELETE CASCADE`）与 `rewind_session_to`（按 `message_seq >= from_seq` 同事务删除用户与工具引用并重算序号计数）立即回收零引用 `attachment_blobs` 与磁盘文件。
  2. **按空间配额静默 LRU（总配额 `500 MiB`）**：启动后异步执行，仅处理非运行中会话，按 `sessions.updated_at_ms ASC`（同时间戳下 `origin = 'tool'` 优先于 `origin = 'user'`）直接删除引用行、零引用 `attachment_blobs` 与磁盘文件，不写任何墓碑字段。
  3. **启动期 Mark-and-Sweep 孤儿清扫**：在串行锁内对比 `attachment_blobs` 与 `<db_dir>/attachments/` 目录，清理崩溃残留的孤儿文件与 `.tmp` 文件。

### 3. 全链路水化、OpenAI 工具图编码与第 1 层微裁剪

- **全链路水化、协议感知图片预算、服务端缩放与非视觉降级（`ImageHydrationHook` + `image_prepare`）**：
  - 同时覆盖 `Role::User` 的 `ContentBlock::ImageRef` 与 `Role::Tool`（及 `ContentBlock::ToolResult`）内的 `ToolResultContent::ImageRef` / `Image`。
  - 当 `supports_vision == Some(false)` 时，用户图与工具图全部确定性降级为可读占位文本，杜绝切换纯文本模型触发 400；目录外自定义模型（`supports_vision == None`）保持放行并由下述流前上游图片 400 自动降级兜底。
  - `ToolImageRef::LocalFile` 同轮快照与安全水化：`tool-fs::ReadTool` 经 `inspect_image_bytes` 验证后通过同步 `LocalImageSnapshotRecorder` SPI 按 `(tool_use_id, path)` 将原字节锁入单轮有界内存池（`TurnLocalImageSnapshots`，默认 `64 MiB`，绝不拷贝进 `attachment_blobs`）；`ImageHydrationHook` 命中快照时仍结合会话 `workspace_root` 与相对 `display_path` 经纯路径复核 `policy.protected_paths`（防止相对通配模式漏放），避免同一步后续工具改盘/删盘或流前重试导致状态漂移与前缀缓存失配；未预录快照的 `LocalFile` 首次水化复用 `image_intake` 安全读图（校验无符号链接漂移、`MAX_IMAGE_FILE_BYTES`、`inspect_image_bytes`、扩展名一致性与解压缩炸弹像素上限单边 `<= 32_768 px`、总像素 `<= 100 MP`）后按 `(tool_use_id, path)` 懒锁入本轮快照；后续步骤显式重新 `read` 产生新 `tool_use_id` 时照常读取盘面新值；物理原件缺失、策略拒绝或校验失败时统一降级为占位文本 `"local image cleaned up or missing"`。
  - **协议/连接感知出站预算、统一 `2000 px` 纯 Rust 缩放归一与进程级水化 LRU 缓存（`agent-runtime`，严禁进入 `agent-core`）**：按连接分层执行单图 Base64 与整请求图片预算（官方 `Anthropic` 单图 `<= 10 MB` / 整请求 `<= 100` 图且 `<= 64 MB`；`Custom` Anthropic 与 `Zhipu` 单图 `<= 5 MB` / `<= 20` 图且 `<= 20 MB`；`Dashscope` 单图 `<= 10 MB` / `<= 50` 图且 `<= 32 MB`；其他 OpenAI 家族单图 `<= 20 MB` / `<= 50` 图且 `<= 32 MB`）；默认出站长边统一固定为 `DEFAULT_OUTBOUND_IMAGE_MAX_DIM = 2000 px`（消除 `20 <-> 21` 张切换导致的旧图重编震荡），对超像素/超 Base64 字节的工具图与历史附件在内存中等比缩放/重编码，对多帧动图 GIF 提取第 1 帧重编码为静态 PNG/JPEG 并附 `[animated GIF: first frame extracted]` 提示，不破坏磁盘原件与 SQLite 原始附件且输出不含 `tIME`/EXIF 等易变元数据。`ChatRuntime` 持有进程级有界内存 LRU 缓存（`OutboundImageCache`，默认 `64 MiB`），按 `(blob_sha256, EncodeProfileKey)` 跨步/跨轮复用确定性编码产物；持久化附件命中前须先经 `Storage::inspect_attachment` 免读大文件核验仍为 `Active`，确保零重复读盘/重编且严禁复活已被 LRU 淘汰、回退或磁盘丢失的图片。
  - **整请求超预算固定离散两档压小与分级降级**：当多轮累积的用户图与当前步工具图超出整请求图片预算时，优先保留当前步工具图与最新用户轮图片；仅总字节超限时先对较早历史用户图按最旧优先依次尝试两档固定离散压缩档位（`SecondaryTier1`：`<= 1024 px` / `<= 512 KiB` Base64 -> `SecondaryTier2`：`<= 512 px` / `<= 160 KiB` Base64，独立于动态超额与总张数并复用 `OutboundImageCache`，确保新图到达时已落档的更旧历史图逐字节稳定以保 Prompt Cache），仍超张数或字节上限时按最旧优先在水化层折叠为 `[Image #N | filename: <name> | omitted: request image budget exceeded ...]` 占位（用户仍可用 `#N` 手动回注，历史与 UI 气泡不变）。
  - **上游图片拒收流前一次性降级（`AgentRuntime` + `provider-common`）**：`provider-common` 将上游 HTTP `400 | 413 | 422` 中的图片格式/尺寸/数量/动图/不支持视觉错误归一化为 `image_input_rejected`；在首块内容输出前且请求含图片时，遇 `image_input_rejected` 或非上下文超窗的 HTTP `413`，`AgentRuntime` 于本步内自动将所有图片降级为含上游原因的占位文本并重试 1 次（同轮后续步骤沿用），彻底消除坏图或纯文本自定义模型引发的会话持续毒化。
  - 三家 provider `encode.rs` 遇到任何未水化的 `ContentBlock::ImageRef` 或 `ToolResultContent::ImageRef` 一律 fail-closed 返回 `CoreError::Internal`。
- **OpenAI 双协议工具返回图片编码**：
  - `provider-openai-responses/src/encode.rs`：纯文本 `ToolResult` 保持 `output: String`；含图片时将 `function_call_output.output` 编码为 `input_text` / `input_image` 数组。
  - `provider-openai-chat/src/encode.rs`：纯文本 `ToolResult` 保持原 `role: "tool"` 字符串编码；含图片时在当前 `Role::Tool` 消息群所有 `role: "tool"` 项输出完结后（保证多工具调用配对不被打断）紧跟一条关联 `role: "user"` 消息，携带 `tool_call_id` 文本提示与对应 `image_url` 块。
- **第 1 层微裁剪（`micro_prune`）覆盖旧工具图片与按尺寸/协议估算**：
  - 仅保留当前最新步（`msg_idx >= latest_step_start_idx`）的工具图片；更早步骤的 `ToolResultContent::ImageRef` / `Image` 降级为含路径/文件名/尺寸/字节数来源提示的轻量占位文本，使模型按需重新调用 `read`；用户上传图 `#N`（含 `reattached: true`）永不被微裁剪（仅在出站水化触发整请求图片预算上限时按上述最旧优先策略折叠，不影响持久化记录与前缀常规稳定性）。
  - `context-manager` 按水化后等效尺寸与目标 `ProtocolKind` / 模型族系估算 `ImageRef` 与 `ToolImageRef` 的 `media_tokens`（Anthropic `28x28` patch、OpenAI 瓦片/patch 系数），仅无尺寸图片回退 `IMAGE_TOKEN_ESTIMATE = 1600`。
  - 早期无被裁剪工具图的前缀及用户 `#N` 图保持稳定（符合 [ADR-0025](0025-context-management-and-compaction.md) 低水位缓存约束）；当某步工具图片于下一步首次被裁剪时，前缀自该 `ToolResult` 起稳定在新占位形态，且 `waterline` 在严格先于锚点产出消息的输入前缀（`seq < anchor.through_seq`，排除 `seq == anchor.through_seq` 的 `Role::Assistant` 消息本身）中存在上一步未裁剪而本步被新裁剪的工具图时诚实回退至 `Estimated`。

### 4. 受控 IPC 契约（39 命令）与前端缺失降级适配

- 保留受控 `pick_image_files`、`watch_image_drops`（`Channel` 零路径跨 IPC、禁 `core:event:*`）、`get_attachment_data`（当 `load_attachment` 未命中时回查会话历史消息中的用户 `ImageRef` 与工具 `ToolImageRef::Attachment`，命中返回 `{ status: "missing" }`，跨会话越权或完全不存在的 `attachmentId` 仍返回 `InvalidInput`）与前端 Canvas `<= 2048px` 缩放、纯图发送、双向 `#N` 芯片和 `Dialog` 灯箱。
- `project_session_detail_with_attachments` 对用户消息非回注 `ImageRef` 在 `session_attachments` 被 LRU 删除后直接用 `ImageRef` 携带的尺寸/字节数与消息元信息重建 `SessionAttachmentDto`，由前端 `AttachmentProvider` 缓存的 `get_attachment_data` 二态结果统一驱动气泡与灯箱的 `"active" | "missing"`（“本地图片已清理或缺失”）降级展示；时间轴 `ReadDetailView` 适配无 Base64 的轻量图片元信息展示。

## 备选方案与放弃原因

- **备选 A：工具图继续留 `Base64` 在 `traces.tool_calls_json` 或 `ToolOutputDto` 中**。放弃：双份落盘与大载荷跨 IPC 违背防膨胀目标。
- **备选 B：工作区 `read` 图也拷贝进 `attachment_blobs/`**。放弃：对已有工作区大图造成长期冗余磁盘拷贝。
- **备选 C：在 `ChatCompletions` 中每条含图 `ToolResult` 紧跟一条 `user` 消息**。放弃：并行多工具调用时会在 `tool_call_id` 响应群中间插入 `user` 消息导致上游 HTTP 400；改为先收齐同轮 `role: "tool"` 再紧跟一条聚合 `user` 图片消息。

## 后果（好的和坏的）

- **好的**：彻底消除 SQLite 与 IPC 的 Base64 膨胀与坏图会话毒化；三协议均能真实传递工具返回图片；多步视觉循环上下文占用受控；清理收敛为无配置负担的 3 层闭环。
- **坏的**：SQLite 升级至 v12 需删除旧开发库重建；`Storage` SPI、`ToolResultContent`、`ToolOutputDto` 与前端缺失态联动调整涉及跨层改动。

## 如何机械地守住这个决策

- `crates/agent-core/tests/manifest.rs` 与 `crates/agent-core/tests/layering.rs` 持续守卫 `agent-core` 零重依赖（含严禁 `image` 等光栅编解码库进入内核），`layering.rs` 同时扫描 `crates/*/src` 与 `src-tauri/src` 锁死 `MAX_IMAGE_FILE_BYTES`、`MAX_TOTAL_ATTACHMENT_BYTES`、`DEFAULT_OUTBOUND_IMAGE_MAX_DIM` 仅在 `agent-core/src/ir/image.rs` 定义一次；`agent-core` `ir_capability.rs` 与 `react_loop.rs` 锁死原子用户附件落盘拒绝内联 `Base64` 及上游图片拒收流前一次性降级恢复；
- `crates/storage-sqlite/tests/storage_sqlite.rs` 与 `agent-runtime` `memory_storage_parity` 同场景锁死 Schema v12、拒绝 `Base64` 落盘 `messages`/`traces`、`inspect_attachment` 免读盘存活性判定、LRU 先 `tool` 后 `user`、运行中会话避让与 `attachment_seq_counter` 不碰撞；
- `tool-fs` 单测锁死魔数、扩展名、解压缩炸弹像素上限校验、`LocalFile` `ImageRef` 与读图同步快照上报；`agent-runtime` 水化、缓存与缩放单测及端到端集成测试锁死受保护相对 `display_path` 复核、同轮 `LocalFile` 快照防改盘漂移与跨步重读刷新、进程级 `OutboundImageCache` LRU/零重读/不复活、分层 Base64/图数预算、统一 `2000 px` 与动图 GIF 首帧静态化、固定两档离散压小前缀稳定、五格式逐字节确定性（无 `tIME`/EXIF 易变元数据）及最旧历史图淘汰；`provider-common` 单测锁死图片拒收 `400/413/422` 识别与防误判；三家 `provider-*` 与 `context-manager` 单测锁死未水化 fail-closed、OpenAI 多模态工具编码（含并行多工具多图聚合为单条 `user`）、`micro_prune` 旧图裁剪与按尺寸/协议图片 Token 估算一致性；
- `src-tauri/tests/config_contract.rs`、`src-tauri/tests/ipc_contract/acl.rs`、`crates/runtime-dto/tests/dto_contract.rs`、`bun run ipc:check` 与前端单测锁死 39 项命令、二态 `AttachmentDataStatus`、`ToolOutputDto` 零 `Base64` 与零 `null`。
