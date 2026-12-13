---
status: todo
updated: 2026-12-13
task: T-137
---

# T-137：全量切流 `attachment://`、淘汰 `get_attachment_data` 与前端缓存池

依据 [ADR-0031](../architecture/adr/0031-minimal-dedup-image-pipeline.md)、[ADR-0010](../architecture/adr/0010-tauri-ipc-streaming-and-window-shell.md)、[设计令牌](../design/tokens.md) 与 [反模式清单](../design/anti-patterns.md)；前置依赖 [T-133](T-133-ui-remove-cross-turn-refs-and-filename-labels.md)、[T-134](T-134-attachment-protocol-and-minimal-drag-drop.md)、[T-135](T-135-single-track-tool-images-and-timeline-view.md) 与 [T-136](T-136-runtime-per-message-image-hydration.md)。

## 目标

为 `ContentBlock::ImageRef` 增补 `sha256`（暂留 v12 旧字段以维持 `snapshots.rs` 序号不变量）并将 `SessionAttachmentDto` 切换为基于 `sha256` 的最终轻量化结构；用户气泡、灯箱与 `read` 工具详情全量直连 `attachment://`，彻底删除 `get_attachment_data` IPC 命令、前端 64 项 Base64 缓存池与 `DetailOpenProvider`。

## 范围

- 做：
  - `crates/agent-core/src/ir/{mod.rs, image.rs}`：为 `ContentBlock::ImageRef` 增补 `sha256: String`（暂留 `attachment_id`/`seq_no`/`filename` 不动 Schema v12 回退计数语义，旧字段于 T-138 随 Schema v13 一并清除）；`build_user_message_with_attachment_records` 写入 `rec.sha256`。同步 `storage-sqlite` 与三家 `provider-*` 测试字面量补 `sha256`。
  - `crates/agent-runtime`：`image_hydration.rs` 用户消息改为统一调用 `storage.load_attachment_blob(&sha256)`（删 `resolve_attachment` 旧分支）；`session_projection.rs` 直接从 `ContentBlock::ImageRef` 投影 `SessionAttachmentDto`（删除 `project_session_detail_with_attachments` 与 `context_support.rs` 中的 `list_session_attachments` 调用）；`attachment_ops.rs` 删除 `get_attachment_data`（以及仅服务它的历史扫描逻辑）。
  - `crates/runtime-dto` & `src-tauri`：删除 `GetAttachmentDataInput`、`AttachmentDataDto`、`AttachmentDataStatusDto` 与 `get_attachment_data` 命令（39 -> 38 命令）；将 `SessionAttachmentDto` 简化为 `{ sha256, mediaType, byteSize, width, height }`；同步 `build.rs`、`commands.rs`、`lib.rs`、`capabilities/default.json`、自动生成权限、`config_contract.rs` 与 `ipc_contract/acl.rs`。
  - `src/`：执行 `bun run ipc:sync`；`services/chat.ts` 删除 `getAttachmentData`；删除 `timeline/detail-open-context.ts` 与 `StepTimelineRows.tsx` 中的 `<DetailOpenProvider>`；`AttachmentViews.tsx` 删除 64 项 Base64 缓存池、`requestedRef`、`useEnsureAttachmentData` 与状态反查，收敛为仅管理 `{ lightboxImage, openLightbox }` 的极简上下文；`MessageAttachmentTile` 与 `AttachmentLightbox` 使用 `<img src={attachmentUrl(att.sha256, att.mediaType)} loading="lazy" />` 并经 `onError` 切到统一紧凑 `"图片不可用"` 占位方块（图标 + 简短文案）；为 `ReadDetailView` 接入共用 `openLightbox`；`session-helpers.ts`（含 `deriveSessionTitle` 与新会话乐观标题回退）及 `src/test/tauri-mock/session-stream.ts` 移除 `filename` 依赖并将纯图首轮兜底标题统一改为 `"图片消息"`（同步更新 `session-helpers.test.ts`）；同步清理 `ui-chat.ts`、`ChatMessageList.tsx`、`tauri-mock`、`frontend-hygiene.test.ts`（38 命令）及 `e2e/`（沿用 T-135 的 Playwright `page.route` 协议拦截与仅对预期 404 测试资源放行对应 `console.error` 守卫）。
- 不做：
  - 不改 SQLite Schema v12 表列、不删 `ContentBlock::ImageRef` 的 `attachment_id`/`seq_no`/`filename`、不改 `NewAttachment.filename` 与 `Storage::load_attachment`/`list_session_attachments`（统一归 T-138 随 Schema v13 收尾）。

## 行为规格

1. **零 Base64 IPC 历史与工具直连渲染**：
   - 给定已持久化用户图或工具图，当打开历史会话或展开 `read` 工具详情时，那么前端不发起任何 `get_attachment_data` IPC 调用，直接通过 `attachment://`（或 Windows `http://attachment.localhost/`）懒加载图片；点击用户缩略图与工具缩略图均弹出同一极简 `Dialog` 灯箱；404 图片由 `onError` 切为紧凑 `"图片不可用"` 占位块；纯图片首轮新会话乐观标题与后端一致为 `"图片消息"`。
2. **LRU 后仍保留轻量化投影与 38 项命令契约**：
   - 给定 LRU 删除了某条已引用附件的原件，那么 `get_session_detail` 依然从消息 `ContentBlock::ImageRef` 还原 `SessionAttachmentDto`，界面呈现 404 降级块；`config_contract`、`acl` 与 `frontend-hygiene` 一致校验 38 项命令且无死类型；Schema v12 回退 `attachment_seq_counter` 既有测试保持全绿。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | Rust 全仓编译及 `agent-core`、`storage-sqlite`、`context-manager`、三协议与 `agent-runtime` 水化/投影单测通过 | `cargo test -p agent-core -p storage-sqlite -p context-manager -p provider-anthropic -p provider-openai-chat -p provider-openai-responses -p agent-runtime` |
| A2 | `runtime-dto`、`bun run ipc:check`、38 项命令配置与 ACL 契约通过 | `cargo test -p runtime-dto --features ts-export`; `bun run ipc:check`; `cargo test -p zach-agent` |
| A3 | 前端单测、E2E `e2e/step-timeline.spec.ts`、全仓门禁通过，且 `design-guard` 零未豁免报错并核验亮/暗双模式 404 占位与灯箱符合 [tokens.md](../design/tokens.md) 与 [anti-patterns.md](../design/anti-patterns.md) | `bun run test`; `bun run lint`; `bunx playwright test e2e/step-timeline.spec.ts`; `python harness/bin/hx.py gate` |

## 设计要点

- 由于 `ContentBlock::ImageRef` 在持久化时即携带 `sha256` 与尺寸/体积元数据，历史投影无需再查 `session_attachments` 表，从源头消除 LRU 清理导致的元数据缺失。

## 待澄清

无。
