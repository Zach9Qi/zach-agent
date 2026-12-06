---
status: active
updated: 2026-12-06
---

# 核心界面原型与组件模式

本文件定义 `zach-agent` 主工作台、核心 Agent 交互组件与设置视图的布局和细节规范。颜色、字号、圆角、阴影与动效一律使用 [tokens.md](tokens.md) 的语义类（如 `text-ui`、`rounded-sm`、`shadow-composer`），不写任意值括号；布局尺寸（宽、高、间距）可以用 Tailwind 间距类或 `max-w-[680px]` 这类布局括号。图标尺寸写 `lucide-react` 的 `size` 属性。

## 1. 通顶双栏无边框窗口壳

窗口从 `y = 0` 垂直一分为二，取消横贯全宽的传统标题栏，保持左右两栏独立通顶：

- **左栏（Sidebar）**：默认宽 `248px`（允许收折），实体底色 `bg-surface-sidebar`，右侧用 `1px border-hairline` 与主画布分隔。顶部保留 `44px` 拖拽区（`data-tauri-drag-region`）。
- **右栏（Main Canvas）**：`flex-1 min-w-0`，底色 `bg-surface-canvas`。顶部 `44px` 粘性导航条使用 `.surface-glass`（内容滚到下方时平滑虚化），承载当前会话标题与右侧操作。
- **跨平台窗口控制**：
  - **macOS**：Rust 窗口启用原生 `titleBarStyle: "Overlay"`，原生红黄绿交通灯嵌在左栏左上角；左栏顶部为交通灯预留 `72px` 左侧安全距。
  - **Windows**：保持 `decorations: false`，只在右栏顶部最右侧渲染 3 个极简控件（宽 `44px`、高 `44px`、`rounded-none`、居中 14px 线性图标）；最小化/最大化悬停用 `bg-fill-hover`，关闭悬停用 `bg-danger text-on-danger`。
  - **浏览器预览 / 非 Tauri 环境**：自动隐藏窗口控制按钮，避免出现失效按钮。

## 2. 左栏导航与会话列表

- **顶部区**：收折侧栏图标按钮 + “新建会话”按钮（全宽轻量行或顶部紧凑图标按钮，使用 `bg-fill-hover` 反馈，不做高饱和蓝底大按钮）。
- **中间会话列表**：
  - 按时间分组（今天 / 昨天 / 更早），分组标题用 `text-meta text-fg-secondary`。
  - 每条会话高 `34px`、`rounded-sm`、单行 `truncate`、`text-ui`。
  - 选中态仅用 `bg-fill-selected text-fg font-medium`，**不加左侧彩色竖条、不加阴影、不染蓝底**。
  - 删除/重命名按钮仅在行悬停或焦点内淡入。
- **底部固定入口**：上方一条 `1px border-hairline`，固定排列 `知识库`、`插件`、`用量与审计` 与独立的 `设置`，每项为 `16px` 线性图标 + `text-ui` 文字，行为与会话项保持一致。
- 左栏内不使用 `bg-surface-subtle`：亮色下它与 sidebar 对比仅 1.03:1，等于不可见。

## 3. 主画布对话流

- **阅读列约束**：居中 `max-w-[680px] w-full mx-auto px-6`，去掉两侧 `24px` 内边距后正文宽 `632px`。T-006 样板页在原 `740px`（正文 `692px`）下实测 `text-body`（14px）每行约 49 个汉字、英文 108 字符，均超出舒适行长，因此收窄。代码块受影响很小：rustfmt 默认 100 列在 13px 等宽下约 780px，原宽度下同样需要横向滚动。轮次之间留白 `28px`，段落间距 `12px`。
- **用户消息**：
  - 右对齐，最大宽度 `78%`。
  - 容器使用 `bg-surface-subtle text-fg text-body rounded-lg px-4 py-2.5`，**零边框、零阴影、零蓝底**。
- **助手消息**：
  - **零气泡、零边框、零机器人头像**，直接左对齐铺在 `bg-surface-canvas` 上，正文 `text-body`。
  - Markdown 标题、列表、表格、引用块遵循纸面排版：代码块使用 `bg-surface-subtle border border-hairline rounded-md font-mono text-code`，右上角放安静的复制图标按钮。
  - 辅助操作（复制、重试）放在消息末尾左侧，低对比 `text-fg-secondary`，默认轻淡、悬停清晰。

## 4. 汇总条与按步聚合时间轴

Agent 执行推理、中间正文输出、文件读写与命令执行时，采用“流中按步展开、完成后收敛、异常态保持可见”的原位结构：

- **运行态（默认展开）**：流式生成期间外层时间轴与当前步默认展开，按步实时呈现推理、中间流出的文本（`text-body text-fg`，无气泡无边框）、工具调用（含终端实时输出）与流内审批卡；流式期间不提前猜测收尾步，防止文本在步间跳动闪烁。顶部汇总条显示 `6px` 呼吸点（`rounded-full bg-fg-secondary animate-breathe`）与当前动作（如 `正在运行 cargo test` / `正在思考` / `正在生成`）。禁止旋转、弹跳、彩虹环与边框扫光。
- **正常完成（自动收折）**：
  - 回合正常完成（`completed`）时，外层时间轴自动收折为紧贴底部正文上方的单行汇总条（高 `32px`、`hover:bg-fill-hover rounded-sm`）：`14px` 线性图标 `ListChecks` + 事实摘要（`text-ui tabular-nums text-fg-secondary`，如 `已完成 4 步 · 3.2s · ↑1,240 ↓340`，上下行固定英文千分位整数）+ 轻量 `ChevronRight`，不贴绿色徽章。若用户在本轮期间手动切换过总时间轴折叠状态，尊重用户选择，不在结束时强行抢夺。
  - **纯正文收尾步与单步简单问答**：若最后一步为无工具、非空正文的收尾步，该步正文零气泡零边框直接铺在画布底部；点开外层汇总条及步头后，**不得重复渲染已在底部铺出的收尾正文**。只有 1 步且无工具、无推理的简单纯文本问答，同样保留顶部单行轻量指标条（如 `已完成 1 步 · 0.8s · ↑80 ↓40`），下方直接渲染干净的助手正文。
- **异常终态（保持展开）**：回合以 `failed`、`cancelled` 或 `max_steps_exceeded` 结束时，外层时间轴保持或默认展开（汇总条前缀切为 `未完成`、`已停止`、`已达步数上限`），且异常步或末步默认展开，确保报错原因（`text-danger`）、已中止工具与中断前已流出的部分文本或实时终端输出不被隐藏。
- **单步容器与按步折叠（原位展开态）**：
  - 点击汇总条原位平滑展开（`duration-180 ease-apple`），外层左侧绘制 `1px border-hairline` 竖向导轨，**严禁卡片套卡片、禁止彩色左竖条、禁止渐变与装饰阴影**。
  - 每步显示单行轻量步头（`h-7 rounded-sm hover:bg-fill-hover`，`14px` 旋转 `ChevronRight` + 左右两栏），支持按步折叠/展开：左侧（`min-w-0 flex-1 flex items-center gap-1.5`）显示 `第 K 步`（`shrink-0 text-fg`）与当前具体模型名（`min-w-0 truncate text-meta text-fg-secondary`，带 `title` 悬浮全名，超长模型 ID 仅截断模型名本身，运行中即时显示并在上游返回快照模型名后刷新）；右侧（`shrink-0 text-meta text-fg-secondary tabular-nums`）显示 `首字 420ms · 64.5 tok/s · ↑1,240 ↓340`（缺项省略；TTFT 与 `tok/s` 均缺失但有整步耗时时回落显示整步耗时）+ 运行中右端 `6px` 呼吸点。多步完成态点开外层时各步默认折叠（异常步与含未决审批卡步除外）；单步完成态点开外层时直接展开该步。
  - 步内依次呈现：① 推理摘要行（`14px` `Lightbulb`；无推理且无工具/可见正文时为 `模型响应` 行，两者展开详情区均展示模型名、首字耗时、模型耗时、整步耗时、输出速率与上下行/缓存/推理 Token 细分）；② 该步中间文本或中断前部分文本（收尾步不重复）；③ 语义化工具调用行（点击展开 `bg-surface-subtle rounded-sm font-mono text-meta` 详情块，失败时仅该步骤/工具图标与报错行切 `text-danger`）；④ 归属该步的流内审批卡；⑤ 无工具行承接的异常/中止状态行。

## 5. 流内审批卡（In-stream Approval Card）

高风险命令或工作区外路径触发停驻确认时，卡片在对话流中以嵌入式 macOS 系统确认样式呈现：

- **容器**：`bg-surface-raised border border-border-strong rounded-md p-4`。**不加左侧彩色竖条、不加扩散阴影**：圆角卡片上的异色左边框在转角处会出现斜接色块，且“彩色左竖条”本身是常见的模板化特征。琥珀只出现在警告图标与风险级别标签上。
- **结构**：
  1. 顶部一行：`16px` 警告图标（`text-warning`）+ 权限标题（`text-heading text-fg`，如“请求执行终端命令”）+ 风险级别纯文字标签（`text-meta text-warning`，不做彩色胶囊）。
  2. 中部详情：`bg-surface-subtle rounded-sm p-3 font-mono text-code` 完整展示目标路径或完整命令；风险级别为高时底色换成 `bg-warning-soft`。超长可纵向滚，严禁截断隐藏危险参数。
  3. 底部操作栏，右对齐，从左到右：
     - `始终允许`：最弱的纯文字按钮（`text-ui text-fg-secondary hover:bg-fill-hover rounded-sm`）；
     - `拒绝`：描边按钮（`text-ui text-fg border border-border-strong rounded-sm`）；
     - `仅本次允许`：唯一实心墨色按钮（`text-ui bg-ink text-on-ink hover:bg-ink-hover rounded-sm`），按 macOS 习惯放在最右。
- **归步嵌入、折叠穿透与焦点规则**：审批卡按 `(runId, stepIndex)` 精确归属到触发它的步骤内部展示（紧邻对应工具行下方，严禁跨不同 `runId` 错配）；当外层时间轴或所属步骤处于折叠态时，只要存在 `pending` / `submitting` 未决审批卡，必须保证外层与该步强制展开且卡片对用户可见可交互，且锁定展开期间忽略折叠切换点击以免破坏原有折叠记忆；无匹配步骤或跨轮历史卡依次走同轮兜底与轮次外兜底。卡片出现时默认焦点一律落在 `拒绝`；风险级别为高时不渲染 `始终允许`；当前可见会话同时有多张待审批卡时，只有最新一张拿默认焦点。

## 6. 底部悬浮输入舱（Floating Composer）

- 居中对齐主阅读列（`max-w-[680px] w-full mx-auto`），距离窗口底部 `16px`。
- 容器：`bg-surface-raised rounded-lg shadow-composer px-3.5 pt-3 pb-2.5`。聚焦时用实色 1px 焦点环 `focus-within:ring-1 focus-within:ring-accent`（对比度 ≥ 3:1），不做外发光，不用 `ring-accent/35` 这类透明度修饰：文本框本身无边框，这个环是唯一的焦点指示。
- 输入区：无边框自适应多行文本框（`text-body`，占位符 `text-fg-tertiary`，必须带 `aria-label`），默认 1–2 行（`min-h-11`），经 `useAutoResizeTextarea` 跨平台按 `scrollHeight` 扩展至 `min(140px, 22vh)`（默认窗口约 6 行、最小 `560px` 窗口约 5 行）后内部滚动，清空后自动回缩。
- 底部工具行：左侧仅放模型选择轻量触发器（`text-ui text-fg-secondary`）与工作区纯选择器（不支持手填路径，可选“不使用工作区”、历史工作区或调用系统目录选择器）；右侧单一 `32×32px` 实心墨色按钮（`rounded-full` 或 `rounded-sm`，`bg-ink text-on-ink hover:bg-ink-hover`），空输入时禁用降透明度，生成中切为墨色方形停止图标。

## 7. 独立设置页、自定义 Select 与插件声明式面板

- **独立全页设置结构**：进入设置时隐藏聊天会话侧栏，采用类 macOS System Settings 的通顶双栏全页布局：
  - 左栏（设置导航，`w-[232px]`，`bg-surface-sidebar border-r border-hairline`）：顶部 `44px` 拖拽区放极简返回图标按钮与“设置”标题（macOS 预留 `72px` 安全距）；下方放使用 `bg-surface-canvas` 底色的搜索框（左栏禁 `bg-surface-subtle`）以及垂直分类 Tab 列表（`通用`、`模型与连接`、`安全与权限`、`关于`，沿用中性 `bg-fill-selected` 选中态，配 `16px` 线性图标）。
  - 右栏（内容区，`bg-surface-canvas`）：顶部保留 `.surface-glass` 粘性顶栏与 Windows/Linux 窗口控制条，主体居中 `max-w-[640px] mx-auto px-6 py-8`；输入搜索词时跨分类即时筛选并展示可交互的匹配设置区块，无匹配时展示克制空态。
- **自定义 Select 原语**：全站禁止使用浏览器原生 `<select>`，统一复用 `src/lib/ui/select.tsx` 的受控 `Select`（`role="combobox"` + Portal `role="listbox"`、`shadow-popover`、键盘导航与 `bg-fill-selected` 选中态），确保跨平台一致视觉。
- **模态对话框原语（Dialog）**：设置中的多字段复合表单（新增/编辑模型连接配置、新增/编辑自定义审批规则）及不可逆危险删除确认统一复用 `src/lib/ui/dialog.tsx`（`bg-surface-scrim` 遮罩、`bg-surface-canvas`、`rounded-lg`、`shadow-popover`、固定顶底栏与可滚动主体、`Tab` 焦点陷阱与关闭回焦）；层级 `z-40` 低于 `Select`（`z-50`）并在冒泡阶段响应 `Escape`，确保下拉优先于对话框关闭；高危删除确认默认焦点落在安全的「取消」按钮，主危险动作使用 `Button variant="destructive"`。单字段轻量追加项（手动添加模型、新增禁用路径）保持原位行内输入，不弹窗打断。
- **分组与行原语**：每个分组为标题（`text-ui font-medium text-fg-secondary`）+ 分组列表容器（`bg-surface-subtle rounded-md`，内部行间以 `1px border-hairline` 分隔，首行上方与末行下方不画线）。T-007 亮/暗对比后定为填充底：描边容器内再放带描边的控件，会读成框套框。
- 原语为 `src/lib/ui/settings-group.tsx` 的 `SettingsGroup` / `SettingsRow`，不收 `className`；控件经 `control` 渲染函数拿到属性并直接展开：表单控件（默认 `kind="field"`）由 label 关联；按钮行用 `kind="action"`，保留自身文字作名称，行标签与说明一起进 `aria-describedby`。标签与说明带 `break-words`，防插件传入的长串盖住控件。
- 每行标签与简短说明居左，控件（Switch、Select、输入框、图标/按钮）居右对齐，列表行操作适量用通用线性图标减少文字冗余。用户 TS 插件的声明式 Schema 严格复用同一分组行组件，禁止注入自定义样式。

## 8. 图标与空白/错误态

- **图标规范**：全站仅使用 `lucide-react`，默认 `strokeWidth={1.6}`；导航/按钮 `16px`，时间轴与元信息 `14px`，空状态唯一主图标 `24px text-fg-tertiary`。
- **空状态**：居中 1 个 `24px` 线性图标 + 1 句事实标题（`text-heading`）+ 1 句精简说明（`text-ui text-fg-secondary`）+ 最多 1 个主动作按钮，不放营销口号、插画或彩色渐变卡片。
- **错误提示**：内联显示在触发位置附近（`bg-danger-soft text-danger rounded-sm px-3 py-2 text-ui`），写明具体错误原因与可执行的下一步操作。
