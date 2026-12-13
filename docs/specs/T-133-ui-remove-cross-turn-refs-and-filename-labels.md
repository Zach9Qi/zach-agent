---
status: todo
updated: 2026-12-13
task: T-133
---

# T-133：前端前置减负：移除跨轮 `#N` 引用体系与重写极简预览/气泡

依据 [ADR-0031](../architecture/adr/0031-minimal-dedup-image-pipeline.md)、[设计令牌](../design/tokens.md) 与 [反模式清单](../design/anti-patterns.md)。

## 目标

在不改动后端与 IPC 契约的前提下，先行彻底清理前端跨轮 `#N` 选图弹窗、Markdown 芯片、悬停双向高亮与文件名标签，将输入舱预览与消息气泡图片收敛为克制紧凑的极简形态。

## 范围

- 做：
  - `src/features/chat/attachments/AttachmentViews.tsx`：删除 `ImageReferencePopover`、`CandidateThumb`、`ImageRefChip` 与 `hoveredSeqNo` 双向高亮；`AttachmentLightbox` 删除 `"引用 #N"` 按钮与冗余元信息徽章，仅保留大图与关闭/重试交互；`ComposerAttachmentStrip` 改写为紧凑圆角正方形缩略图卡片，移除文件名药丸与文字标签，仅保留缩略图、角落 1-based 局部序号角标（`1`/`2`/`3`）与紧凑 `×` 移除按钮（点图插入 `"图 1 "` 等局部引用，点 `×` 不冒泡）；`MessageAttachments` 移除文件名与状态文本拼接，保留圆角缩略图并在多图（`>= 2`）时角落展示 `1`/`2`/`3` 角标（单图不贴角标），且全部缩略图与灯箱的 `alt`/`aria-label`/`title` 改用局部序号（如 `"图 1"`）不再依赖 `filename`，暂留 `AttachmentProvider` 底层 `getAttachmentData` 取图逻辑直至 T-137 切换。
  - `src/features/chat/MarkdownContent.tsx`：删除 `remarkImageRefs` AST 插件、`attachmentSeqNos` 与 `ImageRefChip` 渲染接入。
  - `src/features/chat/message/ChatMessageList.tsx`：删除 `ImageRefChip`、`splitImageRefTokens` 导入及 `UserMessageRow` 中的 `knownSeqNos` 芯片拆分，用户正文按普通段落折行渲染。
  - `src/features/chat/attachments/image-attachments.ts`、`use-composer-attachments.ts`、`ChatComposer.tsx`、`slash-commands.ts`、`ChatWorkspace.tsx`、`use-chat-stream-runner.ts`：移除 `ImageReferencePopover` 触发与光标解析、`buildAttachmentCandidates`、`extractAttachmentMention`、`splitImageRefTokens`、`nextAttachmentSeqNo`、`pruneRemovedReferencedIds`、`collectSessionAttachments` 与 `ComposerDraft.referencedAttachmentIds`（暂在内部保留 `PendingImageAttachment.filename` 满足现有 `ImageAttachmentInput` 序列化，UI 零渲染；若 `T-135` 已合入致 `formatAttachmentBytes` 成为最后零引用导出，同步删除该导出及对应单测）。
  - 更新对应单测：`MarkdownContent.test.tsx`、`image-attachments.test.ts`、`image-attachments.test.tsx`、`use-chat-stream-runner.test.tsx` 与 `tool-presenters.test.tsx`（从 `mkCtx` 移除 `attachmentsBySeqNo`、`knownSeqNos`、`hoveredSeqNo`、`setHoveredSeqNo`）。
- 不做：
  - 不改 Rust、`runtime-dto`、Tauri 协议或 `getAttachmentData`（分别由 T-134～T-138 处理）；不改 `tool-result-views.tsx` 工具图片卡片（由 T-135 处理）。

## 行为规格

1. **跨轮引用彻底静默与去除**：
   - 给定用户在输入框键入 `@` 或 `#1`，当编辑或发送消息时，那么不弹出历史选图菜单，发送载荷不再携带 `referencedAttachmentIds`，Markdown 正文中的 `#1` 原样作为普通文本渲染且不出现悬停高亮或灯箱引用按钮。
2. **输入舱极简预览条**：
   - 给定待发送队列有 `N` 张图，当渲染 `ComposerAttachmentStrip` 时，那么每项仅呈现圆角方图缩略图、角标局部序号 `1..N` 与 `×` 按钮（无文件名标签）；点击缩略图在光标处插入 `"图 {idx} "`，点击 `×` 仅移除该项且不触发插入。
3. **用户消息气泡与灯箱**：
   - 给定用户消息带 `1` 张图，那么渲染干净圆角缩略图且不贴序号角标；给定带 `>= 2` 张图，那么每张图角落显示 `1`/`2`/…；点击缩略图打开极简 `Dialog` 灯箱看大图，无文件名或体积徽章。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 前端单测（纯函数、输入舱附件与预览、Markdown、`use-chat-stream-runner`）、TypeScript 与 ESLint 全绿 | `bun run test`; `bun run typecheck`; `bun run lint` |
| A2 | 样式仅用 [tokens.md](../design/tokens.md) 语义类，`design-guard` 零未豁免报错；通过内置浏览器核验亮/暗双模式输入舱方图、多图/单图气泡角标与灯箱符合 [anti-patterns.md](../design/anti-patterns.md) 第 2 节 | `python harness/bin/hx.py gate` |

## 设计要点

- 输入舱 `ComposerAttachmentStrip` 局部序号严格按当前 `pendingAttachments` 数组下标从 `1` 起算，不再叠加历史附件计数，为 T-136 后端 `[Image 1]` 对齐奠定前提；删除约 350+ 行跨轮引用与弹窗状态代码。

## 待澄清

无。
