---
status: active
updated: 2026-12-11
---

# 语义 Token 规范

`src/styles.css` 是全应用视觉值的唯一真相源。组件代码严禁直接写十六进制、`rgb()`、Tailwind 默认色名或任意值括号。

## 0. 清空的 Tailwind v4 主题命名空间

`@theme` 开头一次性声明下列命名空间为 `initial`，再只填入本文定义的语义值。清空后，默认类名（如 `bg-blue-500`、`shadow-lg`、`rounded-xl`、`text-2xl`、`backdrop-blur-md`、`animate-spin`）不会生成任何 CSS，第一层拦截在编译期完成。第二层 ESLint 在提交前报错指路，并拦截编译期管不到的写法：任意值括号、渐变、俗套图标与内联视觉样式。

| 命名空间 | 清空后保留的语义值 | 被清空的默认类示例 |
|---|---|---|
| `--color-*` | 第 2 节全部颜色 | `bg-blue-500`、`text-white`、`border-zinc-200` |
| `--shadow-*`、`--inset-shadow-*`、`--drop-shadow-*`、`--text-shadow-*` | 仅 `--shadow-sheet`、`--shadow-card`、`--shadow-composer`、`--shadow-popover` | `shadow-lg`、`drop-shadow-xl`、`inset-shadow-sm`、`text-shadow-md` |
| `--radius-*` | `xs` / `sm` / `md` / `lg` 四档 | `rounded-xl`、`rounded-2xl`、`rounded-3xl` |
| `--text-*` | 第 3 节六档字号 | `text-xs`、`text-sm`、`text-2xl` |
| `--blur-*` | 无（全站禁用裸模糊与毛玻璃） | `blur-md`、`backdrop-blur-xl` |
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
| `--surface-canvas` | `bg-surface-canvas` | `#FAFBFD` | `#161920` | 主工作面贴边对话画布、设置内容区（柔和纸白 / 深岩灰，与纯白抬升卡片拉开清晰层级） |
| `--surface-sidebar` | `bg-surface-sidebar` | `#EEF1F5` | `#101216` | 应用外框底座与左栏通顶实体背景（温润冷石板 / 深石墨） |
| `--surface-subtle` | `bg-surface-subtle` | `#F2F4F8` | `#1D212B` | 代码块底、工具详情、指标微分组与内凹输入胶囊（只放在 canvas / raised 上，亮色下与 sidebar 对比微弱，不直接铺在左栏） |
| `--surface-raised` | `bg-surface-raised` | `#FFFFFF` | `#232834` | 悬浮输入舱、流内审批卡、侧栏选中/新建卡片、设置分组、服务商卡、弹层与居中对话框 |
| `--surface-scrim` | `bg-surface-scrim` | `rgb(15 23 42 / 0.24)` | `rgb(0 0 0 / 0.56)` | 仅限居中模态对话框遮罩层，不承载文字 |

### 交互填充层（Fill）

| CSS 变量 | Tailwind 语义类 | 亮色值 | 暗色值 | 用途 |
|---|---|---|---|---|
| `--fill-hover` | `bg-fill-hover` | `rgb(15 23 42 / 0.04)` | `rgb(255 255 255 / 0.055)` | 按钮、列表项与图标悬停底 |
| `--fill-active` | `bg-fill-active` | `rgb(15 23 42 / 0.10)` | `rgb(255 255 255 / 0.13)` | 按钮按压态 |
| `--fill-selected` | `bg-fill-selected` | `rgb(15 23 42 / 0.075)` | `rgb(255 255 255 / 0.095)` | 下拉菜单与紧凑列表项选中底（左栏主导航与会话选中改用 `bg-surface-raised shadow-card` 实体抬升卡） |

`src/test/design-tokens.test.ts` 断言各表面悬停与选中组合在亮暗两套下最大通道差都不低于 7/255，且 `fg-secondary` 在 `sidebar + fill-selected` 上满足 WCAG AA ≥ 4.5:1。

### 控件表面层（Control）

| CSS 变量 | Tailwind 语义类 | 亮色值 | 暗色值 | 用途 |
|---|---|---|---|---|
| `--control-track` | `bg-control-track` | `#E6EAF0` | `#13161C` | `SegmentedControl` 凹槽与 `Switch` 关闭态轨道 |
| `--control-active` | `bg-control-active` | `#FFFFFF` | `#2A303E` | `SegmentedControl` 抬升选中滑块 |
| `--control-knob` | `bg-control-knob` | `#FFFFFF` | `#F1F3F7` | `Switch` 物理滑块圆点（亮暗均保持洁净亮白） |
| `--control-track-depth` | `.control-track-inset` | `inset 0 1px 1.5px rgb(15 23 42 / 0.07)` | `inset 0 1px 2px rgb(0 0 0 / 0.44)` | 物理控件凹槽微内凹深度（仅 `SegmentedControl` 与关闭态 `Switch` 轨道） |
| `--control-thumb-depth` | `.control-thumb-raised` | `0 1px 2px rgb(15 23 42 / 0.12), 0 0.5px 1px rgb(15 23 42 / 0.08)` | `0 1px 2px rgb(0 0 0 / 0.45), inset 0 0.5px 0 rgb(255 255 255 / 0.10)` | 物理控件滑块轻微抬升立体感 |
| `--btn-primary-highlight` | `.btn-primary-depth` | `inset 0 1px 0 rgb(255 255 255 / 0.22), 0 1px 2px rgb(15 23 42 / 0.14)` | `inset 0 1px 0 rgb(255 255 255 / 0.24), 0 1px 2px rgb(0 0 0 / 0.35)` | 实心主动作按钮顶边微光学高光 |
| `--dot-accent-ring` | `.dot-accent-halo` | `0 0 0 3px rgb(15 118 110 / 0.20)` | `0 0 0 3px rgb(45 212 191 / 0.24)` | 运行态 6px 青瓷松石呼吸点外晕 |

### 文本与青瓷松石主动作（Foreground & Primary Ink）

| CSS 变量 | Tailwind 语义类 | 亮色值 | 暗色值 | 用途 |
|---|---|---|---|---|
| `--fg` | `text-fg` | `#181A1F` | `#F1F3F7` | 主正文、标题、主图标 |
| `--fg-secondary` | `text-fg-secondary` | `#565E6C` | `#9CA4B4` | 侧栏导航、次级说明、摘要条 |
| `--fg-tertiary` | `text-fg-tertiary` | `#848C9B` | `#677082` | 仅限占位符、禁用态与弱辅助图标，低于 AA，见 2.2 |
| `--ink` | `bg-ink` | `#0F766E` | `#22B8A6` | 唯一主动作实心按钮底色（发送、确认、保存，青瓷松石） |
| `--ink-hover` | `bg-ink-hover` | `#115E59` | `#2CCBB8` | 主动作按钮悬停底色 |
| `--on-ink` | `text-on-ink` | `#FFFFFF` | `#051B19` | 主动作实心按钮上的前景文字与图标 |

### 边框与发丝线（Border）

| CSS 变量 | Tailwind 语义类 | 亮色值 | 暗色值 | 用途 |
|---|---|---|---|---|
| `--hairline` | `border-hairline` | `rgb(15 23 42 / 0.075)` | `rgb(255 255 255 / 0.075)` | 顶栏底线、时间轴 1px 竖向导轨、卡片内部分隔 |
| `--border-strong` | `border-border-strong` | `rgb(15 23 42 / 0.13)` | `rgb(255 255 255 / 0.13)` | 输入框轮廓、描边按钮、流内审批卡外框，低于 3:1，见 2.2 |

### 滚动条（Scrollbar）

不映射 Tailwind 语义类，只由 `src/styles.css` 的 `::-webkit-scrollbar-*` 全局规则引用（T-042）。

| CSS 变量 | Tailwind 语义类 | 亮色值 | 暗色值 | 用途 |
|---|---|---|---|---|
| `--scrollbar-thumb` | - | `rgb(15 23 42 / 0.22)` | `rgb(255 255 255 / 0.24)` | 悬停滚动区域或滚动期间显出的滑块，纯装饰，不计对比度 |
| `--scrollbar-thumb-hover` | - | `rgb(15 23 42 / 0.40)` | `rgb(255 255 255 / 0.42)` | 指针悬停或拖动滑块时加深 |

### 点缀与信号语义色（Accent & Signal，严格节制使用）

| CSS 变量 | Tailwind 语义类 | 亮色值 | 暗色值 | 用途 |
|---|---|---|---|---|
| `--accent` | `text-accent` / `ring-accent` / `bg-accent` | `#0F766E` | `#2DD4BF` | 青瓷松石：焦点环、开关激活、运行态呼吸点、激活上下文锚点与链接 |
| `--accent-soft` | `bg-accent-soft` | `rgb(15 118 110 / 0.10)` | `rgb(45 212 191 / 0.14)` | 画布/抬升卡上的「使用中」徽章与文本选区（不直接铺在 sidebar / terminal-bg / surface-subtle 上配 `text-accent`） |
| `--accent-tint` | `bg-accent-tint` | `#EDF7F5` | `#142729` | 不透明微染面：用户消息、模型胶囊思考强度徽章、顶栏工作区徽标、Agent 终端微标、常规审批卡顶栏与新会话空态徽标底 |
| `--accent-border` | `border-accent-border` | `rgb(15 118 110 / 0.18)` | `rgb(45 212 191 / 0.24)` | 仅配 `--accent-tint` 使用的极细轮廓 |
| `--success` | `text-success` | `#136F32` | `#4ADE80` | 翡翠信号绿：仅限 `file_edit` 增行统计/Diff 增行与模型连通通过态 |
| `--success-soft` | `bg-success-soft` | `rgb(19 111 50 / 0.09)` | `rgb(74 222 128 / 0.12)` | 仅限 Diff 增行浅底 |
| `--warning` | `text-warning` | `#9A4B00` | `#FBBF24` | 高风险审批卡警告、终端疑似待输入轻提示与标签状态点 |
| `--warning-soft` | `bg-warning-soft` | `rgb(180 95 0 / 0.08)` | `rgb(251 191 36 / 0.12)` | 高危审批顶栏/命令块与时间轴终端待输入轻提示浅底 |
| `--danger` | `text-danger` / `bg-danger` | `#C4121F` | `#FF6961` | 宝石红：危险动作、报错、Diff 删行、关闭按钮悬停 |
| `--danger-soft` | `bg-danger-soft` | `rgb(196 18 31 / 0.08)` | `rgb(255 105 97 / 0.14)` | 错误提示与 Diff 删行浅底 |
| `--on-danger` | `text-on-danger` | `#FFFFFF` | `#161920` | 实心危险按钮前景文字 |

### 内置终端表面与 ANSI 16 色（Terminal，ADR-0026 第 5 节）

跟随应用亮/暗主题切换，由 `src/features/terminal/terminal-theme.ts` 读取注入 `@xterm/xterm`：

| CSS 变量 | Tailwind 语义类 | 亮色值 | 暗色值 | 用途 |
|---|---|---|---|---|
| `--terminal-bg` | `bg-terminal-bg` | `#F1F4F8` | `#12151C` | 独立终端嵌面底色（含面板头、视口与底部状态条；浅冷石板 / 深冷石板） |
| `--terminal-fg` | `text-terminal-fg` | `#1A1E26` | `#E6EAF2` | 终端正文前景色（与 `terminal-bg` ≥ 4.5:1） |
| `--terminal-cursor` | - | `#0F766E` | `#2DD4BF` | 终端光标色（与 `terminal-bg` ≥ 3:1） |
| `--terminal-selection` | - | `rgb(15 118 110 / 0.18)` | `rgb(45 212 191 / 0.24)` | 终端选区底色（叠层文字 ≥ 4.5:1，通道差 ≥ 7/255） |
| `--terminal-ansi-0`～`7` | - | `#1F242D`、`#C41E3A`、`#146C34`、`#8A5300`、`#1D56B8`、`#8E2AA0`、`#0D6E6E`、`#565E6C` | `#1F2532`、`#F87171`、`#4ADE80`、`#FBBF24`、`#60A5FA`、`#C084FC`、`#2DD4BF`、`#CBD5E1` | ANSI 标准 8 色（`--terminal-ansi-0`～`--terminal-ansi-7`，1..7 与底色 ≥ 4.5:1） |
| `--terminal-ansi-8`～`15` | - | `#5E6776`、`#B8182E`、`#0F652F`、`#7D4A00`、`#184B9E`、`#7C228E`、`#0A6262`、`#181A1F` | `#8B95A8`、`#FCA5A5`、`#86EFAC`、`#FDE047`、`#93C5FD`、`#D8B4FE`、`#5EEAD4`、`#F8FAFC` | ANSI 高亮 8 色（`--terminal-ansi-8`～`--terminal-ansi-15`，全部 ≥ 4.5:1） |

### 语法高亮语义色（Syntax，T-096）

由 `lowlight` HAST `.hljs-*` 类与 `.code-syntax` CSS 规则消费（零内联 `style`），亮/暗全部满足 `surface-subtle` 及 Diff/高危浅底叠层 WCAG AA ≥ 4.5:1：

| CSS 变量 | Tailwind 语义类 | 亮色值 | 暗色值 | 语法角色 |
|---|---|---|---|---|
| `--syntax-keyword` | - | `#7C228E` | `#E9D5FF` | 关键字、控制流、内建声明（`keyword` / `selector-tag` / `built_in`） |
| `--syntax-string` | - | `#0A6262` | `#99F6E4` | 字符串、正则、模板插值（`string` / `regexp` / `subst`） |
| `--syntax-number` | - | `#8A4300` | `#FDE047` | 数字、字面常量、列表符（`number` / `literal` / `symbol` / `bullet`） |
| `--syntax-comment` | - | `#4C5361` | `#ABB3C2` | 注释、文档注释与引用块（`comment` / `quote` / `doctag`） |
| `--syntax-fn` | - | `#184B9E` | `#BFDBFE` | 函数/方法名、章节标题（`title.function_` / `section` / `name`） |
| `--syntax-type` | - | `#7D4A00` | `#FEF08A` | 类型、类名、语言内置变量（`type` / `title` / `title.class_`） |
| `--syntax-attr` | - | `#9E1427` | `#FECACA` | 属性、键名、宏与元数据（`attr` / `attribute` / `property` / `meta`） |

### 2.1 对比度配对矩阵（`src/test/design-tokens.test.ts` 逐项断言）

半透明值先按普通 alpha 混合（`c = fg·a + base·(1−a)`，0–255 sRGB 通道）合成到“底”列指定的表面，再按 WCAG 2.x 相对亮度公式计算。亮、暗两套各算一遍。

| 前景 | 底 | 下限 |
|---|---|---|
| `fg`、`fg-secondary`、`accent`、`danger`、`success` | canvas、sidebar、subtle、raised | 4.5 |
| `fg`、`fg-secondary` | `control-track`、`control-active`、`accent-tint` | 4.5 |
| `accent` | canvas + `accent-soft`、raised + `accent-soft`、`accent-tint` | 4.5 |
| `success` | subtle + `success-soft` | 4.5 |
| `danger` | subtle + `danger-soft` | 4.5 |
| `fg-secondary` | sidebar + `fill-hover`、sidebar + `fill-selected` | 4.5 |
| `fg`、`fg-secondary`、`danger`、`success` | canvas + `fill-selected` | 4.5 |
| `warning` | canvas、subtle、raised、canvas + `warning-soft`、subtle + `warning-soft`、raised + `warning-soft` | 4.5 |
| `danger`、`fg-secondary` | canvas + `danger-soft` | 4.5 |
| `fg`、`fg-secondary`、`accent`、`warning`、`danger` | `terminal-bg` | 4.5 |
| `fg`、`fg-secondary` | `terminal-bg` + `fill-hover` | 4.5 |
| `on-ink` | `ink`、`ink-hover` | 4.5 |
| `on-danger` | `danger` | 4.5 |
| `terminal-fg`、`terminal-ansi-1..15`（亮含 `0`） | `terminal-bg`、`terminal-bg` + `terminal-selection`（正文） | 4.5 |
| `syntax-*`（7 色） | `surface-subtle`、`surface-subtle` + `success-soft`（含双重行内高亮）、`surface-subtle` + `danger-soft`（含双重行内高亮）、`canvas`/`raised` + `warning-soft` | 4.5 |
| `fg`、`fg-secondary` | `surface-subtle` + `success-soft`/`danger-soft`/`warning-soft`、`raised` + `warning-soft`；`fg` 另覆盖双重行内高亮 | 4.5 |
| `accent`（非文字）、`terminal-cursor` | canvas/sidebar/subtle/raised、`terminal-bg` | 3.0 |

新增 Token 或新增“前景放在某表面上”的用法时，必须同步扩展此表与测试。

### 2.2 有意低于 WCAG 的取舍（不进入测试，靠约束兜底）

| Token | 实测对比度 | 约束 |
|---|---|---|
| `fg-tertiary` | 亮 3.24–3.62，暗 2.75–3.63 | 只用于占位符、禁用态、空状态装饰图标。占位符只放示例，不承载必要信息；每个输入框必须有可见标签或 `aria-label`。 |
| `border-strong` | 亮 1.35（白底），暗 1.68（raised） | 输入框靠标签、位置与聚焦态识别，不靠边框。聚焦态必须用实色 `accent`（≥ 3:1），禁止 `ring-accent/35` 这类透明度修饰。 |
| `hairline` | 低于 border-strong | 纯装饰分隔，不承担控件边界。 |

## 3. 排版标尺（macOS 桌面原生密度）

- **无衬线字族** `--font-sans`：`-apple-system, BlinkMacSystemFont, "SF Pro Text", "Segoe UI Variable", "Segoe UI", "PingFang SC", "Microsoft YaHei", sans-serif`
- **等宽字族** `--font-mono`：`"SF Mono", "JetBrains Mono", "Cascadia Mono", ui-monospace, Menlo, Consolas, monospace`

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

### 阴影（4 档语义纵深，禁止散装阴影与发光）
- `shadow-sheet`（右侧贴边画布，只在与左栏相接的左缘可见，充当发丝分隔与轻微纵深）：
  - 亮：`0 1px 3px rgb(15 23 42 / 0.05), 0 0 0 1px rgb(15 23 42 / 0.07)`
  - 暗：`0 2px 8px rgb(0 0 0 / 0.40), 0 0 0 1px rgb(255 255 255 / 0.075)`
- `shadow-card`（抬升工作卡片：流内审批卡、服务商卡、设置分组、模型测试区、侧栏选中/新建卡与时间轴汇总条）：
  - 亮：`0 2px 6px -1px rgb(15 23 42 / 0.06), 0 1px 2px rgb(15 23 42 / 0.04), 0 0 0 1px rgb(15 23 42 / 0.08)`
  - 暗：`0 4px 12px rgb(0 0 0 / 0.32), 0 0 0 1px rgb(255 255 255 / 0.09), inset 0 1px 0 rgb(255 255 255 / 0.05)`
- `shadow-composer`（悬浮输入舱及其正上方的快速回底圆形悬浮按钮）：
  - 亮：`0 8px 24px -6px rgb(15 23 42 / 0.09), 0 2px 6px -1px rgb(15 23 42 / 0.05), 0 0 0 1px rgb(15 23 42 / 0.09)`
  - 暗：`0 12px 30px -6px rgb(0 0 0 / 0.55), 0 0 0 1px rgb(255 255 255 / 0.11), inset 0 1px 0 rgb(255 255 255 / 0.07)`
- `shadow-popover`（浮层菜单与居中对话框）：
  - 亮：`0 10px 30px -4px rgb(15 23 42 / 0.12), 0 0 0 1px rgb(15 23 42 / 0.08)`
  - 暗：`0 14px 36px rgb(0 0 0 / 0.56), 0 0 0 1px rgb(255 255 255 / 0.12)`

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
