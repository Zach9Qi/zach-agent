---
status: todo
updated: 2026-12-13
task: T-123
---

# T-123：多模态输入舱、双向 `#N` 引用灯箱与保留期设置界面

依据 [ADR-0030](../architecture/adr/0030-multimodal-image-attachments-and-retention.md)、[设计规范总览](../design/README.md)、[tokens.md](../design/tokens.md) 与 [anti-patterns.md](../design/anti-patterns.md)；前置依赖 [T-122](T-122-image-anchoring-rehydration-and-ipc.md)。

## 目标

交付遵循 Quiet Precision 规范的多模态前端垂直切片：在对话输入舱支持纯图与图文发送、多图粘贴/宿主受控拖拽与选图及 Canvas `<= 2048px` 缩放预处理，提供 `#N` 缩略图条、`@`/`#` 历史含图候选浮层、气泡与助手正文 `#N` 芯片双向联动、`Dialog` 灯箱预览、非视觉模型提示与设置页保留期限 `Select`。

## 范围

- 做：
  - `src/services/{chat,settings}.ts` 与 `src/features/chat/state/`：封装 `pickImageFiles`、`watchImageDrops`（基于 `tauri::ipc::Channel`，严禁使用被 ACL 拦截的 `@tauri-apps/api/event` / `onDragDropEvent`）、`getAttachmentData`、`setAttachmentRetentionDays` 及 `sendMessage` 的 `attachments` / `referencedAttachmentIds` 载荷；发送后用 `StartRunAck.attachments` 即时回填乐观消息中的权威 `#N`；更新 `src/dev/tauri-mock` 以支撑浏览器预览与测试。
  - 前端预处理工具：基于 WebView Canvas 对最长边 `> 2048px` 静态图等比缩放到 `<= 2048px`（保留 PNG Alpha 透明通道，按需压缩非透明大图，保持 GIF 原字节不丢帧），过 IPC 前校验单轮 `<= 10` 张与 `<= 5 MiB`。
  - 对话输入舱与交互：支持 `Ctrl+V` 粘贴、桌面原生拖放（经 `watchImageDrops` `Channel` 接收 `enter`/`leave`/`drop`）及浏览器预览 Web 拖放兜底、按钮调用 `pickImageFiles` 多选；存在待发图片时允许空正文纯图发送；输入舱上方克制 `#N` 缩略图条（支持删除、点击快捷插入 `#N`）；键入 `@`/`#` 弹出带缩略图候选浮层（涵盖本轮待发与本会话历史已发/已清理附件），选中历史图时显式写入 `referencedAttachmentIds`；当前模型 `supportsVision === false` 且存在待发图或显式未过期旧图引用时阻断发送并展示克制行内提示。
  - 消息渲染与灯箱：用户气泡展示 `#N` 缩略图（按需经 `getAttachmentData` 拉取并按 `attachmentId` 有界缓存 `data:` URI），空正文纯图消息省略正文 `<p>` 节点；`expiredAtMs != null` 显示克制占位 `#N filename · 已清理`；用户正文与助手 `MarkdownContent` 仅在非 `code`/`pre`/`a` 文本节点且命中本会话已知 `seqNo` 时将独立 `#N` 渲染为可交互芯片，支持双向悬停高亮，点击缩略图或活跃芯片打开 [dialog.tsx](../../src/lib/ui/dialog.tsx) 灯箱预览。
  - 设置页通用分组：复用 [select.tsx](../../src/lib/ui/select.tsx) 新增图片保留期限控件（`7 天`、`30 天`、`90 天`、`永久保留`，即时保存），并更新 [settings-index.ts](../../src/features/settings/settings-index.ts) 检索词。
- 不做：
  - 不修改 [patterns.md](../design/patterns.md)（文档字符数已接近 18,000 上限，界面契约以 [ADR-0030](../architecture/adr/0030-multimodal-image-attachments-and-retention.md) 与本规格为准）。
  - 本任务不包含设置页模型覆盖弹窗内的 `supportsVision` 编辑控件（保持单 PR 生产改动 `<= 800` 行）。

## 行为规格

1. **多方式选图、Canvas `<= 2048px` 规范化与纯图发送**：
   - `Ctrl+V` 粘贴剪贴板图片、桌面原生拖放（经 `watchImageDrops` `Channel` 接收并经同一缩放入口）与按钮调用 `pickImageFiles` 共用同一预处理与排队入口；静态图仅在最长边 `> 2048px` 时经 Canvas 等比缩放到 `2048px` 内（含 Alpha 透明 PNG 保持 `image/png`，无透明大图压缩导出；GIF 原字节直通）。
   - 单消息超过 `10` 张或处理后仍超 `5 MiB` 时拦截并展示内联错误；`ChatWorkspace` 在 `draft.trim() !== "" || pendingAttachments.length > 0` 且未被非视觉守卫拦截时允许发送。
2. **`#N` 编号预测、`@`/`#` 候选浮层与非视觉提示**：
   - 输入舱缩略图条按会话当前最大 `seqNo + 1` 连续标注 `#N`；点击缩略图在光标处插入 `#N`。
   - 键入 `@` 或 `#` 打开候选浮层（`bg-surface-raised border-hairline shadow-popover rounded-md`），展示待发图与本会话历史附件（缩略图、`#N`、文件名或“已清理”），支持键盘上下/回车/Esc 选择；仅当用户显式从浮层或历史图动作选中历史附件时收集至 `referencedAttachmentIds`（纯手打“修复 PR #1”不进入 `referencedAttachmentIds`）。
   - 当前所选模型 `resolvedMeta?.supportsVision === false` 且存在待发图或显式未过期旧图引用时，阻止提交并在输入舱展示克制内联提示引导切换视觉模型。
3. **气泡排版、分区对比度芯片与 `Dialog` 灯箱**：
   - 用户气泡附件区仅渲染紧凑缩略图与 `#N` 标签，无卡片套卡片；`content.trim() === ""` 时省略正文 `<p>`；`expiredAtMs != null` 时渲染 `#N filename · 已清理` 占位（`bg-surface-subtle border-hairline text-fg-secondary`）。
   - 芯片视觉区分容器底色以确保亮/暗双模式可辨识与 AA 对比度：
     - **用户气泡内（`bg-accent-tint` 容器）**：普通态 `bg-surface-raised border-hairline text-fg rounded-xs`，悬停/联动激活态 `bg-surface-raised border-accent text-accent`（禁止在 `bg-accent-tint` 内复用同底色 `bg-accent-tint`）；
     - **助手画布内（`bg-surface-canvas` 容器）**：普通态 `bg-surface-subtle border-hairline text-fg rounded-xs`，悬停/联动激活态 `bg-accent-soft border-accent-border text-accent`。
   - `MarkdownContent` 解析 `#N` 必须跳过 `<code>`、`<pre>`、`<a>` 节点，要求独立定界且仅对本会话已存在的 `seqNo` 生成可交互芯片；悬停任一芯片或对应缩略图时同步高亮同编号元素；点击缩略图或未过期芯片打开 [dialog.tsx](../../src/lib/ui/dialog.tsx) 灯箱展示大图、文件名与尺寸/体积。
4. **设置页保留期 `Select`**：
   - 使用既有 `Select` 组件（`w-60`，禁止原生 `<select>`），提供 `7 天`（`7`）、`30 天`（`30`）、`90 天`（`90`）、`永久保留`（`0`），切换后立即调用 `setAttachmentRetentionDays` 落盘并同步运行时状态。
5. **视觉约束**：
   - 全部色彩、边框、阴影与圆角严格使用 [tokens.md](../design/tokens.md) 语义类；禁止卡片套卡片、装饰渐变、彩虹标签或非必要说明小字（遵守 [anti-patterns.md](../design/anti-patterns.md)）。

## 验收项

遵循 [测试策略](../quality/testing-strategy.md)：纯逻辑与交互状态机由 Vitest 验证，不锁静态类名；视觉回归由 `design-guard` 与亮/暗双模式核验兜底。

| # | 验收标准 | 检验方式 |
|---|---|---|
| 1 | Canvas 缩放与格式保留、10 张/`5 MiB` 上限、纯图发送、`#N` 预测、乐观气泡合并、`@`/`#` 候选与 `referencedAttachmentIds` 收集、跳过 `code`/`pre`/`a` 的 `#N` 解析及非视觉拦截通过单测 | `bun run test` |
| 2 | TypeScript 全配置类型检查、ESLint（含禁止在 `src/` 导入 `@tauri-apps/api/event` 或调用 `onDragDropEvent` 守卫）、`design-guard`（含 `design-tokens.test.ts` 对比度核查）与门禁通过，且 [patterns.md](../design/patterns.md) 未被修改 | `bun run typecheck`; `bun run lint`; `python harness/bin/hx.py gate` |
| 3 | 在亮/暗双模式下通过内置浏览器核查输入舱缩略图条、`@`/`#` 浮层、纯图气泡、过期占位、用户气泡与助手画布 `#N` 芯片区分高亮、`Dialog` 灯箱与设置页 `Select`，符合 [anti-patterns.md](../design/anti-patterns.md) 第 2 节并回归既有冒烟 | 内置浏览器亮/暗双模式核验 + `bun run test:e2e e2e/smoke.spec.ts` |

## 设计要点

- 严控单 PR 生产代码 `<= 800` 行与变更文件 `<= 25` 个：Canvas 缩放与 `#N` 文本切分抽为独立纯函数模块，便于 Node 单测直接覆盖。
- `getAttachmentData` 返回的 `data:` URI 按 `attachmentId` 做有界缓存（切换会话释放），避免重渲染重复 IPC。
- 灯箱直接复用 `src/lib/ui/dialog.tsx`，保留期下拉直接复用 `src/lib/ui/select.tsx`。

## 待澄清

无。
