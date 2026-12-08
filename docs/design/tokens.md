---
status: active
updated: 2026-12-08
---

# 语义 Token 规范

`src/styles.css` 是全应用视觉值的唯一真相源。组件代码严禁直接写十六进制、`rgb()`、Tailwind 默认色名或任意值括号。

## 0. 清空的 Tailwind v4 主题命名空间

`@theme` 开头一次性声明下列命名空间为 `initial`，再只填入本文定义的语义值。清空后，默认类名（如 `bg-blue-500`、`shadow-lg`、`rounded-xl`、`text-2xl`、`backdrop-blur-md`、`animate-spin`）不会生成任何 CSS，第一层拦截在编译期完成。第二层 ESLint 在提交前报错指路，并拦截编译期管不到的写法：任意值括号、渐变、俗套图标与内联视觉样式。

| 命名空间 | 清空后保留的语义值 | 被清空的默认类示例 |
|---|---|---|
| `--color-*` | 第 2 节全部颜色 | `bg-blue-500`、`text-white`、`border-zinc-200` |
| `--shadow-*`、`--inset-shadow-*`、`--drop-shadow-*`、`--text-shadow-*` | 仅 `--shadow-composer`、`--shadow-popover` | `shadow-lg`、`drop-shadow-xl`、`inset-shadow-sm`、`text-shadow-md` |
| `--radius-*` | `xs` / `sm` / `md` / `lg` 四档 | `rounded-xl`、`rounded-2xl`、`rounded-3xl` |
| `--text-*` | 第 3 节六档字号 | `text-xs`、`text-sm`、`text-2xl` |
| `--blur-*` | 无（磨砂只走 `.surface-glass`） | `blur-md`、`backdrop-blur-xl` |
| `--ease-*` | `--ease-apple` | `ease-in-out`、`ease-out` |
| `--animate-*` | 仅 `--animate-breathe` | `animate-spin`、`animate-ping`、`animate-pulse`、`animate-bounce` |

`bg-transparent`、`text-current`、`rounded-none`、`rounded-full` 是 Tailwind 静态工具类，不受清空影响。颜色名与字号名共用 `text-` 前缀，两组名字不得重叠（颜色用 `fg*`/`accent`/`warning`/`danger`/`on-*`，字号用 `title`/`heading`/`body`/`ui`/`code`/`meta`）。

## 1. 主题切换机制

- `:root`：亮色值，同时承担默认状态与 `data-theme="light"` 强制亮色。
- `@media (prefers-color-scheme: dark) { :root:not([data-theme="light"]) { … } }`：跟随系统暗色，强制亮色时不生效。
- `:root[data-theme="dark"]`：强制暗色。暗色值因此出现两份（媒体查询块与属性块），`src/test/design-tokens.test.ts` 断言两份完全相同、且与亮色键集合一致。
- `[data-theme-preview="light"]` / `[data-theme-preview="dark"]`：局部主题预览作用域（仅用于设置页外观缩略图），只复写预览所需的表面/线条/前景变量，由 `src/test/design-tokens.test.ts` 断言与全局亮/暗块逐项一致。
- `color-scheme`：`:root` 为 `light dark`，`[data-theme="light"]` 为 `light`，`[data-theme="dark"]` 为 `dark`，让原生滚动条与表单控件跟随。
- 用途：“设置 → 外观（跟随系统 / 浅色 / 深色）”与开发态视觉样板切换。

## 2. 色彩系统（亮 / 暗 1:1 配对）

### 表面层（Surface）

| CSS 变量 | Tailwind 语义类 | 亮色值 | 暗色值 | 用途 |
|---|---|---|---|---|
| `--surface-canvas` | `bg-surface-canvas` | `#FFFFFF` | `#1C1C1E` | 右栏主画布、设置内容区 |
| `--surface-sidebar` | `bg-surface-sidebar` | `#F5F5F7` | `#141416` | 左栏通顶实体背景 |
| `--surface-subtle` | `bg-surface-subtle` | `#F7F7F8` | `#232326` | 用户消息轻灰块、代码块底、设置分组与只读区块（只放在 canvas / raised 上，亮色下与 sidebar 对比微弱，放进左栏会消失） |
| `--surface-raised` | `bg-surface-raised` | `#FFFFFF` | `#2A2A2D` | 悬浮输入舱、流内审批卡、弹层、居中对话框与描边按钮实底 |
| `--surface-glass` | `bg-surface-glass` | `rgb(255 255 255 / 0.84)` | `rgb(28 28 30 / 0.82)` | 仅限粘性顶栏与弹层微磨砂（配 `.surface-glass`；输入舱遮挡过渡走 `.composer-fade`） |
| `--surface-scrim` | `bg-surface-scrim` | `rgb(0 0 0 / 0.24)` | `rgb(0 0 0 / 0.52)` | 仅限居中模态对话框遮罩层，不承载文字 |

### 交互填充层（Fill）

| CSS 变量 | Tailwind 语义类 | 亮色值 | 暗色值 | 用途 |
|---|---|---|---|---|
| `--fill-hover` | `bg-fill-hover` | `rgb(0 0 0 / 0.035)` | `rgb(255 255 255 / 0.07)` | 按钮、列表项与图标悬停底 |
| `--fill-active` | `bg-fill-active` | `rgb(0 0 0 / 0.08)` | `rgb(255 255 255 / 0.12)` | 按钮按压态 |
| `--fill-selected` | `bg-fill-selected` | `rgb(0 0 0 / 0.065)` | `rgb(255 255 255 / 0.10)` | 左栏当前会话与导航选中态（中性不染蓝） |

T-006 样板页与 T-065 双模式校准：亮色悬停取 `0.035`（原 0.045 合成到 sidebar 后与选中每通道只差 4.9/255，降到 0.035 后与选中差 7.3/255，同时白画布悬停保持 8.9/255 可辨）。选中不往深调：`fg-secondary` 落在 sidebar + `fill-selected` 上必须 ≥ 4.5，0.065 时约 4.53，已贴近下限。暗色悬停与选中差约 7.05/255，维持原值。`src/test/design-tokens.test.ts` 断言上述各组合在亮暗两套下都不低于 7/255。

### 控件表面层（Control）

| CSS 变量 | Tailwind 语义类 | 亮色值 | 暗色值 | 用途 |
|---|---|---|---|---|
| `--control-track` | `bg-control-track` | `#EBEBEF` | `#161618` | `SegmentedControl` 凹槽与 `Switch` 关闭态轨道 |
| `--control-active` | `bg-control-active` | `#FFFFFF` | `#303035` | `SegmentedControl` 抬升选中滑块 |
| `--control-knob` | `bg-control-knob` | `#FFFFFF` | `#F5F5F7` | `Switch` 物理滑块圆点（亮暗均保持洁净亮白，不复用文字对比向的 `on-accent`） |
| `--control-track-depth` | `.control-track-inset` | `inset 0 1px 1.5px rgb(0 0 0 / 0.06)` | `inset 0 1px 2px rgb(0 0 0 / 0.42)` | 物理控件凹槽微内凹深度（仅 `SegmentedControl` 与关闭态 `Switch` 轨道） |
| `--control-thumb-depth` | `.control-thumb-raised` | `0 1px 2px rgb(0 0 0 / 0.12), 0 0.5px 1px rgb(0 0 0 / 0.08)` | `0 1px 2px rgb(0 0 0 / 0.45), inset 0 0.5px 0 rgb(255 255 255 / 0.10)` | 物理控件滑块轻微抬升立体感（仅 `SegmentedControl` 选中滑块与 `Switch` 圆点，不归入悬浮阴影档位） |

### 文本与墨色主动作（Foreground & Ink）

| CSS 变量 | Tailwind 语义类 | 亮色值 | 暗色值 | 用途 |
|---|---|---|---|---|
| `--fg` | `text-fg` | `#1D1D1F` | `#F5F5F7` | 主正文、标题、主图标 |
| `--fg-secondary` | `text-fg-secondary` | `#66666B` | `#98989D` | 侧栏导航、次级说明、摘要条 |
| `--fg-tertiary` | `text-fg-tertiary` | `#86868B` | `#6E6E73` | 仅限占位符、禁用态与弱辅助图标，低于 AA，见 2.2 |
| `--ink` | `bg-ink` | `#1D1D1F` | `#F5F5F7` | 主动作实心按钮底色（发送、确认、保存） |
| `--ink-hover` | `bg-ink-hover` | `#323236` | `#E5E5EA` | 主动作按钮悬停底色 |
| `--on-ink` | `text-on-ink` | `#FFFFFF` | `#141416` | 主动作实心按钮上的前景文字与图标 |

### 边框与发丝线（Border）

| CSS 变量 | Tailwind 语义类 | 亮色值 | 暗色值 | 用途 |
|---|---|---|---|---|
| `--hairline` | `border-hairline` | `rgb(0 0 0 / 0.065)` | `rgb(255 255 255 / 0.075)` | 双栏分隔线、时间轴 1px 竖向导轨、弱分隔 |
| `--border-strong` | `border-border-strong` | `rgb(0 0 0 / 0.12)` | `rgb(255 255 255 / 0.13)` | 输入框轮廓、描边按钮、流内审批卡外框，低于 3:1，见 2.2 |

### 滚动条（Scrollbar）

不映射 Tailwind 语义类，只由 `src/styles.css` 的 `::-webkit-scrollbar-*` 全局规则引用（T-042）。

| CSS 变量 | Tailwind 语义类 | 亮色值 | 暗色值 | 用途 |
|---|---|---|---|---|
| `--scrollbar-thumb` | - | `rgb(0 0 0 / 0.24)` | `rgb(255 255 255 / 0.24)` | 悬停滚动区域或滚动期间显出的滑块，纯装饰，不计对比度 |
| `--scrollbar-thumb-hover` | - | `rgb(0 0 0 / 0.42)` | `rgb(255 255 255 / 0.40)` | 指针悬停或拖动滑块时加深 |

### 信号语义色（Signal，严格节制使用）

| CSS 变量 | Tailwind 语义类 | 亮色值 | 暗色值 | 用途 |
|---|---|---|---|---|
| `--accent` | `text-accent` / `ring-accent` | `#0066CC` | `#409CFF` | 仅焦点环、开关激活、链接与文本选区 |
| `--accent-soft` | `bg-accent-soft` | `rgb(0 102 204 / 0.12)` | `rgb(64 156 255 / 0.18)` | 文本选区底色、少量高亮引用 |
| `--on-accent` | `text-on-accent` | `#FFFFFF` | `#0A1929` | 实心强调控件前景色 |
| `--warning` | `text-warning` | `#9A4B00` | `#FFB340` | 审批卡警告图标与风险级别标签 |
| `--warning-soft` | `bg-warning-soft` | `rgb(180 95 0 / 0.08)` | `rgb(255 179 64 / 0.12)` | 高危命令详情块浅底 |
| `--danger` | `text-danger` / `bg-danger` | `#D70015` | `#FF6961` | Apple HIG 可访问红：危险动作、报错、关闭按钮悬停 |
| `--danger-soft` | `bg-danger-soft` | `rgb(215 0 21 / 0.08)` | `rgb(255 105 97 / 0.14)` | 错误提示浅底 |
| `--on-danger` | `text-on-danger` | `#FFFFFF` | `#1C1C1E` | 实心危险按钮前景文字 |

亮色 accent 取苹果官网链接色 `#0066CC`，而非 `#0071E3`：后者在 sidebar 上只有 4.31:1、subtle 上 4.20:1，链接放进左栏或设置分组即不达标。

### 2.1 对比度配对矩阵（`src/test/design-tokens.test.ts` 逐项断言）

半透明值先按普通 alpha 混合（`c = fg·a + base·(1−a)`，0–255 sRGB 通道）合成到“底”列指定的表面，再按 WCAG 2.x 相对亮度公式计算。亮、暗两套各算一遍。

| 前景 | 底 | 下限 |
|---|---|---|
| `fg`、`fg-secondary`、`accent`、`danger` | canvas、sidebar、subtle、raised | 4.5 |
| `fg`、`fg-secondary` | `control-track`、`control-active` | 4.5 |
| `fg-secondary` | sidebar + `fill-hover`、sidebar + `fill-selected` | 4.5 |
| `warning` | canvas、subtle、raised、raised + `warning-soft` | 4.5 |
| `danger`、`fg-secondary` | canvas + `danger-soft` | 4.5 |
| `on-ink` | `ink`、`ink-hover` | 4.5 |
| `on-accent` | `accent` | 4.5 |
| `on-danger` | `danger` | 4.5 |
| `accent`（焦点环、开关等非文字） | canvas、sidebar、subtle、raised | 3.0 |

新增 Token 或新增“前景放在某表面上”的用法时，必须同步扩展此表与测试。

### 2.2 有意低于 WCAG 的取舍（不进入测试，靠约束兜底）

| Token | 实测对比度 | 约束 |
|---|---|---|
| `fg-tertiary` | 亮 3.24–3.62，暗 2.75–3.63 | 只用于占位符、禁用态、空状态装饰图标。占位符只放示例，不承载必要信息；每个输入框必须有可见标签或 `aria-label`。 |
| `border-strong` | 亮 1.35（白底），暗 1.68（raised） | 输入框靠标签、位置与聚焦态识别，不靠边框。聚焦态必须用实色 `accent`（≥ 3:1），禁止 `ring-accent/35` 这类透明度修饰。 |
| `hairline` | 低于 border-strong | 纯装饰分隔，不承担控件边界。 |

## 3. 排版标尺（macOS 桌面原生密度）

- **无衬线字族** `--font-sans`：`-apple-system, BlinkMacSystemFont, "SF Pro Text", "Segoe UI Variable", "Segoe UI", "PingFang SC", "Microsoft YaHei", sans-serif`
- **等宽字族** `--font-mono`：`"SF Mono", ui-monospace, "Cascadia Mono", "JetBrains Mono", Menlo, Consolas, monospace`

字号以 `--text-<名>` 定义，行高、字距、字重用 Tailwind v4 子属性 `--text-<名>--line-height`、`--text-<名>--letter-spacing`、`--text-<名>--font-weight` 绑定，一个类名即得到整套排版。任意字号括号（`text-[13px]`）由门禁拦截。

| 类名 | 字号 | 行高 | 字重 | 字距 | 场景 |
|---|---|---|---|---|---|
| `text-title` | `20px` | `1.3` | `600` | `-0.02em` | 设置/知识库/插件顶层视图标题 |
| `text-heading` | `15px` | `1.4` | `600` | `-0.01em` | 对话内二级标题、设置分组标题、审批卡标题 |
| `text-body` | `14px` | `1.65` | `400` | `0` | 用户与助手正文、设置项说明 |
| `text-ui` | `13px` | `1.4` | `400`（强调用 `font-medium`） | `0` | 侧栏列表、按钮、输入框、下拉菜单 |
| `text-code` | `13px` | `1.55` | `400` | `0` | 代码块、审批路径与终端输出（配 `font-mono`） |
| `text-meta` | `12px` | `1.4` | `400` | `0` | 耗时、Token 统计、路径与时间（数字配 `tabular-nums`） |

## 4. 圆角、阴影与动效标尺

### 圆角（4 档收口）
- `rounded-xs`（`--radius-xs: 6px`）：小图标按钮、内联代码、微标签
- `rounded-sm`（`--radius-sm: 8px`）：普通按钮、侧栏列表项、表单输入框
- `rounded-md`（`--radius-md: 12px`）：流内审批卡、代码块、弹层菜单
- `rounded-lg`（`--radius-lg: 16px`）：底部悬浮输入舱、居中对话框、用户消息块

注意：这四个类名与 Tailwind 默认同名档位数值不同（默认 `rounded-md` 为 6px、`rounded-lg` 为 8px），迁移现有组件时按用途重选，不能原样保留。任意圆角括号（`rounded-[14px]`）由门禁拦截。

### 阴影（全站上限 2 档，静态容器零阴影）
- `shadow-composer`（仅悬浮输入舱及其正上方的快速回底圆形悬浮按钮）：
  - 亮：`0 2px 10px rgb(0 0 0 / 0.05), 0 0 0 1px rgb(0 0 0 / 0.06)`
  - 暗：`0 4px 16px rgb(0 0 0 / 0.32), 0 0 0 1px rgb(255 255 255 / 0.10)`
- `shadow-popover`（仅浮层菜单与对话框）：
  - 亮：`0 8px 28px rgb(0 0 0 / 0.10), 0 0 0 1px rgb(0 0 0 / 0.07)`
  - 暗：`0 12px 32px rgb(0 0 0 / 0.48), 0 0 0 1px rgb(255 255 255 / 0.12)`

### 磨砂工具类（唯一入口）
- `.surface-glass`：`background-color: var(--surface-glass); backdrop-filter: blur(12px); -webkit-backdrop-filter: blur(12px);`。`--blur-*` 已清空，`backdrop-blur-*` 不生成 CSS；`backdrop-blur-[…]` 由门禁拦截。

### 遮挡工具类（唯一入口）
- `.composer-fade`：`background-image: linear-gradient(to top, var(--surface-canvas) calc(100% - 40px), transparent)`。只用于底部悬浮输入舱的停靠层：底部为画布实色（盖住输入舱下方 `16px` 底缝），向上 `40px` 渐隐到透明，让滚动中的正文退到输入舱之后。这是全站唯一允许的渐变，且只能以这个语义类名出现；`bg-linear-*`、`bg-gradient-*`、`from-*`、`via-*`、`to-*` 与任意值渐变仍由门禁拦截。

### 动效曲线与时长
- `ease-apple`（`--ease-apple: cubic-bezier(0.2, 0.8, 0.2, 1)`）
- `--duration-fast: 140ms`（hover、按压、小图标显隐），类名写 `duration-140`
- `--duration-base: 180ms`（步骤时间轴展开/收折、审批卡入场、侧栏收折），类名写 `duration-180`
- `animate-breathe`（`--animate-breathe: breathe 2.4s ease-in-out infinite`，关键帧只改 `opacity`：`1 → 0.35 → 1`）：全站唯一循环动画，用于运行态 `6px` 指示点（时间轴与侧栏活跃会话）以及运行中的快速回底按钮图标。
- `motion` 弹簧参数基线：`{ type: "spring", stiffness: 420, damping: 36 }`（零过冲），引入 `motion` 前不生效。
- `@media (prefers-reduced-motion: reduce)`：过渡压缩至 `0.01ms`，`animate-breathe` 改为 `animation: none`（静态圆点）。

### 交互指针（Cursor）
- `src/styles.css` 在 `@layer base` 中为可用态 `<button>`、常见交互 ARIA 角色（`button` / `option` / `menuitem` / `tab` / `switch` / `radio` / `combobox`）、`<summary>` 及按钮/勾选类 `<input>` 统一设置 `cursor: pointer`，覆盖 Tailwind v4 preflight 的默认箭头。
- 禁用态（`:disabled`、`aria-disabled="true"`）与非交互区域保持默认箭头；因声明位于 `@layer base`，局部组件仍可直接用 `cursor-default` 等工具类覆盖。
