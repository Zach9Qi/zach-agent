---
status: doing
updated: 2026-12-14
task: T-144
---

# T-144：输入舱行内图片引用胶囊、`#` 待发选图菜单与极简灯箱去底栏

依据 [设计令牌](../design/tokens.md)、[反模式清单](../design/anti-patterns.md) 与 [ADR-0031](../architecture/adr/0031-minimal-dedup-image-pipeline.md)。

## 目标

用户在输入舱点击已附加的待发缩略图或键入 `#` 选择待发图片时，光标处插入带极简图片线性图标的原子胶囊标识（如 `图 1`），支持悬停与缩略图双向高亮及点击打开灯箱大图；同时移除灯箱底部多余的“关闭”操作栏。手动输入的普通文本“图1”以及用户消息气泡、助手回复均保持现状不变。

## 范围

- 做：
  - `src/features/chat/composer/composer-segments.ts`：新增结构化分段纯函数模块（`ComposerSegment`、`normalizeComposerSegments`、`serializeComposerSegments`、`insertImageRefSegment`、`replaceRangeWithImageRef`、`removeAttachmentRefsFromDraft`、`extractImageRefQuery`、`filterPendingImageCandidates`），不依赖 React/DOM。
  - `src/features/chat/composer/slash-commands.ts`：扩展 `ComposerDraft` 可选 `segments?: readonly ComposerSegment[]`（无引用胶囊时省略，`text` 始终与序列化结果同步）；同步更新 `areComposerDraftsEqual`、`extractSlashQuery` 与 `applyComposerTextChange`（并导出 `applyComposerSegmentsChange`）。
  - `src/features/chat/composer/ComposerEditor.tsx`：新增基于受控 `contentEditable` 与 React Portal 原子胶囊的输入舱编辑器（保留 `role="textbox"`、`aria-multiline="true"`、`aria-label="输入消息"`、IME 合成守卫、纯文本粘贴、`Shift+Enter` 换行、整块 `Backspace`/`Delete` 删胶囊、选区复制/剪切序列化为 `"图 N"`、以及与原输入舱一致的 `min-h-11 max-h-[min(140px,22vh)]` 滚动高度约束）。
  - `src/features/chat/composer/ImageRefMenu.tsx`：新增 `#` 待发选图浮层（与 `SlashCommandMenu` 共用 `popover-bounds.ts`、`option-navigation.ts` 与 `useDismissibleLayer`，仅在存在待发图片且非命令态时响应 `#`，展示缩略图与 `图 N`，支持键盘导航与点击替换 `#query` 为图片胶囊，悬停/高亮联动缩略图条）。
  - `src/features/chat/composer/ChatComposer.tsx`、`src/features/chat/attachments/use-composer-attachments.ts`、`src/features/chat/attachments/AttachmentViews.tsx`、`src/styles.css`：
    - 接入 `ComposerEditor` 与 `ImageRefMenu`；
    - 悬停输入舱胶囊同步高亮对应待发缩略图，悬停待发缩略图或 `#` 菜单候选项同步高亮对应目标；
    - 点击输入舱胶囊直接调用 `openLightbox` 预览对应待发原图（支持 `blob_ref` 与 `inline`）；
    - 移除某张待发图片时自动移除输入舱内对应胶囊并重编剩余胶囊序号与 `draft.text`；
    - `AttachmentLightbox` 移除底部冗余“关闭”底栏，保留顶栏右上角关闭按钮、点击遮罩与 `Escape` 关闭。
  - 更新既有测试并补齐纯函数与集成单测（`composer-segments.test.ts`、`image-attachments.test.tsx`、`AttachmentViews.test.tsx`、`ChatWorkspace*.test.tsx`）。
- 不做：
  - 不改后端 Rust、IPC 契约或 `src-tauri` 权限与 CSP；不恢复跨轮历史 `#N` 回注；
  - 不改已发送的用户消息气泡与助手回复正文的纯文本渲染；
  - 灯箱顶栏“复制 / 下载”依赖 Tauri 宿主能力，拆至独立后端+UI 批次交付。

## 行为规格

1. **仅通过缩略图点击或 `#` 菜单生成原子胶囊，手打文本不受影响**：
   - 给定输入舱挂载 2 张待发图片，当用户直接键入 `"图1 和 图 2"` 时，正文保持普通文本、零图片胶囊；
   - 当用户点击第 1 张缩略图，或键入 `#` / `#2` 并在 `#` 浮层选中第 2 张图时，光标处（或替换 `#2`）插入不可局部编辑的胶囊（`Image` 线性图标 + `图 1` / `图 2`），`draft.text` 同步为对应 `"图 1"` / `"图 2"` 文本。
   - 给定当前无待发图片（即使历史消息含图片），键入 `#` 或 `#1` 不弹出选图菜单。
2. **胶囊原子编辑、删图重编号与发送序列化**：
   - 给定输入框内有 `[图 1]` 与 `[图 2]` 胶囊，当光标紧邻胶囊后按 `Backspace`（或前按 `Delete`）时一次删除整块胶囊；
   - 当在待发附件条点击 `×` 移除第 1 张图时，输入框内指向第 1 张图的胶囊自动移除，指向原第 2 张图的胶囊自动重编号为 `图 1` 且 `draft.text` 同步更新；
   - 发送消息时发送内容为序列化后的 `"图 N"` 文本，消息气泡与助手回复维持纯文本渲染。
3. **双向悬停联动与点击开灯箱**：
   - 给定输入框内存在 `[图 2]` 胶囊，悬停该胶囊时待发附件条第 2 张缩略图高亮，悬停该缩略图时对应胶囊同步高亮；点击该胶囊直接打开对应图片的灯箱。
4. **灯箱去除冗余底栏**：
   - 打开任意来源（消息气泡、工具读图或输入舱胶囊）的图片灯箱时，仅展示顶栏标题与右上角关闭按钮及图片主体，无底部“关闭”操作栏；点击右上角关闭按钮、遮罩或按 `Escape` 可关闭。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 前端单测（含 `composer-segments.test.ts`、`AttachmentViews.test.tsx`、`image-attachments.test.tsx`、`ChatWorkspace*.test.tsx`）、类型与 ESLint 全绿 | `bun run test`; `bun run typecheck`; `bun run lint` |
| A2 | 样式仅用 [tokens.md](../design/tokens.md) 语义类，`design-guard` 零未豁免报错，全仓门禁与输入舱滚动几何 E2E 通过，亮/暗双模式核验输入舱胶囊、`#` 菜单与无底栏灯箱符合 [anti-patterns.md](../design/anti-patterns.md) 第 2 节 | `python harness/bin/hx.py gate`; `bun run test:e2e -- e2e/settings-providers-policy.spec.ts` |

## 设计要点

- **受控 DOM + Portal 原子胶囊**：`ComposerEditor` 的 `contentEditable` 容器不由 React 直接协调文本子节点（避开中文 IME 合成与浏览器换行导致的 reconciler 冲突），仅在外部草稿变更或胶囊插删时按逻辑偏移量同步 DOM；每个 `image_ref` 胶囊托管于 `contentEditable="false"` 的 `<span>` 宿主节点并通过 `createPortal` 渲染 React 组件（含 `lucide-react` `Image` 图标、动态重编号与悬停高亮态），切换悬停状态或重编号时不重置编辑器选区。
- **`ComposerDraft` 向下兼容**：`draft.text` 始终保持序列化纯文本，纯文本草稿省略 `segments`，确保流式发送器、会话标题派生与既有斜杠命令提交路径零破坏。

## 待澄清

无。
