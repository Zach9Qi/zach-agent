---
status: active
updated: 2026-12-15
---

# 视觉去 AI 味黑名单与反模式

“AI 味太浓”的界面往往共享同一套模板化症状：蓝紫渐变、霓虹外发光、满屏卡片套卡片、彩虹徽章、廉价弹跳动画和泛滥的星芒图标。本清单分为**机械门禁直接拦截**与**静态审查/视觉验收拦截**两层执行。

## 1. 机械门禁直接拦截（pre-commit 与 CI 阻断）

[tokens.md](tokens.md) 第 0 节清空的命名空间让大部分默认类在编译期就不生成 CSS；下表由 ESLint 本地规则 `design-guard` 在 `src/**/*.{ts,tsx}` 中报错拦截（规则定义见 [ADR-0006](../architecture/adr/0006-ui-design-system-and-harness.md)，在 `T-005` 落地）。规则扫描源码中全部字符串与模板字面量、JSX 属性和 import 声明，不限于 `className`，因此 `variants` 对象里的类名同样受检。

| 禁止模式 | 典型违规示例 | 正确替代 |
|---|---|---|
| 散装 Tailwind 调色板 | `bg-blue-500`、`text-gray-400`、`border-slate-200`、`hover:text-zinc-600`、`text-white`、`bg-black/50` | [tokens.md](tokens.md) 语义类：`bg-ink`、`text-fg-secondary`、`border-hairline`、`text-on-ink` |
| 未声明的语义颜色或字号类 | `bg-surface-muted`、`border-border`、`text-muted-foreground`、`text-sm`、`bg-card`（`@theme` 已清空默认色板与字号，编译期静默失效） | 仅使用 `src/styles.css` `@theme` 声明的语义颜色/字号类（`bg-surface-subtle`、`border-hairline`、`text-fg-secondary`、`text-ui`）及 `transparent`/`current`/`inherit` |
| 视觉任意值括号 | `bg-[#f5f5f7]`、`text-[rgb(0,0,0)]`、`rounded-[14px]`、`text-[13px]`、`shadow-[0_0_20px_…]`、`backdrop-blur-[8px]`、`animate-[spin_1s]` | 语义 Token 类；缺档时先在 `src/styles.css` 与 tokens.md 增补 |
| 硬编码色值属性 | `fill="#0071e3"`、`stroke="rgb(0 0 0)"`、图标 `color="#0071e3"`、`stopColor="#fff"` | `fill="currentColor"` 配语义文字色 |
| 装饰性背景渐变 | `bg-gradient-to-r`、`bg-linear-to-br`、`bg-radial`、`bg-conic`、`from-indigo-500` | 实体中性表面 `bg-surface-canvas` / `bg-surface-sidebar` / `bg-surface-subtle`；正文退到输入舱之后只用 `.composer-fade` |
| 超标阴影与发光阴影 | `shadow-md`、`shadow-2xl`、`drop-shadow-lg`、`inset-shadow-sm`、`text-shadow-md` | 仅允许 4 档语义阴影：内嵌画布用 `shadow-sheet`，抬升工作卡片与侧栏选中/新建卡用 `shadow-card`，悬浮输入舱及回底按钮用 `shadow-composer`，弹层与对话框用 `shadow-popover`，其余零阴影 |
| 裸毛玻璃模糊类 | `backdrop-blur-sm`、`backdrop-blur-2xl`、`blur-md` | 全站禁用裸模糊与毛玻璃，改用实体中性表面 `bg-surface-canvas` / `bg-surface-raised` |
| 循环与夸张动画 | `animate-bounce`、`animate-ping`、`animate-pulse`、`animate-spin` | `duration-140` / `duration-180` 过渡；运行态指示点与运行中回到底部图标只用 `animate-breathe` |
| 带透明度的焦点指示 | `ring-accent/35`、`focus-visible:outline-accent/50` | 实色 `ring-accent` / `outline-accent`（≥ 3:1） |
| AI 俗套图标 | 从 `~icons/<集合>/<图标>`（含 `~icons/lucide/*` 与品牌图标原语）引入俗套图标（`~icons/lucide/sparkles`、`~icons/lucide/wand-2`、`~icons/ph/sparkle-fill`、`~icons/mdi/robot`、`~icons/fa6-solid/wand-magic-sparkles`，剥掉 `-fill`、`-outline`、`-2` 等风格后缀后比对），或引入旧版 `lucide-react` 俗套图标及 `<DynamicIcon name="sparkles" />` | 中性语义图标（`~icons/lucide/terminal`、`file-text`、`search`、`sliders-horizontal`、`plus`） |
| 非品牌位置的非 Lucide Iconify 图标 | 在 `src/shared/provider-icon.tsx` 与 `src/shared/terminal-shell-icon.tsx` 之外引入非 `lucide` 集合的 `~icons/*`（含 `/~icons/*`、`virtual:icons/*`、`virtual/icons/*`，如 `~icons/logos/openai-icon`、`~icons/mdi/home`），或重新引入已淘汰的 `lucide-react` | 厂商标识用 `ProviderIcon` / `ProviderIconTile`，终端 shell 标识用 `TerminalShellIcon`，常规交互图标统一用 `~icons/lucide/*` |
| 内联视觉样式 | `style={{ color: … }}`、`style={{ background: … }}`、`style={{ fontFamily: … }}`、`style={styles}` | `style` 只允许字面量对象，键限白名单：`width`/`height`/`min*`/`max*`、`inset`/`top`/`right`/`bottom`/`left`、`transform`/`translate`、`flexBasis`、`gridTemplateColumns`/`gridTemplateRows` 与 `--*` CSS 变量；其余键与非字面量对象一律拦截。`--*` 只能是新变量，不得改写 `src/styles.css` 已声明的 Token 或 Tailwind 内部 `--tw-*`（`style` 与 `[--accent:…]` 一样） |
| 界面文案与代码 Emoji | 按钮或提示中写图标 Emoji | 统一用 `~icons/lucide/*` 线性图标 |
| 原生表单控件 | 任意位置的原生 `<select>`；`<SettingsRow control={(ids) => <input {...ids} className="w-44" />} />` 这类控件槽里的原生文本 `<input>`（缺省、文本类或动态 `type`）与 `<textarea>` | `Select`、`TextField`（输入框 + 按钮用 `FieldCluster`），宽度只取 [patterns.md](patterns.md) 第 7 节“行内控件宽度”的档位；checkbox / radio 等非文本 input 放行 |
| 控件尺寸档位绕过与魔法宽度 | `<Button>` 省略 `size` 后靠 `className="h-7 px-2"` 手写高度（`rounded-full` 悬浮圆钮与 `rounded-none` 窗口三键除外）；已传 `size` 的 `<Button>`/`<SegmentedControl>` 用 `className` 覆写 `h-*`/`size-*`/`py-*`/`text-ui`/`text-meta`；在 `SearchField`/`Select`/`TextField`/`DefaultModelPicker` 外套单子魔法宽度（如 `max-w-[260px]`、`w-[180px]`）；同横向 `flex` 容器或 `SettingsGroup`/`SettingsSection` `action` 槽并排混用不同高度桶按钮（如 `sm` 与 `md`）；设置分组头 `action` 槽实框/实心按钮（`outline`/`ink`/`destructive`）未用 `size="md"` | 显式传入 `Button` 标准 `size`（`xs`/`sm`/`md`/`icon-*`）；同横向动作条并排按钮统一高度桶（20/24/28/32px），设置分组头实框/实心动作按钮统一 `size="md"`（32px）；输入控件宽度走 `CONTROL_WIDTH_CLASS`（`w-60` `field` / `w-24` `compact` / `w-full` `fill`）或流式容器，由 `design/control-rhythm`（G-15）与 `arch-baseline.json#control_rhythm` 棘轮拦截 |

布局类任意值（`max-w-[840px]`、`w-[248px]`、`grid-cols-[1fr_auto]`）不在拦截范围内。

### 豁免规则（`design-waiver`）
极少数无法用语义类表达的合法场景（例如展示色卡本身的开发态样板或动态数据图表），可在违规行尾或上一行加显式注释并写清原因：
- TS/JS：`// design-waiver: <具体原因>`
- JSX：`{/* design-waiver: <具体原因> */}`

无原因的 `design-waiver` 同样会被门禁拦截；每次使用都会在静态审查时由 `reviewer` 核验必要性。规则自身的正反样例以字符串形式放在 `src/test/design-guard.test.ts` 里，用真实 `eslint.config.js` 的 `lintText` 运行；`eslint.config.js` 只对这一个测试文件关闭 `design-guard` 并写明原因，避免门禁拦住自己的样例。

## 2. 审查与视觉验收拦截（Reviewer + E2E/内置浏览器把关）

机器难以准确判断构图与克制感，下列模式在 `reviewer` 静态审查或亮/暗双模式截图验收（`e2e/*.spec.ts` / 内置浏览器）中一律按缺陷退回：

- **卡片套卡片**：一个带边框的面板内部再次嵌套带边框或带阴影的子卡片（如时间轴每一步都包独立白卡片）。
- **助手气泡与机器人头像**：给助手回复加气泡背景、边框、或放 AI/机器人头像徽章。
- **彩色左竖条**：卡片、列表选中项或提示框用异色 `border-l-*` 做强调（含审批卡、侧栏选中项）。
- **色彩过载与彩虹状态**：成功步骤刷满屏绿色圆点/绿色胶囊；风险级别做成彩色胶囊；多个次级按钮同时实心高亮。
- **空状态营销话术**：空页面写“开启你的智能工作流”“体验极速 AI 助手”或堆砌 4 张带渐变图标的功能推荐卡。
- **无节制的微控件密度**：输入框下方塞满 8 个彩色标签开关与状态药丸，喧宾夺主。
- **布局任意值失控**：大量 `p-[13px]`、`gap-[7px]` 这类偏离 4px 网格的布局括号。
- **暗色模式走样**：仅验证了亮色页面，暗色下出现刺眼纯白描边、看不清的深灰字、或按钮前景反色失效。
- **交互状态缺失**：按钮无 `:focus-visible` 焦点环、输入框无可见标签或 `aria-label`、表单缺空态/禁用态/错误态、展开动画出现生硬跳变。

## 3. 验收自检三问

每次完成 UI 改动并用内置浏览器查看亮/暗双模式截图时，先问自己三件事：
1. 把界面截图缩小到 25% 缩略图，画面是否依然保持 90% 以上纯净中性灰阶，视觉重心是否立刻落在内容与主动作上？
2. 删掉画面里的任意一条边框、一个徽章或一个图标，信息是否会丢失？如果不会，立刻删掉。
3. 切到暗色模式后，左栏、主画布、悬浮输入舱与审批卡的层次是否依然清晰克制、不发灰也不刺眼？
