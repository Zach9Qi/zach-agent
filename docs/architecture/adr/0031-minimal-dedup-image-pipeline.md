---
status: proposed
updated: 2026-12-13
---

# ADR-0031 极简 SHA-256 单轨去重图片链路与受控协议渲染（取代 ADR-0030）

## 背景

[ADR-0030](0030-multimodal-image-attachments-and-retention.md) 及其演进 PR（`#254`/原 T-133、`#255`/原 T-134）积累了过多复杂机制：同轮内存快照、64 MiB 跨步缓存、两档离散压小、流前图片拒收自动重试循环、历史图静默淘汰、估算器与编码器独立缩放产生的偏差、`LocalFile`/`Attachment` 双轨分裂、`session_attachments` 冗余字段、跨轮 `#N` 回注、200 余行多级 TOCTOU 祖先遍历、`watch_image_drops`、`get_attachment_data` Base64 IPC、前端 Canvas 提前缩小原图以及输入舱/气泡/详情页的标签堆砌。首个正式版本前不做兼容，拆分为 [T-135](../../specs/T-135-revert-image-snapshot-cache-and-tiers.md)～[T-143](../../specs/T-143-raw-blob-intake-and-final-validation.md) 收敛为“导入保存原件 + 发送前按需最小处理”的极简单轨方案（全部落地后将 ADR-0030 标为 `superseded`）。

## 决策

1. **导入保存原件、精确字节去重与双口径上限**
   - **去重承诺**：仅对应用收到的原始字节完全一致的图片去重只存一份（文件选择、桌面拖放与 `tool-fs::read` 读取同一未改动磁盘文件必得同一 `SHA-256` 并复用原件；剪贴板粘贴图可能已被 OS 重编码，不保证与磁盘原件同哈希，不引入感知哈希）。
   - **分开两个上限**：用户原件入库上限 `MAX_USER_IMAGE_BYTES = 20 MiB`，工具 `read` 读图上限 `MAX_TOOL_IMAGE_BYTES = 5 MiB`，发送副本默认不超过 `5 MiB`（`MAX_OUTBOUND_IMAGE_BYTES`）并服从更严协议接口上限；超限直接拒收并明确报错。
   - **原件直入库与零大图往返（[T-143](../../specs/T-143-raw-blob-intake-and-final-validation.md)）**：彻底移除前端 Canvas 缩放与三档重编码流水线（避免提前缩小导致与 `read` 哈希分叉或切换高分模型丢失细节，预览副本绝不入库）。`pick_image_files` 与 `read_image_files` 在 Rust 端完成校验后直接写入 `attachments/{sha256}.{ext}` 与 `attachment_blobs`（仅返 `{ sha256, mediaType, width, height, byteSize }`），前端经 `attachmentUrl` 预览；`send_message` 对文件/拖放直接传 `BlobRef { sha256 }`，仅剪贴板粘贴与非桌面文件选择传 `Inline` 原始字节入库。`attachment_blobs` 增设可空列 `staged_at_ms`：仅 `stage_attachment_blob`（无论新建或去重命中）刷新暂存时间戳，正常提交不写入；`delete_session`、`rewind_session` 与 `cleanup_attachments` 三处零引用回收统一跳过仍处于 `staged_at_ms` 宽限期内的 `sha256`（防止删除无关会话误删他会话草稿区同哈希原件，同时普通会话删除仍即时回收）。

2. **最小发送前处理与统一尺寸估算（保留最小 `image` crate）**
   - **只删复杂状态机，保留必要编解码能力**：在 [T-135](../../specs/T-135-revert-image-snapshot-cache-and-tiers.md)、[T-136](../../specs/T-136-revert-image-budget-scaling-and-fallback.md) 中删除同轮 `CapturedLocalImage`、`Storage::inspect_attachment`、64 MiB `OutboundImageCache`、两档离散压小、流前图片拒收重试循环、`provider-common` 图片错误码归一化及历史图静默淘汰。继续在 `agent-runtime` 保留最小纯 Rust `image` crate 依赖（`agent-core` 仍严禁像素解码依赖）。
   - **三步发送前处理（用户图与工具图共用）**：① Fast-path 检查格式（静态 GIF）、尺寸、EXIF 方向与字节数，全部满足目标发送要求时跳过解码直接复用原字节；② 不满足时仅在内存中一次性等比缩放为完整画面（保留 EXIF 方向校正、透明通道处理、动图 GIF 首帧静态化及像素/解码内存上限；未知模型沿用保守默认长边 `DEFAULT_OUTBOUND_IMAGE_MAX_DIM = 2000`，不猜测高清能力；不持久化发送副本、不建跨步缓存）；③ 第 0 步整请求张数、缩放后总编码字节及 `BlobRef { sha256 }` 存在性校验必须全部前置在 `create_session`、消息落盘与 `StartRunAck` 之前同步完成，任一超限或缺失即同步返回错误（绝不建空会话、绝不写脏消息、前端完整保留草稿正文与待发图片顺序）；预检产出的合规发送副本通过一次性内存移交（`take()`）直接复用给首次模型请求并在请求构筑完毕后释放，避免首步重复编解码且严禁跨步/跨轮缓存；`ImageHydrationHook::before_model` 共用同一预算规则作为运行中工具步（`step >= 1`）超限拒收与内部兜底，不做自动重试与静默淘汰。
   - **统一估算基准**：目标发送尺寸纯函数（`outbound_image_max_edge` / `compute_outbound_image_dimensions`）统一收口在零依赖 `agent-core::ir::image`，由 `agent-runtime::image_prepare` 与 `context-manager::estimate` 共用；`estimate` 按最终发送宽高与已知模型规则估算，仅缺尺寸或缺已知规则时回退 `IMAGE_TOKEN_ESTIMATE = 1600`，不另设固定图片 Token 配额。

3. **统一 `ToolImageRef`、Schema v13 与单条消息 `[Image N]`**
   - `tool-fs::read` 保留像素炸弹与 `5 MiB` 校验并产出 `ImageSource::Base64`，由 `agent-core::runtime::tool_image_ext` 统一外置为单一结构体 `ToolImageRef { sha256, media_type, width, height, byte_size }`（取消 `LocalFile`/`Attachment` 分裂）。
   - SQLite 升至 Schema v13（不写迁移直接重建）：`sessions` 删 `attachment_seq_counter`；`session_attachments(session_id, message_seq, sha256)` 仅存联合主键与双外键（`ON DELETE CASCADE` / `REFERENCES attachment_blobs(sha256)`，`INSERT OR IGNORE`）；全链路删除 `filename`（空文本首轮图片会话标题回退 `"图片消息"`）；`ContentBlock::ImageRef` 先在 [T-141](../../specs/T-141-attachment-url-cutover-and-drop-get-data.md) 补 `#[serde(default)] sha256` 再随 [T-142](../../specs/T-142-schema-v13-dedup-storage-and-filename-removal.md) Schema v13 删旧字段；清理收敛为 `delete`/`rewind` 零引用回收 + 启动异步 `500 MiB` `updated_at_ms ASC` LRU（跳运行中会话及未提交宽限期）+ `.tmp`/孤儿清扫。
   - 删 `referenced_attachment_ids`、`reattached`、`ImageReferencePopover` 与 `remarkImageRefs`；`ImageHydrationHook` 仅对每条 `Role::User` 内图片从 `1` 编号插 `[Image 1]`、`[Image 2]`，所有图片统一调用 `Storage::load_attachment_blob(&sha256)` 水化（缺失降级占位）；保留 `supportsVision === false` 阻断降级（`None` 放行）、三协议工具图编码与 `micro_prune`。

4. **Tauri 受控协议 `attachment://`、原生拖拽与极简 UI**
   - 注册 `register_uri_scheme_protocol("attachment", ...)`（`GET /{64hex}.{png|jpg|webp|gif}`，带 `immutable` 缓存头与 `404` 边界）及 CSP `img-src 'self' attachment: http://attachment.localhost asset: data:`；在首个消费波（[T-139](../../specs/T-139-single-track-tool-images-and-timeline-view.md)）导出带安全守卫返回 `string | null` 的 `attachmentUrl` 并删 `DetailOpenProvider`；[T-141](../../specs/T-141-attachment-url-cutover-and-drop-get-data.md) 删 `get_attachment_data`（39 -> 38 命令）与 64 项前端缓存池。
   - 删 `watch_image_drops`、`ImageDropEventDto` 与 `image_intake.rs` 200 余行祖先遍历及 `read_verified_image_bytes`（[T-139](../../specs/T-139-single-track-tool-images-and-timeline-view.md) 随 `LocalFile` 退场收口为叶文件 `symlink_metadata` + 中间目录单次 `fs::canonicalize` + `protected_paths`）；仅在 `src/services/chat.ts` 用 `getCurrentWebview().onDragDropEvent` -> `read_image_files`，`capabilities/default.json` 仅向 `main` 授予 `"core:event:allow-listen"` 与 `"core:event:allow-unlisten"`。
   - 遵循 [设计令牌](../../design/tokens.md) 与 [反模式清单](../../design/anti-patterns.md)：输入舱仅圆角方图（角标 `1`/`2`/`3` + `×`，点击插 `"图 N "`，去文件名），用户气泡干净缩略图（`>= 2` 张显角标），点击气泡与 `read` 详情共用极简 `Dialog` 灯箱，404 由 `onError` 切紧凑 `"图片不可用"`，双向清理 `formatAttachmentBytes`。

## 备选方案与放弃原因

1. **完全卸载 Rust `image` crate 并退回固定 1600 估算**：一旦取消前端提前压缩又去掉服务端按需缩放，高分辨率图片将无法按各模型规则生成合规发送副本且上下文估算失真；保留最小 `image` crate 并在 fast-path 跳过合规原图是最轻平衡。
2. **仅由前端 Canvas 提前压缩到 `2048px`**：会破坏原件留存与跨来源同文件 SHA-256 去重，且切换高分辨率模型后无法重新读取高清原件。

## 后果（好的和坏的）

- **正向后果**：既保有原件无损留存、严格同字节去重与高精度估算，又剔除缓存/快照/离散档位/重试循环/双轨/Base64 IPC 与标签堆砌等重负；文件选择与拖放实现零 20 MiB 大图跨 IPC 往返。
- **负向后果与注意点**：① `T-136` 删除红区测试 `image_fallback_loop.rs` 须在 `harness/test-waivers.json` 登记并由人类合并；② 启动孤儿清理须尊重未提交原件宽限窗口，避免误清刚选未发的草稿附件。

## 如何机械地守住这个决策

- `agent-core` `manifest.rs`/`layering.rs` 锁死内核零像素库、`IMAGE_LIMIT_CONSTS` 单源定义及 `outbound_image_max_edge` 与估算一致性；
- `storage-sqlite` 与 `memory_storage_parity` 锁死 Schema v13 外键、`INSERT OR IGNORE`、宽限期防误删、500 MiB LRU 与拒绝 Base64 落盘；
- `src-tauri` `config_contract.rs`、`acl.rs`、`eslint.config.js`、`frontend-hygiene.test.ts` 与 `e2e/step-timeline.spec.ts` 锁死 38 命令、仅 `allow-listen/unlisten`、`attachment://` 404 防穿越与 `@tauri-apps/api/event` 全仓禁用。
