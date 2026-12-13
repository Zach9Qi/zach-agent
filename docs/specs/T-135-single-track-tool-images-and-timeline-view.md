---
status: todo
updated: 2026-12-13
task: T-135
---

# T-135：工具读图单轨外置、`image_intake` 瘦身与工具详情直连 `attachment://`

依据 [ADR-0031](../architecture/adr/0031-minimal-dedup-image-pipeline.md)、[ADR-0003](../architecture/adr/0003-layering-enforcement.md)、[设计令牌](../design/tokens.md) 与 [反模式清单](../design/anti-patterns.md)；前置依赖 [T-134](T-134-attachment-protocol-and-minimal-drag-drop.md)。

## 目标

彻底取消 `ToolImageRef::LocalFile` 与 `Attachment` 双轨分裂：`tool-fs::read` 经统一外置管道按 `SHA-256` 落盘，随 `LocalFile` 退场同步瘦身 `image_intake.rs` 路径校验，全链路水化统一通过 `sha256` 读取，时间轴工具详情直接通过 `attachment://` 渲染缩略图。

## 范围

- 做：
  - `crates/agent-core`：在 `ir/image.rs` 新增零依赖纯 Rust `encode_base64` 与 `AttachmentBlob { media_type, bytes }`；将 `ToolImageRef` 由二元枚举改为单一结构体 `{ sha256, media_type, width, height, byte_size }`，简化 `redact_tool_image_ref`；`Storage` 新增 `load_attachment_blob(&self, sha256: &str) -> Result<Option<AttachmentBlob>, CoreError>`（同步 `NoopStorage`）；`runtime/tool_image_ext.rs` 统一产出新 `ToolImageRef { sha256, ... }`。
  - `crates/tool-fs/src/read.rs`：保留魔数/扩展名校验与 `MAX_IMAGE_FILE_BYTES`（5 MiB）上限，产出 `[Text("[image <display_path> <w>x<h> <byte_size>B]"), ToolResultContent::Image(ImageSource::Base64 { .. })]`（使用 `agent_core::encode_base64`，零新增 Cargo 依赖）。
  - `crates/storage-sqlite` & `crates/agent-runtime`：`storage-sqlite/{attachments.rs, redact.rs}` 与 `memory_storage/attachments.rs` 实现 `load_attachment_blob`；`image_hydration.rs` 将工具图水化合并为单一 `load_attachment_blob(&sha256)` 路径，移除 `ImageHydrationHook` 的 `workspace_root` 与 `protected_paths` 字段及 `prep.rs` 传入；删除 `image_intake.rs` 的 `read_verified_image_bytes`、逐级祖先目录重遍历与 macOS 根别名特判，将 `intake_image_files` 收口为：拒绝空白与 `.`/`..` 片段、对叶文件以 `symlink_metadata` 拦截符号链接/重解析点、由单次 `fs::canonicalize` 展开中间目录并对真实规范目标复核 `protected_paths`、`20 MiB` 上限与魔数，同步更新 `image_intake_and_hydration.rs` 中过时的中间目录软链拒收用例（改为覆盖“经目录软链指向受保护路径必须拒绝、指向普通目录按真实目标校验后允许；叶文件软链/重解析点恒拒绝”）；`session_projection.rs` 与 `attachment_ops.rs` 适配新结构体。
  - `crates/context-manager`（`estimate.rs`、`pipeline/micro_prune.rs`、`pipeline/summarize.rs`）与 `crates/provider-common/src/encode.rs`（及三协议单测）：收口 `ToolImageRef` 单结构体，继续保持第 1 层 `micro_prune` 折叠旧步骤工具图引用与三协议未水化 fail-closed。
  - `crates/runtime-dto/src/trace.rs`、`src/types/ipc-chat.generated.ts`、`src/services/chat.ts`、`src/test/tauri-mock/router.ts`、`src/features/chat/trace-steps.format.test.ts`、`src/features/chat/timeline/{step-format.ts, tool-output-parsers.ts, tool-result-views.tsx}` & `e2e/step-timeline.spec.ts`：`ToolImageRefDto` 改为无 `kind` 扁平结构体 `{ sha256, mediaType, width, height, byteSize }`；在 `src/services/chat.ts` 新增并导出基于 `convertFileSrc` 的 `attachmentUrl(sha256, mediaType)`（与本波 `ReadDetailView` 首个生产调用方同波落地）；同步更新 `tauri-mock/router.ts` 与 `trace-steps.format.test.ts`；`ReadDetailView` 删除 `local_file` 卡片、`ToolAttachmentPreview` 与 MIME/体积/提示语标签堆砌，改为简洁路径与 `<img src={attachmentUrl(sha256, mediaType)} loading="lazy" />`（`onError` 切到 `"图片不可用"` 紧凑占位方块；若 `T-133` 已合入致 `image-attachments.ts#formatAttachmentBytes` 成为最后零引用导出，则同波删除该导出及单测，反之由后合入者清理）；`e2e/step-timeline.spec.ts` 通过 Playwright `page.route` 拦截 `http://attachment.localhost/**` 与 `attachment://localhost/**` 返回测试图或 `404`，并仅对明确声明的预期 `404` 测试资源放行对应 `console.error`，保持其余运行时错误零容忍。
- 不做：
  - 不改 SQLite Schema v12 表结构、`ContentBlock::ImageRef` 或 `get_attachment_data`（分别由 T-136～T-138 处理）。

## 行为规格

1. **工具读图单轨去重落盘**：
   - 给定代理调用 `read` 读取工作区图片（且未触发 `protected_paths`），当 `tool_dispatch` 处理完成/取消输出时，那么图片按 `SHA-256` 存入统一 `attachments/` 与 `attachment_blobs`，Trace 与历史 `ToolOutputDto` 仅含 `{ sha256, mediaType, width, height, byteSize }` 且零 Base64、零宿主机绝对路径。
2. **统一水化、精简 `image_intake` 与微裁剪保留**：
   - 给定历史会话包含工具 `ImageRef`，当发起新一轮模型请求时，那么 `ImageHydrationHook` 直接按 `sha256` 从存储读取原图并水化（缺失或 `supports_vision == Some(false)` 时降级占位）；旧步骤工具图依然由 `context-manager::micro_prune` 折叠；用户选图/拖放经单次 `canonicalize` 展开中间目录后对真实规范目标复核 `protected_paths`（经目录软链指向受保护路径必拒、叶文件软链/重解析点必拒）。
3. **工具时间轴极简直连展示**：
   - 给定 `read` 步骤包含工具图片，当用户展开工具详情时，那么仅见简洁路径与 `<img src="attachment://..." loading="lazy" />`；当图片已被清理 404 时，展示紧凑 `"图片不可用"` 占位。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core` 分层与纯 Rust `encode_base64`/外置单测、`tool-fs` 读图、三协议单测及 `context-manager` `micro_prune` 通过 | `cargo test -p agent-core -p tool-fs -p context-manager -p provider-common -p provider-anthropic -p provider-openai-chat -p provider-openai-responses` |
| A2 | `storage-sqlite` 与 `agent-runtime` 统一 `load_attachment_blob`、工具图水化及 `runtime-dto`/`bun run ipc:check` 通过 | `cargo test -p storage-sqlite -p agent-runtime`; `cargo test -p runtime-dto --features ts-export`; `bun run ipc:check` |
| A3 | 工具视图单测、E2E `e2e/step-timeline.spec.ts`、全仓门禁及亮/暗双模式（[tokens.md](../design/tokens.md)/[anti-patterns.md](../design/anti-patterns.md)）核验通过 | `bun run test`; `bunx playwright test e2e/step-timeline.spec.ts`; `python harness/bin/hx.py gate` |

## 设计要点

- 由 `tool-fs::read` 短暂输出 `ImageSource::Base64` 再由 `agent-core::tool_dispatch` 统一落盘，在不打破 `tool-fs` 零存储依赖分层边界的前提下，使 `read` 与未来任意产图工具天然共用同一 SHA-256 去重与安全降级通道。

## 待澄清

无。
