---
status: todo
updated: 2026-12-13
task: T-137
---

# T-137：前端前置减负：移除跨轮 `#N` 引用与标签，保留 EXIF 缩放与后缀同步

依据 [ADR-0031](../architecture/adr/0031-minimal-dedup-image-pipeline.md)、[设计令牌](../design/tokens.md) 与 [反模式清单](../design/anti-patterns.md)。

## 目标

在不改动后端与 IPC 契约的前提下，移除前端跨轮 `#N` 选图弹窗、Markdown 芯片、悬停双向高亮与文件名/元信息标签，将输入舱与气泡图片改为紧凑极简形态，并完整保留 `#253` 的 Canvas EXIF 方向缩放与重编码后缀同步修复。

## 范围

- 做：
  - `src/features/chat/attachments/AttachmentViews.tsx`：删除 `ImageReferencePopover`、`CandidateThumb`、`ImageRefChip` 与 `hoveredSeqNo` 双向高亮；`AttachmentLightbox` 删除 `"引用 #N"` 按钮与 `formatAttachmentBytes` 尺寸/体积副标题；`ComposerAttachmentStrip` 改为紧凑圆角方图（无文件名药丸，仅缩略图、1-based 局部角标 `1`/`2`/`3` 与紧凑 `×` 按钮，点击缩略图插入 `"图 {idx} "`，`×` 不冒泡）；`MessageAttachmentTile` 移除 `#seqNo filename` 文字与状态拼接，仅保留圆角缩略图并在多图（`>= 2`）时角落展示 `1`/`2`/`3` 角标（单图无角标），且全部缩略图与灯箱的 `alt`/`aria-label`/`title` 改用局部序号（如 `"图 1"`）不再依赖 `filename`。暂留 `AttachmentProvider` 64 项 Base64 缓存及 `#253` LRU 视口重拉逻辑直至 `T-141`。
  - `src/features/chat/MarkdownContent.tsx`：删除 `remarkImageRefs` AST 插件、`attachmentSeqNos` 与 `ImageRefChip` 渲染接入。
  - `src/features/chat/message/ChatMessageList.tsx`：删除 `ImageRefChip`、`splitImageRefTokens` 导入及 `UserMessageRow` 中的 `knownSeqNos` 芯片拆分，用户正文按普通段落折行渲染。
  - `src/features/chat/attachments/image-attachments.ts`、`use-composer-attachments.ts`、`ChatComposer.tsx`、`slash-commands.ts`、`ChatWorkspace.tsx`、`use-chat-stream-runner.ts`：删除 `ImageReferencePopover` 触发、光标解析、`buildAttachmentCandidates`、`extractAttachmentMention`、`splitImageRefTokens`、`nextAttachmentSeqNo`、`pruneRemovedReferencedIds`、`collectSessionAttachments` 与 `ComposerDraft.referencedAttachmentIds`；暂留 `#253` 新增的 `defaultBrowserRasterLoader` 基于 `naturalWidth`/`naturalHeight` 的 EXIF 方向缩放、`alignFilenameExtension` 与内部 `PendingImageAttachment.filename`（Canvas 缩放重编码随 `T-143` 切换原件直入库时移除，EXIF 与后缀对齐在当前窗口期仍保活）；`formatAttachmentBytes` 按双向收口规则处理——移除 `AttachmentViews.tsx` 唯一本波调用后，若 `tool-result-views.tsx` 仍调用则暂留导出至 `T-139` 删除，否则本波一并移除。
  - 同步更新测试：`AttachmentViews.test.tsx` 适配局部序号（无 `#N`/文件名）的 `MessageAttachmentTile` 按钮与图片可访问名称（保持 `#253` 64 项淘汰重拉验证直至 `T-141` 重写）；`image-attachments.test.ts` 保留 `alignFilenameExtension` 与 EXIF 缩放测试并删除已删纯函数用例；同步更新 `MarkdownContent.test.tsx`、`image-attachments.test.tsx`、`use-chat-stream-runner.test.tsx` 与 `tool-presenters.test.tsx`（从 `mkCtx` 移除 `attachmentsBySeqNo`、`knownSeqNos`、`hoveredSeqNo`、`setHoveredSeqNo`）。
- 不做：
  - 不改 Rust、`runtime-dto`、`getAttachmentData` 或 `tool-result-views.tsx`（由 `T-138`～`T-143` 处理）；不在此波移除前端 Canvas 缩放流水线（归 `T-143` 随原件直入库一并移除）。

## 行为规格

1. **跨轮引用静默去除与 EXIF 修复保留**：
   - 给定用户在输入框键入 `@` 或 `#1`，不弹出历史选图菜单，发送载荷不含 `referencedAttachmentIds`，Markdown 正文 `#1` 作为普通文本渲染；选中/重编码图片时仍按 `naturalWidth`/`naturalHeight` 等比缩放且同步对齐后缀名。
2. **输入舱极简方图与气泡角标**：
   - 给定待发送队列有 `N` 张图，`ComposerAttachmentStrip` 仅呈圆角方图、角落 `1..N` 与 `×`（无文件名标签），点击缩略图插入 `"图 {idx} "` 且点 `×` 不触发插入；用户消息气泡 `1` 张图无角标、`>= 2` 张图角落显示 `1`/`2`/…，点击打开极简 `Dialog` 灯箱（无文件名/体积徽章、无历史引用按钮）。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 前端单测（含 `AttachmentViews.test.tsx`、`image-attachments.test.*`、`MarkdownContent.test.tsx`、`use-chat-stream-runner.test.tsx`）、类型与 ESLint 全绿 | `bun run test`; `bun run typecheck`; `bun run lint` |
| A2 | 样式仅用 [tokens.md](../design/tokens.md) 语义类，`design-guard` 零未豁免报错，内置浏览器核验亮/暗双模式输入舱/气泡/灯箱符合 [anti-patterns.md](../design/anti-patterns.md) 第 2 节 | `python harness/bin/hx.py gate` |

## 设计要点

- 保留 `#253` 的 Canvas EXIF 方向矫正与 `alignFilenameExtension`，避免在 `T-142` 删除 `filename` 前出现前端重编码后触发后端扩展名校验失败的窗口期。

## 待澄清

无。
