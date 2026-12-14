---
status: todo
updated: 2026-12-14
task: T-146
---

# T-146：图片预览灯箱顶栏复制与下载按钮 UI

依据 [tokens.md](../design/tokens.md)、[anti-patterns.md](../design/anti-patterns.md)、[patterns.md](../design/patterns.md) 与 [ADR-0031](../architecture/adr/0031-minimal-dedup-image-pipeline.md)；前置依赖 [T-144](T-144-composer-image-chips-and-lightbox-cleanup.md) 与 [T-145](T-145-image-copy-save-ipc.md)。

## 目标

在图片预览灯箱（`AttachmentLightbox`）顶栏标题右侧、`×` 关闭按钮左侧增加“复制”与“下载”操作按钮，覆盖消息气泡、工具 `read` 详情与输入舱待发胶囊（含 `blob_ref` 与 `inline`）三类入口，并提供复制勾号反馈与内联错误降级。

## 范围

- 做：
  - `src/lib/ui/dialog.tsx`：为 `DialogProps` 增加可选 `headerActions?: ReactNode` 插槽，在顶栏右侧 `×` 关闭按钮左侧渲染（单测补充覆盖）。
  - `src/features/chat/attachments/use-composer-attachments.ts`、`AttachmentViews.tsx`、`ChatComposer.tsx` 与 `src/features/chat/timeline/tool-result-views.tsx`：
    - 扩展 `LightboxImage` 携带结构化 `source?: ImageAttachmentInput` 与可选 `suggestedName?: string`；
    - 三类入口打开灯箱时补齐 `source` 与合理 `suggestedName`（气泡与输入舱传标题如 `"图 1"`，工具 `read` 详情传路径）；
    - `AttachmentLightbox` 顶栏通过 `headerActions` 挂载“复制”（`Copy`，成功后短暂切为 `Check` + `text-accent`）与“下载”（`Download`，调用 `saveImage`，取消无报错），不可用态/非桌面态禁用、进行中防重入、失败时在灯箱内就近展示语义错误条；
    - 清零 `harness/arch-baseline.json#dead_exports` 中的临时导出记录。
  - 补充并更新 `dialog.test.tsx` 与 `AttachmentViews.test.tsx`（及必要的桌面夹具更新）。
- 不做：
  - 不修改后端 Rust、IPC 契约或 `src-tauri` 权限（已在 [T-145](T-145-image-copy-save-ipc.md) 交付）。
  - 不恢复灯箱底部“关闭”操作栏。

## 行为规格

1. **三类入口统一操作**：
   - 给定从消息气泡缩略图、工具 `read` 详情或输入舱图片胶囊（含 `blob_ref` 与剪贴板粘贴 `inline`）打开 `AttachmentLightbox`；
   - 那么顶栏标题右侧、`×` 关闭按钮左侧显示「复制图片」与「下载图片」图标按钮（复用 `size="icon-md"` 与 `16px` 线性图标）。
2. **复制反馈与保存取消语义**：
   - 点击「复制图片」调用 `copyImage({ source })` 成功后短暂显示勾号反馈（1.5s 自动恢复），失败展示内联错误且不伪报成功；
   - 点击「下载图片」调用 `saveImage({ source, suggestedName })`，用户在系统保存框取消（`{ saved: false }`）时不报错，保存失败时展示内联错误；操作进行中防止重复触发。
3. **不可用与非桌面态兜底**：
   - 当图片加载失败（`onError`）、缺少结构化 `source` 或处于非桌面预览态时，复制与下载按钮呈禁用态。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `Dialog`、`AttachmentLightbox` 三类入口复制/下载/取消/失败/禁用状态单测、类型检查与 ESLint 全绿，且 `arch-baseline.json#dead_exports` 清零 | `bun run test`; `bun run typecheck`; `bun run lint` |
| A2 | 样式仅用 [tokens.md](../design/tokens.md) 语义类，`design-guard` 零未豁免报错，全仓门禁通过，并在亮/暗双模式内置浏览器核验灯箱顶栏符合 [anti-patterns.md](../design/anti-patterns.md) 第 2 节 | `python harness/bin/hx.py gate` |

## 设计要点

- `Dialog` 通过 `headerActions` 插槽保持通用原语无业务耦合；灯箱顶栏沿用 `Button variant="plain" size="icon-md"` 与 `×` 关闭按钮尺寸和焦点环对齐。
- 复用定时器安全清理模式实现图片复制瞬态反馈，防止卸载或连击造成状态错乱。

## 待澄清

无。
