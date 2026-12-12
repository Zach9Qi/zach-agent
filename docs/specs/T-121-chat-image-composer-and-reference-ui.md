---
status: todo
updated: 2026-12-12
task: T-121
---

# T-121：多模态输入舱、双向 `#N` 引用灯箱与保留期设置界面

依据 [ADR-0030](../architecture/adr/0030-multimodal-image-attachments-and-retention.md)、[设计规范总览](../design/README.md)、[tokens.md](../design/tokens.md) 与 [anti-patterns.md](../design/anti-patterns.md)；前置依赖 [T-120](T-120-image-anchoring-rehydration-and-ipc.md)。

## 目标

交付遵循 Quiet Precision 规范的多模态前端垂直切片：在对话输入舱支持多图粘贴、拖拽与选图及 Canvas `<= 2048px` 缩放预处理，提供 `#N` 缩略图条、`@`/`#` 历史含图候选浮层、气泡与助手正文 `#N` 芯片双向联动、`Dialog` 灯箱预览、非视觉模型提示与设置页保留期限 `Select`。

## 范围

- 做：
  - `src/services/{chat,settings}.ts` 与 `src/features/chat/state/`：封装 `readImageFile`、`getAttachmentData`、`setAttachmentRetentionDays` 及 `sendMessage` 附件与 `referencedAttachmentIds` 载荷；发送后用 `StartRunAck.attachments` 即时回填乐观消息中的权威 `#N`。
  - 前端预处理工具：基于 WebView Canvas 对最长边 `> 2048px` 静态图等比缩放到 `<= 2048px`（保留 PNG 透明通道，按需压缩非透明大图，保持 GIF 原字节不丢帧），并在过 IPC 前校验单轮 `<= 10` 张与 `<= 5 MiB`。
  - 对话输入舱与交互：支持 `Ctrl+V` 粘贴、拖拽多图、按钮多选；输入舱上方克制 `#N` 缩略图条（支持删除、点击快捷插入 `#N`）；输入 `@`/`#` 弹出带缩略图候选浮层（涵盖本轮待发与本会话历史已发/已清理附件）；当前模型 `supportsVision === false` 时阻断发图或显式回注并展示克制行内提示。
  - 消息渲染与灯箱：用户气泡展示 `#N` 缩略图（按需经 `getAttachmentData` 拉取并缓存 `data:` URI），已过期清理附件显示克制占位 `#N filename · 已清理`；用户文本与助手 `MarkdownContent` 中的有效 `#N` 芯片支持双向悬停高亮，点击缩略图或有效芯片打开 `Dialog` 灯箱放大预览。
  - 设置页通用分组：使用 [select.tsx](../../src/lib/ui/select.tsx) 新增图片保留期限控件（`7 天`、`30 天`、`90 天`、`永久保留`，即时保存），并更新 [settings-index.ts](../../src/features/settings/settings-index.ts) 检索词。
- 不做：
  - 不修改 [patterns.md](../design/patterns.md)（文档字符数已接近 18,000 上限，界面契约以 [ADR-0030](../architecture/adr/0030-multimodal-image-attachments-and-retention.md) 与本规格为准）。
  - 本任务不包含设置页模型覆盖弹窗内的 `supportsVision` 编辑控件（保持单 PR 生产改动 `<= 800` 行；`ModelOverrideDto.supportsVision` 可随后续设置页增量迭代独立开放）。

## 行为规格

1. **多方式选图与 Canvas `<= 2048px` 规范化**：
   - `Ctrl+V` 粘贴剪贴板图片、向输入区拖入多图文件（桌面路径经 `readImageFile` 读取，Web File 经浏览器解码）与点击附件按钮多选共用同一预处理与排队入口。
   - GIF 原字节直通；静态图仅在最长边 `> 2048px` 时通过 Canvas 等比缩放到 `2048px` 内（含 Alpha 透明的 PNG 保持 `image/png`，无透明大图压缩导出）。单消息超过 `10` 张或单张处理后仍超 `5 MiB` 时拦截并展示清晰错误提示。
2. **`#N` 编号预测、`@`/`#` 候选浮层与非视觉提示**：
   - 输入舱缩略图条按会话当前最大 `seqNo + 1` 连续标注 `#N`；点击缩略图在光标处插入 `#N`。
   - 在输入区键入 `@` 或 `#` 时打开候选浮层（`bg-surface-raised border-hairline shadow-popover rounded-md`），按序展示当前待发图与本会话历史附件（缩略图、`#N`、文件名或“已清理”状态），支持上下键/回车/Esc 选择并自动收集跨轮引用的 `referencedAttachmentIds`。
   - 当当前所选模型 `resolvedMeta?.supportsVision === false` 且待发队列非空或存在跨压缩旧图引用时，发送动作阻止提交并在输入舱呈现克制提示引导切换视觉模型。
3. **气泡展示、双向悬停联动与 `Dialog` 灯箱**：
   - 用户气泡附件区仅渲染紧凑缩略图与 `#N` 标签，无外层卡片嵌套；当 `expiredAtMs != null` 时渲染 `#N filename · 已清理` 克制占位（`bg-surface-subtle border-hairline text-fg-secondary`），不触发报错弹窗。
   - 用户正文与助手 `MarkdownContent` 将命中本会话已知附件序号的 `#N` 渲染为可交互芯片（`rounded-xs`，悬停态使用 `bg-accent-tint border-accent-border text-accent`）；悬停任一芯片或对应缩略图时，会话消息流内同编号缩略图与芯片同步高亮；点击缩略图或未过期芯片打开 [dialog.tsx](../../src/lib/ui/dialog.tsx) 灯箱显示大图与尺寸/体积信息。
4. **设置页保留期 `Select`**：
   - 使用既有 `Select` 组件（`w-60`，禁止原生 `<select>`），提供 `7 天`（`7`）、`30 天`（`30`）、`90 天`（`90`）、`永久保留`（`0`），切换后立即调用 `setAttachmentRetentionDays` 落盘并同步运行时状态。
5. **视觉约束**：
   - 全部色彩、边框、阴影与圆角严格使用 [tokens.md](../design/tokens.md) 语义类；禁止卡片套卡片、装饰渐变、彩虹标签或无关说明小字（遵守 [anti-patterns.md](../design/anti-patterns.md)）。

## 验收项

遵循 [测试策略](../quality/testing-strategy.md)：纯前端逻辑状态由 Vitest 验证，不要求为静态样式类名写断言；视觉回归采用 `design-guard` 与亮/暗双模式截图/浏览器核查（不新增多余 `e2e/*.spec.ts` 用例）。

| # | 验收标准 | 检验方式 |
|---|---|---|
| 1 | Canvas 缩放与格式保留决策、10 张/`5 MiB` 上限、`#N` 编号预测、乐观气泡合并、`@`/`#` 候选匹配及非视觉模型拦截逻辑通过单测 | `bun run test` |
| 2 | TypeScript 全配置类型检查、ESLint 零警告、`design-guard` 与全仓门禁通过，且 [patterns.md](../design/patterns.md) 未被修改 | `bun run typecheck`; `bun run lint`; `python harness/bin/hx.py gate` |
| 3 | 在亮/暗双模式下通过内置浏览器核查输入舱缩略图条、`@`/`#` 浮层、过期占位、`#N` 双向高亮、`Dialog` 灯箱与设置页 `Select`，均符合 [anti-patterns.md](../design/anti-patterns.md) 第 2 节无裁剪、对比度与重叠缺陷，并回归既有冒烟 | 内置浏览器亮/暗双模式核验 + `bun run test:e2e e2e/smoke.spec.ts` |

## 设计要点

- 严控单 PR 生产代码 `<= 800` 行与变更文件 `<= 25` 个：Canvas 缩放与 `#N` 引用解析拆为独立纯函数模块，与 UI 组件解耦，使状态单测无需挂载整页 `ChatWorkspace`。
- `getAttachmentData` 返回的 `data:` URI 按 `attachmentId` 做有界内存缓存，切换会话时清理或复用，避免列表重渲染重复走 IPC。
- 图片灯箱直接复用 `src/lib/ui/dialog.tsx`，保留期下拉直接复用 `src/lib/ui/select.tsx`，不重复造基础弹窗或列表组件。

## 待澄清

无。
