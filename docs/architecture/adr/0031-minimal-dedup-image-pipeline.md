---
status: proposed
updated: 2026-12-13
---

# ADR-0031 极简 SHA-256 单轨去重图片链路与受控协议渲染（取代 ADR-0030）

## 背景

[ADR-0030](0030-multimodal-image-attachments-and-retention.md) 落地了多模态外置存储与三级清理，但引入了显著复杂度：`LocalFile` 与 `Attachment` 双轨分裂、`session_attachments` 冗余字段与复合 `CHECK` 约束、跨轮 `#N` 编号与 `reattached` 回注、`watch_image_drops` 私有通道与 200 余行多级 TOCTOU 祖先目录校验、`get_attachment_data` Base64 IPC 与 64 项前端缓存池、`DetailOpenProvider`、`ImageReferencePopover`/`remarkImageRefs` AST 插件及气泡/工具详情文件名与元信息标签堆砌。首个正式版本前不做迁移与兼容，直接重构为单轨极简方案（[T-133](../../specs/T-133-ui-remove-cross-turn-refs-and-filename-labels.md)～[T-138](../../specs/T-138-schema-v13-dedup-storage-and-filename-removal.md) 全部落地后，将 0030 标记为 `superseded`）。

## 决策

1. **所有图片统一 SHA-256 单轨去重存储与 Schema v13**
   - 用户上传/粘贴/拖拽、`tool-fs::read` 及未来任何工具返回的图片，统一按原始字节 SHA-256 存入 `<db_parent>/attachments/{sha256}.{ext}`（`app_data_dir` 或 `e2e-harness` 隔离目录），跨会话跨来源全局只存一份原件。
   - 保持零循环分层（[ADR-0003](0003-layering-enforcement.md)）：`agent-core::ir::image` 提供纯 Rust `encode_base64`/`decode_base64_strict`，`tool-fs::read` 魔数校验后输出 `ToolResultContent::Image(ImageSource::Base64 { .. })`，由 `agent-core::runtime::tool_image_ext` 在所有退出路径统一外置为单一结构体 `ToolImageRef { sha256, media_type, width, height, byte_size }`；彻底删除 `ToolImageRef::LocalFile`、`AttachmentOrigin`、`{session_id}:att:{seq_no}` / `{session_id}:tool:...` 拼接 ID 及全部 `filename` 元数据（`read` 仅在文本块与 `arguments.path` 展示路径；图片首轮空文本会话标题回退 `"图片消息"`）。
   - SQLite 升级至 `CURRENT_SCHEMA_VERSION = 13`（直接删库重建）：移除 `sessions.attachment_seq_counter`；`attachment_blobs(sha256 PRIMARY KEY, media_type, byte_size, width, height, created_at_ms)` 与 `session_attachments(session_id, message_seq, sha256, PRIMARY KEY(session_id, message_seq, sha256))`（外键 `session_id ON DELETE CASCADE`、`sha256 REFERENCES attachment_blobs(sha256)`，写入用 `INSERT OR IGNORE` 允许同消息重复引用同一原件），数据库 `messages` / `traces` 依然严禁落盘 Base64。
   - 清理收敛为 2 层与启动孤儿清扫：① `delete_session` / `rewind_session` 事务内删除 `session_attachments` 关联行并立即回收零引用 blob 与磁盘文件；② 启动时异步执行 `500 MiB` 配额静默 LRU，跳过运行中会话，按 `sessions.updated_at_ms ASC` 删除最旧会话的 `session_attachments` 行并回收零引用 blob，同时清扫 `.tmp` 与孤儿磁盘文件。

2. **单条消息内 1-based 局部编号与统一水化**
   - 彻底移除 `attachment_seq_counter`、`seq_no`、回退重算、`SendMessageInput.referenced_attachment_ids`、`reattached`、`ImageReferencePopover`、`remarkImageRefs`、双向悬停高亮及灯箱历史引用按钮。
   - `ImageHydrationHook` 按条处理：对每条 `Role::User` 消息内图片按出现顺序从 `1` 编号并插轻量锚点（如 `[Image 1]`、`[Image 2]`），对所有 `Role::User` 与 `Role::Tool` 图片统一调用 `Storage::load_attachment_blob(&sha256)` 水化（缺失降级占位）。保留非视觉模型（`supportsVision === false`）发送阻断与水化降级、OpenAI Chat 工具图聚合为后续 `user` 消息、OpenAI Responses `input_image`、Anthropic 原生 `image` 块，以及 `context-manager` 第 1 层 `micro_prune` 对旧步骤工具图的折叠（用户图永不微裁剪）。

3. **Tauri 自定义受控协议 `attachment://` 直连渲染**
   - 通过 Tauri 2.13 `register_uri_scheme_protocol("attachment", ...)` 在宿主注册受控只读协议：仅接受 `GET` 与 `/{64位小写hex}.{png|jpg|webp|gif}`（拒绝任何路径片段、查询串或编码字符），从 `<db_parent>/attachments/` 返回字节、`Content-Type` 与 `Cache-Control: public, max-age=31536000, immutable`（加 `X-Content-Type-Options: nosniff`），非法或缺失统一返回 `404`（零主机路径暴露）。
   - 更新 `src-tauri/tauri.conf.json` CSP `img-src 'self' attachment: http://attachment.localhost asset: data:`；前端在 `src/services/chat.ts` 通过 `@tauri-apps/api/core::convertFileSrc("${sha256}.${ext}", "attachment")` 统一生成跨平台 URL（macOS/Linux `attachment://localhost/...`、Windows `http://attachment.localhost/...`）。
   - 彻底删除 `get_attachment_data` IPC 命令（命令数 39 -> 38）、`AttachmentDataDto` / `AttachmentDataStatusDto`、缺失反查扫描、前端 64 项 Base64 缓存池及 `DetailOpenProvider`。

4. **极简原生桌面拖拽与读图防线**
   - 保留前端 Canvas 压缩（最长边 `<= 2048px`、`<= 5 MiB`，GIF 直通，单消息 `<= 10` 张）、后端 `inspect_image_bytes` 魔数与非零宽高校验、`5 MiB` 入库 / `20 MiB` 选图初读上限及 `protected_paths` 校验。
   - 删除 `watch_image_drops` `Channel`、`ImageDropEventDto`、`ImageDropSubscription`、`WindowEvent::DragDrop` 转发及 `image_intake.rs` 中 200 余行逐级祖先目录重遍历与 macOS 根别名特判；收口为清晰可测的单一防线：拒绝空白与 `.`/`..` 片段、对叶文件以 `symlink_metadata` 拦截符号链接/重解析点、由单次 `fs::canonicalize` 展开中间目录（天然兼容 macOS `/var`/`/tmp`）并对真实规范目标复核 `protected_paths`、`20 MiB` 上限与魔数。
   - 前端仅在 `src/services/chat.ts` 调用 `getCurrentWebview().onDragDropEvent` 捕获原生拖放路径，再调用受控 IPC `read_image_files(paths)` 复走 `ChatRuntime::intake_image_files`；`capabilities/default.json` 仅向 `main` 窗口新增最小事件权限 `"core:event:allow-listen"` 与 `"core:event:allow-unlisten"`，同时严禁 `allow-emit`、`allow-emit-to`、`default` 与 `*`。

5. **极简克制的前端 UI**
   - 遵循 [设计令牌](../../design/tokens.md) 与 [反模式清单](../../design/anti-patterns.md)：输入舱预览条改为紧凑圆角方图（角标局部序号 `1`/`2`/`3` + 紧凑 `×` 移除按钮，去文件名药丸，点图插入 `"图 1 "`，`×` 不冒泡）；用户气泡仅展示干净圆角缩略图（`>= 2` 张时角标 `1`/`2`/`3`，单图无角标）；点击用户图或工具 `read` 详情图共用极简 `Dialog` 灯箱（无元信息徽章、无历史引用按钮）；`read` 工具详情直接用 `<img src={attachmentUrl(...)} loading="lazy" />` + 简洁路径；404 由 `onError` 切到统一紧凑占位块（图标 + `"图片不可用"`）。

## 备选方案与放弃原因

1. **保留 `watch_image_drops` 私有 `Channel` 以完全禁止 `core:event:*`**：可避免授权 `core:event:allow-listen/unlisten`，但需长期维护 `Channel` 状态槽、窗口事件监听器与 `ImageDropEventDto` 序列化。Tauri 2.13 的 `core:event:allow-listen` 虽无法按事件名细粒度限定，但配合只读权限（不放开 `emit`/`default`/`*`）、`main` 本地源绑定、`default-src 'self'` CSP 与 `read_image_files` 只读受校验光栅图守卫，风险可控且大幅减负。
2. **保留 `filename` 字段**：仅用于 UI 标签、首轮兜底标题或拼接锚点；UI 与模型提示均已无需文件名，彻底删除可消灭 `sanitize_attachment_filename`、`MAX_ATTACHMENT_FILENAME_CHARS` 与全栈字符串透传。
3. **一次性大 PR 全仓切换**：单 PR 变更将超过 `1,500` 行生产代码与 `45` 个文件，违反 PR 预算与前后端分离原则；拆为 6 个独立可编译、全门禁绿灯的纵切波次后风险显著降低。

## 后果（好的和坏的）

- **正向后果**：存储/IR/IPC/前端四层彻底单轨化，消除双轨维护、Base64 IPC 往返与跨轮状态耦合；历史会话可借助系统 WebView 原生缓存与 `loading="lazy"` 瞬时渲染，代码库净删约 2,000 余行。
- **负向后果与注意点**：① `core:event:allow-listen/allow-unlisten` 授予后，`main` 窗口理论上可监听其他 Tauri 内部事件，需依靠禁用 `emit*`、`@tauri-apps/api/event` 导入禁令及严格 CSP 防御；② `tool-fs::read` 改为短暂经内存传递 `ImageSource::Base64`（`<= 5 MiB`）再由 `tool_image_ext` 转存，较此前 `LocalFile` 引用多一次 5 MiB 以内的编码/解码开销，但只在工具读图瞬间发生且绝不落盘。

## 如何机械地守住这个决策

- `storage-sqlite` 测试校验 Schema v13 两表外键、去重插入、`delete_session`/`rewind_session` 零引用回收、`updated_at_ms ASC` 500 MiB LRU、`.tmp`/孤儿清扫及 `append_messages`/`append_traces` 拒绝 Base64。
- `agent-core` `layering.rs` 与单测校验零依赖边界、`encode_base64`/`decode_base64_strict` 与 `tool_dispatch` 全路径外置。
- `src-tauri` `config_contract.rs` 与 `acl.rs` 校验 38 项命令同步、`core:event:` 仅允许 `allow-listen`/`allow-unlisten`（`emit`/`emit-to`/`default`/`*` 恒拒绝）、`attachment://` 协议合法性校验与 `404` 边界。
- `eslint.config.js`、`frontend-hygiene.test.ts`、`bun run ipc:check` 与 `design-guard` 校验 `@tauri-apps/api/event` 全仓禁用、`onDragDropEvent` 仅限 `src/services/`、TS 契约零漂移与亮/暗设计规范合规。
