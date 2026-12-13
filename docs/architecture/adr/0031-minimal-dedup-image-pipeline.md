---
status: proposed
updated: 2026-12-13
---

# ADR-0031 极简 SHA-256 单轨去重图片链路与受控协议渲染（取代 ADR-0030）

## 背景

[ADR-0030](0030-multimodal-image-attachments-and-retention.md) 及其演进 PR（`#254`/原 T-133、`#255`/原 T-134）积累了过多复杂机制：后端引入 `image` crate 执行协议预算判定、服务端缩放与动图 GIF 首帧静态化、两档离散压小、64 MiB `OutboundImageCache`、同轮 `LocalFile` 内存快照 `CapturedLocalImage`、流前 400/413/422 图片拒收降级循环、按尺寸/协议估算 Token；同时底层还存在 `LocalFile`/`Attachment` 双轨分裂、`session_attachments` 冗余字段、跨轮 `#N` 回注、`watch_image_drops` 私有通道与 200 余行多级 TOCTOU 祖先目录校验、`get_attachment_data` Base64 IPC 与前端 64 项缓存池、`DetailOpenProvider`、`ImageReferencePopover`/`remarkImageRefs` 及标签堆砌。首个正式版本前不做迁移与兼容，拆分为 [T-135](../../specs/T-135-revert-image-snapshot-cache-and-tiers.md)～[T-142](../../specs/T-142-schema-v13-dedup-storage-and-filename-removal.md) 彻底精简重构（全部落地后将 ADR-0030 标为 `superseded`）。

## 决策

1. **回退后端服务端缩放/预算/缓存/快照并保留前端 EXIF 缩放**
   - 精简回退 `#255`（[T-135](../../specs/T-135-revert-image-snapshot-cache-and-tiers.md)）与 `#254`（[T-136](../../specs/T-136-revert-image-budget-scaling-and-fallback.md)）：移除同轮 `CapturedLocalImage`/`LocalImageSnapshotRecorder`、`Storage::inspect_attachment`、64 MiB `OutboundImageCache`、两档离散压小、`image_prepare.rs`、`image_hydration/{mod, render, budget}.rs`（收敛回轻量单文件 `image_hydration.rs`）、流前图片拒收重试循环、`provider-common` 图片错误码归一化与按尺寸/协议公式估算；卸载 `crates/agent-runtime` 的 `image` crate 依赖，恢复 `context-manager` 固定 `IMAGE_TOKEN_ESTIMATE = 1600`。
   - 保留 `#253` 中前端 Canvas 基于 `naturalWidth`/`naturalHeight` 的 EXIF 方向缩放（`<= 2048px`、`<= 5 MiB`，GIF 直通，单消息 `<= 10` 张）；`#253` 中服务于 64 项缓存池的淘汰重拉逻辑与重编码后缀同步随缓存池及 `filename` 一并淘汰（[T-141](../../specs/T-141-attachment-url-cutover-and-drop-get-data.md)、[T-142](../../specs/T-142-schema-v13-dedup-storage-and-filename-removal.md)）。

2. **所有图片统一 SHA-256 单轨去重存储与 Schema v13**
   - 用户上传/粘贴/拖拽、`tool-fs::read` 及未来任何产图工具返回的图片，统一按原始字节 SHA-256 存入 `<db_parent>/attachments/{sha256}.{ext}`，跨会话跨来源全局只存一份原件。
   - 保持零循环分层（[ADR-0003](0003-layering-enforcement.md)）：`agent-core::ir::image` 提供纯 Rust `encode_base64`/`decode_base64_strict`，`tool-fs::read` 魔数校验后输出 `ToolResultContent::Image(ImageSource::Base64 { .. })`，由 `agent-core::runtime::tool_image_ext` 全路径外置为单一结构体 `ToolImageRef { sha256, media_type, width, height, byte_size }`；彻底删除 `ToolImageRef::LocalFile`、`AttachmentOrigin`、拼接 ID 与全部 `filename` 元数据（图片首轮空文本标题回退 `"图片消息"`）。
   - SQLite 升至 `CURRENT_SCHEMA_VERSION = 13`（直接删库重建）：删 `sessions.attachment_seq_counter`；`attachment_blobs(sha256 PRIMARY KEY, media_type, byte_size, width, height, created_at_ms)` 与 `session_attachments(session_id, message_seq, sha256, PRIMARY KEY(session_id, message_seq, sha256))`（外键 `session_id ON DELETE CASCADE`、`sha256 REFERENCES attachment_blobs(sha256)`，写入用 `INSERT OR IGNORE`）；`messages`/`traces` 依然严禁落盘 Base64。`ContentBlock::ImageRef` 先在 [T-141](../../specs/T-141-attachment-url-cutover-and-drop-get-data.md) 增补 `sha256` 解耦前端切流，再随 [T-142](../../specs/T-142-schema-v13-dedup-storage-and-filename-removal.md) Schema v13 删除 `attachment_id`/`seq_no`/`filename` 旧字段。
   - 清理收敛为 2 层 + 启动清扫：① `delete_session`/`rewind_session` 立即删关联行并回收零引用 blob 与磁盘文件；② 启动异步执行 `500 MiB` 配额静默 LRU（跳过运行中会话，按 `sessions.updated_at_ms ASC` 删最旧会话关联行并回收零引用 blob）+ 清扫 `.tmp` 与孤儿磁盘文件。

3. **单条消息内 1-based 局部编号与统一水化**
   - 移除 `attachment_seq_counter`、`seq_no`、`SendMessageInput.referenced_attachment_ids`、`reattached`、`ImageReferencePopover`、`remarkImageRefs`、双向悬停高亮及灯箱历史引用按钮。
   - `ImageHydrationHook` 仅对每条 `Role::User` 消息内图片按序插 `[Image 1]`、`[Image 2]`，所有 `Role::User` 与 `Role::Tool` 图片统一调用 `Storage::load_attachment_blob(&sha256)` 水化（缺失降级占位）。保留 `supportsVision === false` 发送阻断与降级（自定义 `None` 仍放行）、OpenAI Chat 工具图聚合为后续 `user` 消息、OpenAI Responses `input_image`、Anthropic 原生 `image` 与 `context-manager` 第 1 层 `micro_prune`。

4. **Tauri 自定义受控协议 `attachment://` 与极简桌面拖拽**
   - 通过 `register_uri_scheme_protocol("attachment", ...)` 只读提供 `<db_parent>/attachments/{64位小写hex}.{png|jpg|webp|gif}`（返回 `Content-Type`、`Cache-Control: public, max-age=31536000, immutable` 与 `X-Content-Type-Options: nosniff`，非法或缺失返回 `404`），更新 `tauri.conf.json` CSP `img-src 'self' attachment: http://attachment.localhost asset: data:`；在首个消费波（[T-139](../../specs/T-139-single-track-tool-images-and-timeline-view.md)）导出带安全守卫的 `attachmentUrl(sha256, mediaType): string | null`（校验 64 位小写 hex、受支持光栅 MIME 及 `isTauriDesktop() && typeof win.__TAURI_INTERNALS__?.convertFileSrc === "function"`，不满足时返回 `null` 由组件安全降级）并同步删除 `DetailOpenProvider`，再于 [T-141](../../specs/T-141-attachment-url-cutover-and-drop-get-data.md) 删 `get_attachment_data`（39 -> 38 命令）与前端 64 项缓存池。
   - 删 `watch_image_drops`、`ImageDropEventDto` 及 `image_intake.rs` 200 余行多级 TOCTOU 祖先遍历、macOS 根别名特判与 `read_verified_image_bytes`（随 `LocalFile` 退场同步瘦身），收口为拒绝空白与 `.`/`..` 片段、对叶文件以 `symlink_metadata` 拦截符号链接/重解析点、由单次 `fs::canonicalize` 展开中间目录（天然兼容 macOS `/var`/`/tmp`）并对真实规范目标复核 `protected_paths`、`20 MiB` 限额与 `inspect_image_bytes` 魔数；仅在 `src/services/chat.ts` 调用 `getCurrentWebview().onDragDropEvent` -> `read_image_files(paths)`，`capabilities/default.json` 仅向 `main` 授予 `"core:event:allow-listen"` 与 `"core:event:allow-unlisten"`（严禁 `allow-emit*`/`default`/`*`）。

5. **极简克制的前端 UI**
   - 遵循 [设计令牌](../../design/tokens.md) 与 [反模式清单](../../design/anti-patterns.md)：输入舱仅保留紧凑圆角方图（角标 `1`/`2`/`3` + `×`，点击插 `"图 N "`，去文件名药丸）；用户气泡仅保留圆角缩略图（`>= 2` 张显角标）；点击用户图与 `read` 工具详情共用极简 `Dialog` 灯箱；工具详情直连 `<img src={attachmentUrl(...)} loading="lazy" />` + 简洁路径，404 由 `onError` 切到紧凑 `"图片不可用"` 占位块，双向清理 `formatAttachmentBytes`。

## 备选方案与放弃原因

1. **保留服务端 `image` 缩放、64 MiB 缓存与流前降级循环**：需长期维护 6,000 余行重型编解码/两档压缩/同轮快照状态机并绑定 `image` 传递依赖，与桌面助手按需原图缩放及单轨设计背离。
2. **保留 `watch_image_drops` 私有 `Channel`**：避免放开 `core:event:allow-listen/unlisten`，但需维持独立 `Channel` 槽与窗口事件桥接；在禁用 `emit*`/`*`、全仓禁导 `@tauri-apps/api/event`、严格 CSP 与 `read_image_files` 光栅校验下可控。

## 后果（好的和坏的）

- **正向后果**：回退 `#254`/`#255` 约 6,000 行冗余后端代码及 `image` crate，叠加单轨去重与 `attachment://` 渲染改造后净精简幅度极大；消除双份存储、Base64 IPC 往返与跨轮状态耦合。
- **负向后果与注意点**：① 删除 `agent-core` 红区测试 `image_fallback_loop.rs` 需按 `harness/test-waivers.json` 登记被删测试函数并由人类合并；② 移除服务端降采样后，未压缩大图（`<= 5 MiB`）原样送模依赖客户端选图/粘贴压缩守住 `2048 px` / `5 MiB`。

## 如何机械地守住这个决策

- `storage-sqlite` 与 `memory_storage_parity` 锁死 Schema v13 两表外键、`INSERT OR IGNORE`、两层零引用回收、500 MiB `updated_at_ms ASC` LRU、`.tmp`/孤儿清扫与拒绝 Base64 落盘；
- `agent-core` `manifest.rs`/`layering.rs` 锁死零重依赖（含禁用 `image`/`png`/`gif` 等像素解码库）及 `tool_dispatch` 全路径外置；
- `src-tauri` `config_contract.rs` 与 `acl.rs` 锁死 38 命令、仅 `allow-listen/unlisten`（`emit*`/`default`/`*` 恒拒绝）与 `attachment://` 404 防穿越边界；
- `eslint.config.js`、`frontend-hygiene.test.ts`、`bun run ipc:check`、`design-guard` 与 `e2e/step-timeline.spec.ts` 锁死 `@tauri-apps/api/event` 禁用、`onDragDropEvent` 限 `src/services/`、契约零漂移、404 降级展示与亮/暗双模式合规。
