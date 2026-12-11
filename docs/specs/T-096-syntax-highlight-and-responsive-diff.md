---
status: doing
updated: 2026-12-11
task: T-096
---

# T-096 前端语法高亮、展示一致性收口与响应式 Diff 视图

## 目标
在不引入运行时内联视觉样式与冗余内部工具名标识的前提下，为内置工具展开区、流内审批卡与助手 Markdown 代码块提供亮/暗双模式语义语法高亮，并让文件变更 Diff 按容器宽度在单栏 Unified 与双栏 Side-by-Side Split 之间自动切换。

## 范围
- **做**：
  - 引入 `lowlight` v3（基于 `highlight.js/lib/core` 静态按需注册 `rust`/`typescript`/`javascript`/`json`/`ini`/`markdown`/`css`/`python`/`bash`/`powershell`/`yaml`/`xml`/`sql`/`diff` 14 种工程语言），封装纯函数扩展名/fence 语言识别、逐行 AST 染色与大文件熔断（`> 64 KiB` / `> 1,500` 行 / 单行 `> 2,000` 字符自动降级纯等宽文本），纯 React `<span>` 渲染（零 `innerHTML`、零内联 `style`）。
  - 在 `src/styles.css` 三个主题块（`:root`、`@media (prefers-color-scheme: dark)`、`:root[data-theme="dark"]`）对称定义 7 个 `--syntax-*` 语义色并绑定 `.hljs-*` CSS 规则；同步更新 `docs/design/tokens.md` 与 `src/test/design-tokens.test.ts` 对比度矩阵，断言全部 `--syntax-*` 在 `surface-subtle`、`surface-subtle + success-soft`、`surface-subtle + danger-soft` 及双重浅底叠层上满足 WCAG AA `>= 4.5:1`。
  - 移除 `src/features/chat/timeline/tool-details.tsx` 中的 `BuiltinDetail` 与工具展开区原始工具名首行；对齐非终端工具（`read`/`write`/`edit`/`grep`/`find`/`terminals`）顶栏 + 滚动视口结构至 `InlineTerminalDetail` 风格（`overflow-hidden p-0` 单层 `bg-surface-subtle` + `border-b border-hairline` 顶栏 + `max-h-72` 独立滚动区，零框套框）。
  - 实现 `<ResponsiveDiffView />`（外层挂 `@container`）：容器宽 `< 640px` 呈单栏 Unified Diff（旧/新双行号槽 + 语义信号底 + 行内字符级差异高亮）；容器宽 `>= 640px`（命中 `@2xl:`）自动切双栏 Side-by-Side Split Diff（连续 `del`/`add` 成对对齐 + 缺侧空白占位槽，列内自动软折行保零横向溢出）；Diff 顶栏提供轻量单/双栏切换按钮供用户临时锁定视角。优先消费后端 `displayText` JSON `{ hunks }` 真实行号，审批卡与旧记录自动回退 `diffLines`。
  - 将语法高亮复用至 `read` / `write` 展开区（含 `read` 图片 Base64 原生限高预览）、`ApprovalCard` 写入/编辑预览（高风险保留 `bg-warning-soft` 与完整可见，不截断参数）与 `MarkdownContent` 代码块；核对并补齐 `grep` 按文件分组高亮展示、`find` 树/清单展示与 `terminals` 单行/输出解析，确认 `read`/`grep`/`find` 在 `process-projection.ts` 只读探索簇语义一致。
- **不做**：
  - 不修改 Rust 后端 Crate、IPC 契约或审批策略（由 T-095 交付完毕）。
  - 不接入异步 WASM 高亮器（如 `shiki`），不通过 `design-waiver` 绕过守卫。

## 行为规格
1. **语法高亮与熔断降级**
   - **给定**代码块或文件路径对应 14 种已注册语言（如 `.rs`/`.ts`/`.tsx`/`.toml`/`.ps1` 等）且文本不超过 `64 KiB`、`1,500` 行及单行 `2,000` 字符
   - **当**渲染 `read`/`write` 展开区、`ApprovalCard` 预览、`ResponsiveDiffView` 或 Markdown 围栏代码块时
   - **那么**同步经 `lowlight` HAST 拆行渲染为带 `.hljs-*` 类的 React `<span>` 树，由 `src/styles.css` 中的 `--syntax-*` 语义色驱动；任一熔断阈值触发或未知扩展名时，无损完整保留原始文本走纯等宽渲染。
2. **去除内部标识与框体对齐**
   - **给定**任意内置工具调用在时间轴或过程叙事流中展开
   - **当**用户展开查看详情时
   - **那么**不出现后端原始工具名首行（`read`/`write`/`edit`/`grep`/`find`/`terminals`）；带有顶栏的详情块采用单层 `bg-surface-subtle` 外壳 + `border-b border-hairline` 固定顶栏 + `max-h-72 overflow-auto` 内容视口，顶栏与滚动区视觉分离且无框套框。
3. **响应式 Diff（Unified ↔ Side-by-Side Split）**
   - **给定** `edit`、`write` 覆写态或 `ApprovalCard` 的 Diff 区块
   - **当**自动模式下容器宽 `< 640px` 时渲染双行号单栏 Unified Diff；容器宽 `>= 640px` 时渲染均分双栏 Side-by-Side Split Diff，连续增删成对对齐且单侧缺行以占位槽补齐；长行在列内软折行，无横向溢出；点击顶栏视图切换按钮可临时在双栏/单栏间手动切换。
   - **当** `edit` 单段超出 `MAX_DIFF_LINES`（400 行）时，按策略降级展示带语法高亮的原文/新文对照，审批场景保持参数 100% 完整展示。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `tokens.md`、`src/styles.css` 与 `src/test/design-tokens.test.ts` 对 7 个 `--syntax-*` 亮/暗双模式配色（含 `surface-subtle` 与 Diff/高亮叠层）对比度 >= 4.5:1 全数通过，`design-guard` 与 `frontend-hygiene` 零报错 | `bun run lint; bun run test -- src/test/design-tokens.test.ts src/test/design-guard.test.ts src/test/frontend-hygiene.test.ts` |
| A2 | 语法高亮语言映射、跨行注释/字符串拆行、64 KiB/1500 行/2000 字符熔断及 Diff 行内字符级差异/Split 配对逻辑通过单测 | `bun run test -- src/lib/code-highlight src/lib/line-diff.test.ts` |
| A3 | `BuiltinDetail` 已移除，`read`/`write`/`edit`/`grep`/`find`/`terminals`、`ApprovalCard` 与 `MarkdownContent` 高亮/Diff/图片渲染通过组件单测与门禁 | `bun run typecheck; bun run lint; bun run test` |
| A4 | E2E（含 `e2e/smoke.spec.ts`、`e2e/step-timeline.spec.ts`、`e2e/markdown-message.spec.ts`）亮暗双模式验证宽屏 Split / 窄屏 Unified 切换、复制按钮与零横向溢出，且 `hx.py gate` 全绿 | `bun run test:e2e; python harness/bin/hx.py gate --base main` |

## 设计要点
- 新增 `src/lib/code-highlight/`（`languages.ts`、`highlight-lines.ts`、`HighlightedCode.tsx`），遵守 `lib` 层无业务/类型依赖约束。
- 扩展 `src/lib/line-diff.ts` 增加 `pairDiffLinesToSplitRows`、`annotateUnifiedDiffRows` 与区间级字符差异计算 `computeInlineCharDiff`；与高亮分词区间合并输出无交叠 `<span>`。
- 新增 `src/features/chat/timeline/responsive-diff-view.tsx` 与 `src/features/chat/timeline/code-surface.tsx`，拆分控制视图状态与 JSX，遵循 `G-06` 复杂度上限（Props <= 15，`useState` <= 8）及 `h-*/max-h-*` 等 Tailwind 语义档位。
- 样式只使用 `docs/design/tokens.md` 语义类与 `--syntax-*` 变量，零内联 `style` 视觉属性，零 `dangerouslySetInnerHTML`，零 `design-waiver`。

## 待澄清
无
