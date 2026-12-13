---
status: todo
updated: 2026-12-13
task: T-139
---

# T-139：工具读图单轨外置、`image_intake` 瘦身与工具详情直连 `attachment://`

依据 [ADR-0031](../architecture/adr/0031-minimal-dedup-image-pipeline.md)、[ADR-0003](../architecture/adr/0003-layering-enforcement.md)、[设计令牌](../design/tokens.md) 与 [反模式清单](../design/anti-patterns.md)；前置依赖 [T-136](T-136-revert-image-budget-scaling-and-fallback.md) 与 [T-138](T-138-attachment-protocol-and-minimal-drag-drop.md)。

## 目标

彻底取消 `ToolImageRef::LocalFile` 与 `Attachment` 双轨分裂：`tool-fs::read` 经统一外置管道按 `SHA-256` 落盘，全链路水化按 `sha256` 读取；随 `LocalFile` 退场同步瘦身 `image_intake.rs`，并在首个消费波导出 `attachmentUrl` 供时间轴工具详情直连渲染。

## 范围

- 做：
  - `crates/agent-core`：在 `ir/image.rs` 新增纯 Rust `encode_base64` 与 `AttachmentBlob { media_type, bytes }`；将 `ToolImageRef` 收敛为单结构体 `{ sha256, media_type, width, height, byte_size }`，简化 `redact_tool_image_ref`；`Storage` 新增 `load_attachment_blob(&self, sha256: &str)`（含 `NoopStorage`）；`runtime/tool_image_ext.rs` 统一产出新 `ToolImageRef`。
  - `crates/tool-fs/src/read.rs`：保留魔数/扩展名校验与 `MAX_IMAGE_FILE_BYTES`（5 MiB），改输出 `[Text("[image <display_path> <w>x<h> <byte_size>B]"), ToolResultContent::Image(ImageSource::Base64 { .. })]`（使用 `agent_core::encode_base64`，零新增依赖）。
  - `crates/storage-sqlite` & `crates/agent-runtime::InMemoryStorage`：实现 `load_attachment_blob(&sha256)`；简化 `storage-sqlite/src/redact.rs`。
  - `crates/agent-runtime`：`image_hydration` 将工具图水化合并为单一 `load_attachment_blob(&sha256)` 路径，与用户图共用 `T-136` 收敛的 `image_prepare` 发送尺寸与按需编解码规则，移除 `ImageHydrationHook` 的 `workspace_root`/`protected_paths` 字段及 `prep.rs` 传参；**在 `image_intake.rs` 一并删除 `read_verified_image_bytes` 与 200 余行多级 TOCTOU 祖先目录遍历、macOS 根别名特判及 `verify_child_dir_no_drift`**，将 `intake_image_files` 收口为：拒绝空白与 `.`/`..` 片段、对叶文件以 `symlink_metadata` 拦截符号链接/重解析点、由单次 `fs::canonicalize` 展开中间目录（天然兼容 macOS `/var`/`/tmp`）并对真实规范目标复核 `protected_paths`、20 MiB 与魔数校验，同步更新 `image_intake_and_hydration.rs` 中过时的中间目录软链拒收用例（覆盖经目录软链指向受保护路径必拒、指向普通目录按真实目标校验后允许、叶文件软链/重解析点恒拒）；更新 `session_projection.rs` 与 `attachment_ops.rs`。
  - `crates/context-manager`（`estimate.rs`、`pipeline/{micro_prune.rs, summarize.rs}`）与 `crates/provider-common/src/encode.rs`（及三协议单测）：收口单结构体 `ToolImageRef`，保持第 1 层 `micro_prune` 折叠旧步骤工具图与三协议 fail-closed。
  - `crates/runtime-dto/src/trace.rs`、`src/types/ipc-chat.generated.ts`、`src/services/{chat.ts, chat.test.ts}`、`src/test/tauri-mock/router.ts`、`src/features/chat/timeline/{step-format.ts, tool-output-parsers.ts, tool-result-views.tsx, StepTimelineRows.tsx, detail-open-context.ts}` & `e2e/step-timeline.spec.ts`：`ToolImageRefDto` 改为无 `kind` 扁平结构体 `{ sha256, mediaType, width, height, byteSize }`；在 `services/chat.ts` 导出带安全守卫的 `attachmentUrl(sha256, mediaType): string | null`（校验 64 位小写 hex、白名单光栅 MIME 与 `isTauriDesktop() && typeof win.__TAURI_INTERNALS__?.convertFileSrc === "function"`，向 `convertFileSrc` 传无前导斜杠的 `"${sha256}.${ext}"` 防 `%2F` 误触 404，不满足时返回 `null` 绝不抛 `TypeError`，在 `services/chat.test.ts` 补非桌面与缺桥接单测）；删除 `timeline/detail-open-context.ts` 与 `StepTimelineRows.tsx` 中的 `<DetailOpenProvider>` 包裹（避免移除 `ToolAttachmentPreview` 后触发 `useDetailOpen` 死导出门禁）；同步更新 `tauri-mock/router.ts`、`tool-output-parsers.test.ts`、`trace-steps.format.test.ts` 与 `tool-presenters.test.tsx`（删除原 `DetailOpenProvider` 懒加载测试，改测 `attachmentUrl` 与 `null`/404 降级）；`ReadDetailView` 删除 `local_file` 卡片、`ToolAttachmentPreview` 与 `formatReadImageMeta`（按双向收口规则处理 `formatAttachmentBytes`：若 `AttachmentViews.tsx` 已无导入则本波一并移除该函数及单测，否则留待后合入波清理），改呈简洁路径与 `<img src={url} loading="lazy" />`（`url === null` 或 `onError` 时切到 `"图片不可用"` 紧凑占位）；`e2e/step-timeline.spec.ts` 通过 Playwright `page.route` 拦截 `http://attachment.localhost/**` 与 `attachment://localhost/**` 返回测试图或 `404`，并仅对明确声明的预期 `404` 测试资源放行对应 `console.error`，保持其余运行时错误零容忍。
- 不做：
  - 不改 SQLite Schema v12 表列、`ContentBlock::ImageRef`、`get_attachment_data` 或 20 MiB 原件直入库契约（由 `T-140`～`T-143` 收口）。

## 行为规格

1. **工具读图单轨去重与简化防线**：
   - 给定 `read` 工具读取受支持图片，`tool_dispatch` 将其按 `SHA-256` 存入统一 `attachments/`，`ToolOutputDto` 仅携带 `{ sha256, mediaType, width, height, byteSize }`，零 Base64 与宿主机绝对路径；`image_intake.rs` 对选图/拖放路径仍拦截符号链接、`protected_paths` 与非光栅文件。
2. **工具时间轴直连 `attachment://` 与 404 降级**：
   - 给定展开 `read` 工具详情，直接渲染路径与 `<img src="attachment://..." loading="lazy" />`；当原件缺失返回 404 时，`onError` 确定性切至紧凑 `"图片不可用"` 占位。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core`、`tool-fs`、`context-manager`、三家 `provider-*` 与 `storage-sqlite` 全量通过 | `cargo test -p agent-core -p tool-fs -p context-manager -p provider-common -p provider-anthropic -p provider-openai-chat -p provider-openai-responses -p storage-sqlite` |
| A2 | `agent-runtime`（含精简 `image_intake` 与统一工具水化）、`runtime-dto --features ts-export` 与 `bun run ipc:check` 通过 | `cargo test -p agent-runtime`; `cargo test -p runtime-dto --features ts-export`; `bun run ipc:check` |
| A3 | 前端单测、`e2e/step-timeline.spec.ts`（含 404 占位守卫）、全仓门禁及亮/暗双模式视觉（[tokens.md](../design/tokens.md)/[anti-patterns.md](../design/anti-patterns.md)）通过 | `bun run test`; `bunx playwright test e2e/step-timeline.spec.ts`; `python harness/bin/hx.py gate` |

## 设计要点

- 仅当 `T-139` 需要消费 `attachmentUrl` 时才在 `src/services/chat.ts` 导出它，同时将 `image_intake.rs` 的祖先遍历瘦身绑定至 `LocalFile` 退场时刻，保持中间态安全边界不断档。

## 待澄清

无。
