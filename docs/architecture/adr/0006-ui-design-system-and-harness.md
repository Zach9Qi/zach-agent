---
status: accepted
updated: 2026-12-14
---

# ADR-0006 苹果风设计系统与防 AI 味 UI Harness

## 背景

M0 工程基建已收尾，M1 即将进入前端双栏窗口壳、对话流、原位步骤时间轴、流内审批卡与设置面板的集中开发。现有 `docs/quality/anti-slop.md` 与 `hx check slop` 仅拦截文案套话、占位实现与类型逃逸，对视觉与样式缺乏机械约束。

在多会话 AI 协同开发下，若只靠口头描述“苹果风简约”，代理在上下文拉长后会高频滑向典型 AI 界面症状：散装 Tailwind 调色盘（`bg-blue-500`、`text-gray-400`）、紫蓝渐变、卡片嵌套卡片、大阴影外发光、滥用 `backdrop-blur-2xl`、以及 `<Sparkles />` / `<Bot />` 等陈词滥调图标。此外，[vision.md](../../product/vision.md) 原文要求“左栏通顶毛玻璃”，在 Windows WebView2 上启用系统级透明窗口容易引发缩放闪烁、壁纸透底破坏对比度以及浏览器预览与桌面端不一致。

## 决策

1. **确立“静谧精密”设计基线**（详见 [docs/design/](../../design/README.md)）：
   - 以 macOS 原生生产力工具骨架融合苹果官网中性灰阶与留白；正文 14px / 控件 13px / 元信息 12px，数字强制 `tabular-nums`。
   - 90%+ 温润冷石板三阶中性基底（外壳底座亮 `#EEF1F5` / 暗 `#101216` → 贴边画布亮 `#FAFBFD` / 暗 `#161920` → 抬升工作面亮 `#FFFFFF` / 暗 `#232834`）；主强调色与唯一主动作按钮统一升级为克制**青瓷松石**（亮 `#0F766E` / 暗 `#2DD4BF`，主动作实底暗 `#22B8A6` 配深前景），覆盖唯一主动作、运行态呼吸点、用户消息微染面、激活上下文锚点、焦点环、开关与链接；精准信号色仅用于 Diff/连通成功（翡翠绿）、高风险审批（琥珀）与危险/报错（宝石红）。
   - 默认窗口 `1280 × 800`（最小 `880 × 560`），对话工作列放宽至 `840px`、设置列放宽至 `760px`（模型广场双列卡片），就绪新会话空态采用居中聚焦启动台；右侧画布上、右、下始终贴齐窗口边缘，仅以 `shadow-sheet` 在左缘与侧栏分隔，顶栏固定于滚动区之外；macOS 启用原生 `titleBarStyle: "Overlay"` 红黄绿交通灯，Windows 在右栏右上自绘极简控件，微磨砂（`.surface-glass`，`blur(12px)`）仅限应用内“内容滚过”浮层。
   - 主题切换：`:root` 为亮色；`@media (prefers-color-scheme: dark)` 内的 `:root:not([data-theme="light"])` 与 `:root[data-theme="dark"]` 为暗色。
   - 图标：全站图标统一由 `unplugin-icons` 在构建期从本地 Iconify JSON 集按需内联（运行时零图标库依赖、不联网）：常规交互图标统一走 `@iconify-json/lucide`（`~icons/lucide/*`，编译期将 `stroke-width` 与 `fill="none"` 提升至根 `<svg>` 以原生支持 `size` / `strokeWidth={1.6}` 与 `fill-current`）。品牌彩色只用于厂商与终端 shell 标识，由 `@proj-airi/lobe-icons`、`@iconify-json/{devicon,vscode-icons,logos}` 内联，只能在 `src/shared/provider-icon.tsx` 与 `src/shared/terminal-shell-icon.tsx` 引入，单色标识以 `currentColor` 自动适配亮/暗主题（[T-066](../../specs/T-066-iconify-provider-icons.md)，规范见 [patterns.md](../../design/patterns.md) 第 8 节）。
   - 对比度按 [tokens.md](../../design/tokens.md) 2.1 节的配对矩阵逐项满足 WCAG AA；低于 AA 的 `fg-tertiary`、`border-strong`、`hairline` 在 2.2 节登记为有意取舍并附使用约束。
2. **三层防 AI 味 UI Harness**（遵循 [ADR-0004](0004-harness-slimming.md) 原生低误报门禁原则）：
   - **第一层（编译期清空）**：在 `src/styles.css` 的 Tailwind v4 `@theme` 中把 `--color-*`、`--shadow-*`、`--inset-shadow-*`、`--drop-shadow-*`、`--text-shadow-*`、`--radius-*`、`--text-*`、`--blur-*`、`--ease-*`、`--animate-*` 声明为 `initial`，只填入语义值。默认调色盘、阴影、圆角、字号、模糊与动画类因此不生成 CSS。
   - **第二层（提交前 ESLint 拦截 + 结构测试）**：
     - 本地 ESLint 规则 `design-guard` 在 `src/**/*.{ts,tsx}` 中拦截 [anti-patterns.md](../../design/anti-patterns.md) 第 1 节全部禁止模式。选 ESLint 而不是 `harness/policy.json` 的逐行正则，是因为要读语法树：区分 import 来源与别名、校验 `style` 对象键、读取行尾 `design-waiver` 注释，正则做不到或误报高。提供 `design-waiver: 原因` 注释豁免口，无原因同样拦截。
     - Vitest 结构测试 `src/test/design-tokens.test.ts` 解析 `src/styles.css`，断言亮/暗变量键集合一致、两份暗色值一致，并按配对矩阵计算对比度。
   - **第三层（代理规划、审查与视觉验收闭环）**：在 `planner.md`、`reviewer.md`、`evaluator.md` 与 `spec` 模板中接入 `docs/design/` 规范，要求 UI 任务通过内置浏览器分别检查亮/暗双模式渲染与 anti-patterns.md 视觉清单。
3. **开发态视觉样板（Design Specimen）**：
   - 在 M1 业务界面开工前，通过独立任务 [T-006](../../specs/T-006-design-specimen.md) 交付仅 `import.meta.env.DEV` 且 `?specimen=1` 可见的视觉样板页。样板页用到的按钮、列表行、设置分组行原语沉淀在 `src/lib/ui/`，供 M1 直接复用；页面本身用真实复杂组合压测门禁零误报，并用内置浏览器亮/暗双模式肉眼校准基调。

## 备选方案与放弃原因

- **仅靠文档与审查软约束**：长会话 AI 代理极易遗忘未机械化的视觉规范，回退到默认色板与大阴影，审查成本高于门禁成本。
- **保留 Tailwind 默认灰阶（`neutral-*`/`zinc-*`）**：多次 PR 迭代后会出现混用默认灰阶与自定义语义变量的漂移，暗色模式切换时出现漏适配。
- **只清空颜色与阴影，圆角和字号沿用默认标尺**：同名类（`rounded-md`、`rounded-lg`）会被语义档位悄悄改值，任意字号括号也只能靠人工审查；一并清空后由编译期兜底。
- **厂商标识用单色几何重绘或运行时 `@iconify/react`**：手绘单色图形辨识度低，与厂商真实标识不符；`@iconify/react` 运行时从 Iconify API 拉取图标，桌面端离线即缺图且引入外部请求。构建期内联本地图标集零运行时依赖。
- **门禁写成 `harness/policy.json` 正则规则**：逐行正则没有行级豁免机制，也无法识别 `SparklesIcon`、`lucide-react/icons/sparkles` 这类别名与深路径。
- **左栏接入系统原生毛玻璃（macOS Vibrancy + Win11 Mica）**：Tauri 2 透明窗口在 Windows WebView2 存在缩放边缘瑕疵与壁纸对比度不可控风险，且无法在浏览器验收环境还原；实体色阶左栏 + 应用内局部微磨砂在双端最稳健，日后若需原生 Vibrancy 可作为可选外观项追加。
- **在业务任务里顺手验证样式而不建样板页**：等 M1 接通微内核后再调整整套色阶、字号与时间轴比例，返工面更大；独立 dev-only 样板页成本低且生产构建零产物。

## 后果（好的和坏的）

- **好**：视觉公差收口在编译期与 pre-commit，AI 代理很难写出“AI 味”界面；亮/暗对比度由配对矩阵测试护航；所有 M1/M2/M3 界面共享单一 Token 真相源与交互原型。
- **坏**：新增合法语义色、字号档位或特殊样式时需先更新 `src/styles.css`、`docs/design/tokens.md` 与配对矩阵（或写明 `design-waiver` 原因），略增样式改动前的一步纪律；`design-guard` 是自维护的本地规则，Tailwind 升级新增命名空间时要同步补清空项与规则。

## 如何机械地守住这个决策

- [T-004](../../specs/T-004-ui-design-system.md)：`src/styles.css` 清空上述命名空间并落地全部语义 Token；`src/test/design-tokens.test.ts` 校验亮/暗键集合一致、两份暗色值一致，以及 tokens.md 2.1 节配对矩阵全部达标。
- [T-005](../../specs/T-005-ui-design-guard.md)：`design-guard` 规则拦截 anti-patterns.md 第 1 节全部模式，由 `src/test/design-guard.test.ts` 用真实 `eslint.config.js` 的 `lintText` 正反样例锁定（含别名、深路径、`design-waiver` 有/无原因用例）；子代理与 spec 模板接入设计规范，`hx sync-agents --check` 守住双端同步。T-005 验收后本 ADR 改为 `accepted`。
- [T-006](../../specs/T-006-design-specimen.md)：样板页作为门禁零误报的回归基准，生产构建产物中不得出现样板页标记。
- [T-066](../../specs/T-066-iconify-provider-icons.md) 及 Iconify Lucide 统一：`design-guard` 拦截全部 `~icons/*` 中的俗套图标、禁止重新引入 `lucide-react`，并禁止在 `src/shared/provider-icon.tsx` 与 `src/shared/terminal-shell-icon.tsx` 之外引入非 `lucide` 集合的 `~icons/*`，正反样例在 `src/test/design-guard.test.ts`。
