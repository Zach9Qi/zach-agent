---
status: done
updated: 2026-12-13
task: T-141
---

# T-141：`ImageRef` 增补 `sha256`、淘汰 `get_attachment_data` 与全量切流 `attachment://`

依据 [ADR-0031](../architecture/adr/0031-minimal-dedup-image-pipeline.md)、[ADR-0010](../architecture/adr/0010-tauri-ipc-streaming-and-window-shell.md)、[设计令牌](../design/tokens.md) 与 [反模式清单](../design/anti-patterns.md)；前置依赖 [T-137](T-137-ui-remove-cross-turn-refs-and-filename-labels.md)、[T-138](T-138-attachment-protocol-and-minimal-drag-drop.md)、[T-139](T-139-single-track-tool-images-and-timeline-view.md) 与 [T-140](T-140-runtime-per-message-image-hydration.md)。

## 目标

为 `ContentBlock::ImageRef` 增补 `#[serde(default)] sha256` 以在不修改 Schema v12 的前提下彻底摆脱 `get_attachment_data`：用户气泡、灯箱与 `ReadDetailView` 全量切流 `attachment://`，删除 `get_attachment_data`（39 -> 38 命令）与前端 64 项 Base64 缓存池，重写 `AttachmentViews.test.tsx` 并统一新会话图片兜底标题为 `"图片消息"`。

## 范围

- 做：
  - `crates/agent-core/src/ir/mod.rs`：为 `ContentBlock::ImageRef` 增补 `#[serde(default)] sha256: String`（暂留 `attachment_id`/`seq_no`/`filename` 不动 Schema v12 回退计数语义，旧字段与 `#[serde(default)]` 于 `T-142` 随 Schema v13 一并清除；T-141 窗口期内若读到旧 v12 消息空 `sha256`，水化按 `[Image N: unavailable]` 且前端按 `"图片不可用"` 安全降级）。同步更新 `crates/agent-core/tests/{ir_capability.rs, react_loop.rs}`、`crates/context-manager/src/{tests/estimate.rs, tests/pipeline.rs, prune/tests.rs}`、`crates/storage-sqlite/tests/storage_sqlite.rs` 与三家 `crates/provider-*/src/tests/encode.rs` 字面量。
  - `crates/agent-runtime`：`turn_runner/prep.rs::build_user_attachment_message` 写入 `rec.sha256` 并与 `session_ops.rs` 移除 `first_attachment_name`（图片空文本首轮新会话标题统一兜底 `"图片消息"`）；`image_hydration.rs` 用户消息改为调用 `storage.load_attachment_blob(&sha256)` 水化（删 `resolve_attachment` 旧分支，空 `sha256` 直接降级占位）；`session_projection.rs` 直接从 `ContentBlock::ImageRef.sha256` 投影 `SessionAttachmentDto`（删除 `project_session_detail_with_attachments`、`src/lib.rs` 中对其 `pub use` 与 `context_support.rs` 的 `list_session_attachments` 调用）；`attachment_ops.rs` 删除 `get_attachment_data`；同步更新 `src/runtime/tests/{image_intake_and_hydration.rs, memory_storage_parity.rs}` 与 `tests/{ipc_projection/session_and_trace.rs, chat_bridge/image_attachments.rs}`。
  - `crates/runtime-dto` & `src-tauri`：删除 `GetAttachmentDataInput`、`AttachmentDataDto`、`AttachmentDataStatusDto` 与 `get_attachment_data` 命令（39 -> 38 命令）；将 `SessionAttachmentDto` 收敛为 `{ sha256, mediaType, byteSize, width, height }`；同步 `build.rs`、`commands.rs`、`lib.rs`、`capabilities/default.json`、自动生成权限、`config_contract.rs` 与 `ipc_contract/acl.rs`。
  - `src/`：`bun run ipc:sync`；`services/chat.ts` 删除 `getAttachmentData`；`AttachmentViews.tsx` 删除 64 项 Base64 缓存池、`requestedRef`、`lruOrderRef` 与反查状态，收敛为管理 `{ lightboxImage, openLightbox }` 的极简上下文；`image-attachments.ts` 清理 `#253` 缓存淘汰辅助函数（`observeElementInView`、`recordLruCacheHit`、`trimLruKeys`）并确认 `formatAttachmentBytes` 已无残留引用；用户气泡、灯箱与 `ReadDetailView` 共用 `openLightbox` 并直接通过 `attachmentUrl(sha256, mediaType)` 渲染 `<img src={url} loading="lazy" />`（`url === null` 或 `onError` 时切至 `"图片不可用"` 紧凑占位，图标 + 简短文案）；**重写 `#253` 新增的 `AttachmentViews.test.tsx`（删除 `getAttachmentData` 64 项缓存淘汰重拉用例，改为验证 `attachment://` 直连渲染、`null`/404 `onError` `"图片不可用"` 占位与灯箱打开/关闭交互）**；`session-helpers.ts`（含 `deriveSessionTitle` 与新会话乐观标题回退）及 `src/test/tauri-mock/session-stream.ts` 移除 `filename` 依赖并将纯图首轮兜底标题统一改为 `"图片消息"`（同步 `session-helpers.test.ts`）；更新 `src/features/chat/state/use-chat-stream-runner.test.tsx`、`tauri-mock`、`frontend-hygiene.test.ts`（38 命令）、`image-attachments.test.*`、`ChatMessageList.tsx` 及 `e2e/`（沿用 `T-139` 的 Playwright `page.route` 协议拦截与仅对预期 404 测试资源放行对应 `console.error` 守卫）。
- 不做：
  - 不改 SQLite Schema v12 表列、不删 `ContentBlock::ImageRef` 的 `attachment_id`/`seq_no`/`filename`、`NewAttachment.filename` 与 `Storage::load_attachment`/`list_session_attachments`（归 `T-142` 收尾），也不改 20 MiB 原件直入库契约与移除前端 Canvas 缩放流水线（归 `T-143`）。

## 行为规格

1. **零 `get_attachment_data` 与全量 `attachment://` 直连**：
   - 给定历史用户图或工具图，打开历史会话或展开工具详情时不发起任何 `get_attachment_data` IPC 调用，直接通过 `attachment://`（Windows 为 `http://attachment.localhost/`）懒加载并共用极简 `Dialog` 灯箱；404 图片由 `onError` 切为 `"图片不可用"` 占位。
2. **LRU 后轻量投影与 38 项命令契约**：
   - 给定 LRU 删除某条引用原件，`get_session_detail` 仍从消息 `ContentBlock::ImageRef.sha256` 还原 `SessionAttachmentDto` 供界面渲染 404 降级块；纯图片首轮新会话乐观标题与后端一致为 `"图片消息"`；`config_contract`、`acl` 与 `frontend-hygiene` 一致校验 38 项命令；Schema v12 回退 `attachment_seq_counter` 既有测试保持全绿。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core`、`storage-sqlite`、`context-manager`、三家 `provider-*`、`agent-runtime`、`runtime-dto --features ts-export`、`bun run ipc:check` 与 `src-tauri` 38 命令契约/ACL 通过 | `cargo test -p agent-core -p storage-sqlite -p context-manager -p provider-anthropic -p provider-openai-chat -p provider-openai-responses -p agent-runtime`; `cargo test -p runtime-dto --features ts-export`; `bun run ipc:check`; `cargo test -p zach-agent` |
| A2 | 前端单测（含重写后的 `AttachmentViews.test.tsx`）、`e2e/step-timeline.spec.ts`、ESLint（`design-guard` 零未豁免报错）、亮/暗双模式核验（[tokens.md](../design/tokens.md)/[anti-patterns.md](../design/anti-patterns.md)）与全仓门禁通过 | `bun run test`; `bun run lint`; `bunx playwright test e2e/step-timeline.spec.ts`; `python harness/bin/hx.py gate` |

## 设计要点

- 通过先在 `ContentBlock::ImageRef` 增补 `sha256` 而不删旧字段，使 `T-141` 聚焦于前后端 `attachment://` 切流、删除 `get_attachment_data` 与缓存池，将体量较大的 Schema v13 与 `Storage` SPI 清理隔离到 `T-142`。

## 待澄清

无。
