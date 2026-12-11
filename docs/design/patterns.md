---
status: active
updated: 2026-12-12
---

# 核心界面原型与组件模式

本文件定义 `zach-agent` 主工作台、核心 Agent 交互组件与设置视图的布局和细节规范。颜色、字号、圆角、阴影与动效一律使用 [tokens.md](tokens.md) 的语义类（如 `text-ui`、`rounded-sm`、`shadow-composer`），不写任意值括号；布局尺寸（宽、高、间距）可以用 Tailwind 间距类或 `max-w-[680px]` 这类布局括号。图标尺寸写 `lucide-react` 的 `size` 属性。

## 1. 统一底座顶栏、等高独立嵌面与双停靠工作面板

外框底色 `bg-surface-sidebar`，顶设贯穿全窗的 `40px` 统一底座顶栏（`h-10`），下方左导航、中对话与按需工作面板等高齐平（[ADR-0026](../architecture/adr/0026-three-column-workbench-and-pty-terminal.md)）：

- **全局顶栏（TitleBar，`40px`）**：`bg-surface-sidebar`，挂 `data-tauri-drag-region`。左端放品牌与侧栏开关（展开态定宽 `220px` 对齐左栏；设置页放返回钮与“设置”），中部仅放会话标题（工作区归属由底部输入舱常驻工作区选择器唯一承载，顶栏不重复镜像），右端放唯一工作面板开关（`Ctrl/Cmd+J`，随停靠切 `PanelRight` / `PanelBottom` 与 6px 呼吸点）及 Windows/Linux 三键（`44×40px`、`rounded-none`，关闭悬停 `bg-danger text-on-danger`）。macOS 原生 `Overlay` 交通灯恒留左上 `72px` 安全距；浏览器预览隐藏窗口三键。
- **左栏（Sidebar）**：宽 `220px`（可收折），`bg-surface-sidebar`，紧贴顶栏下方与嵌面同高起跳。
- **嵌面工作舞台（`data-workbench-stage`）**：右底（左栏收起含左缘）留 `6px` 外缝，随停靠在横/纵向切换，栏间 `8px` 缝隙即拖拽手柄（悬停/聚焦/拖动点亮居中 `2px` `bg-accent`）：
  - **主对话嵌面（`data-canvas-sheet`）**：`rounded-sm bg-surface-canvas shadow-sheet`，内嵌唯一纵向滚动区 `data-canvas-scroll`（右停靠保底宽 `420px`，底停靠保底高 `240px`）。
  - **按需工作面板（`data-right-pane`）**：独立 `rounded-sm shadow-sheet` 嵌面，冷启动收起，支持**右侧**（默认 `480px`，钳位 `[320, min(floor(S*0.65), S-428)]`，`< 1320px` 与左栏双向互斥）与**底部**（默认 `260px`，钳位 `[160, min(floor(H*0.60), H-248)]`，任意窗宽均与左栏共存）一键切换并持久化。顶设 `36px` 同色一体化面板头（模块 `>= 2` 才显切换段，最右放停靠钮；终端仅承载全局人类标签，同目录显 shell 简名，带状态点/悬停完整路径与清屏/新建），主体用 `bg-terminal-bg` / `text-terminal-fg`（亮 `#F1F4F8` / 暗 `#12151C`）挂 `@xterm/xterm`（`py-3 pl-3.5 pr-0`，不再重复铺设冗余状态底栏）。切设置页以 `hidden` + `inert` 保活。

## 2. 左栏导航与会话列表

- **顶部区**：紧贴全局统一顶栏下方，直接呈现微抬升「新建会话」操作行（`bg-surface-raised shadow-card`，图标保持中性 `text-fg-secondary`，不做高饱和整块彩底按钮）；品牌徽标与收折侧栏图标按钮由统一 `40px` 顶栏左端定宽 `220px` 承载。
- **中间会话列表**：
  - 按时间分组（今天 / 昨天 / 更早），分组标题用 `text-meta text-fg-secondary`。
  - 每条会话高 `34px`、`rounded-sm`、单行 `truncate`、`text-ui`。
  - 选中态采用实体抬升卡面 `bg-surface-raised text-fg font-medium shadow-card`，**不加左侧彩色竖条、不整行染彩底**；运行中会话右端展示 `6px` 青瓷松石呼吸点（`bg-accent dot-accent-halo animate-breathe`）。
  - 删除/重命名按钮仅在行悬停或焦点内淡入。
- **底部固定入口**：上方一条 `1px border-hairline`，仅呈现当前已开放的入口（现阶段为独立的 `设置`，后续功能实际交付时再追加对应入口，不放灰置的“后续版本”占位项），每项为 `16px` 线性图标 + `text-ui` 文字，行为与会话项保持一致。
- 左栏内不使用 `bg-surface-subtle`：亮色下它与 sidebar 对比仅 1.03:1，等于不可见。

## 3. 主画布对话流

- **工作列约束**：居中 `max-w-[1000px] w-full mx-auto px-4 @lg:px-6`（`@container` 窄栏 `< 512px` 收紧内边距、缩进并放宽用户气泡），内宽上限 `952px`，兼顾文本行长与代码、Diff、表格及时间轴舒展。轮次留白 `28px`，段距 `12px`。
- **用户消息**：右对齐，`max-w-[88%] @lg:max-w-[78%]`，容器用 `border border-accent-border bg-accent-tint text-fg text-body rounded-lg px-4 py-2.5`（零阴影）。下方右对齐常显 24 小时制时间（`text-meta text-fg-secondary tabular-nums`），左侧固定占位放「复制」（1.5s 勾选）与「回退」`icon-sm` 按钮（默认隐藏，`group-hover`/`group-focus-within` 显现防误点与跳动）；回退用 `Dialog` 确认（默认焦「取消」，见 [ADR-0023](../architecture/adr/0023-message-timestamps-and-session-rewind.md)）。
- **新会话空态与底部输入舱**：悬浮输入舱固定停靠画布底部（`data-composer-dock`）；桌面端就绪新会话仅留轻标志与 `开始新对话` 标题，非就绪态维持居中引导。
- **助手消息**：**零气泡、零边框、零机器人头像**，直接左对齐铺在 `bg-surface-canvas` 上（`text-body`）；代码块用 `bg-surface-subtle border border-hairline rounded-md font-mono text-code` 配右上角复制按钮；仅在终态（`completed` / `cancelled` / `max_steps_exceeded` / `failed`）于整轮最底部左对齐常显一次 24 小时制时间（`text-meta text-fg-secondary tabular-nums`），`streaming` 隐藏。
- **非破坏性压缩分界线**（[T-085](../specs/T-085-chat-compaction-ui.md)）：按 `createdAtMs` 交错入流，收折为发丝线居中单行钮，展开以 `bg-surface-subtle rounded-md` 呈摘要、文件与元信息；压缩中复用青瓷呼吸点状态行。
- **贴底跟随与快速回底按钮**（T-042、T-043，`useStickToBottom`）：切入会话落底，距底 ≤ `32px` 时自动跟随；上翻（滚轮上滑 `150ms` 内确认上移）解除跟随，落底、点回底或发消息恢复。有对话且离底时在输入舱正上方悬浮 `32×32px` 圆形按钮（`absolute inset-x-0 bottom-full mb-1`，`bg-surface-raised shadow-composer rounded-full`，`z-20` 弹层下方）：静止 `ArrowDown`，运行中呼吸态 `ChevronsDown`。
- **滚动条**（T-042）：全站统一 macOS 风格细滚动条，无轨道、无箭头，圆角滑块在指针悬停滚动区域或滚动期间显出（停滚且离开后自动隐藏；静止可见 `5px`，悬停滑块 `7px` 且加深），颜色取 `--scrollbar-thumb` / `--scrollbar-thumb-hover`。

## 4. 汇总条与双模式时间轴（运行态过程叙事流 / 终态按步回溯）

Agent 执行推理、中间正文输出、文件读写与命令执行时，按生命周期区分**运行态过程叙事流**与**终态按步回溯视图**（`T-052`）：

- **运行态默认视图：过程叙事流（默认展开）**：
  - 顶部保留单行抬升汇总状态条（`min-h-8 py-1 px-2.5 flex-wrap bg-surface-raised shadow-card`，允许窄屏自然折行）：`6px` 青瓷松石呼吸点（`rounded-full bg-accent dot-accent-halo animate-breathe`）、按阶段切换的当前状态（`等待审批` → 正在执行的工具动作如 `正在运行 cargo test` → `等待模型响应` → `正在思考` → `正在生成`）、实时跳动总耗时微分组与实时累计真实上下行 Token 微分组（严禁离线估算或 `~` 前缀）。
  - **去掉“第 K 步”步头与单步指标带**，将跨步过程拍平为按时间推进的连续语义流，并在语义边界自动收缩已完成细节（均尊重用户手动展开/收起）：
    1. **叙述正文**：中间说明文本与末段流式正文直接以 `text-body text-fg` 左对齐铺在阅读列（无气泡、无边框、无缩进），充当阶段分隔且在大循环结束切入落底正文时不跳动；
    2. **思考过程**：进行中自动展开限高（`max-h-24`）自动贴底的实时预览（加密思考仅呈单行占位），思考结束（开始输出正文或调工具）自动收折为单行 `已思考 …`，点击可看全文；
    3. **只读探索簇**：连续的 `file_read` / `file_list`（无报错、无中止、无未决、被拒或已中止审批卡）自动跨步合并并吸收其间无正文已完成思考；活跃时展开明细，离场后收折为单行语义摘要（如 `已查阅 3 个文件、1 个目录`）；仅 1 项只读工具且无吸收思考时直接渲染单行工具不套组；报错、中止或带未决/被拒/已中止审批卡的只读调用必须独立露出，审批获批放行后恢复正常合并；
    4. **变更与终端里程碑**：`file_edit` / `file_write` / `terminal_exec` 与未知工具保留独立行；`file_edit` 附 `+N`/`-M` 统计与语义增删底色；`terminal_exec` 展开后触发行收口为「运行 + 状态/耗时」（`sr-only` 保完整可访问名），异常退出码/超时/信号与中止状态收敛到触发行右侧耗时前单处呈现，下方呈同字体栈（`13px/1.5`）、同选区与 `--terminal-*` 色板的纯净只读终端面（`bg-terminal-bg border-hairline rounded-sm`，不再在终端视口内重复印退出码/中止状态）：上方固定原生提示符（Windows `PS <cwd>>` / POSIX `<dir> $`）+ 轻量语法高亮命令 + 快捷复制钮（长命令自身限高防挤占），下方发丝分隔独立输出滚动区承载着色流式输出（安全 ANSI SGR 与 `\r` 折叠）；运行中仅输出区同步贴底并显呼吸竖条光标，退出码 0 离场收起，报错保持展开；
    5. **超长任务按需折叠**：保留末尾至少 `6` 个语义块（且绝不折叠含运行中状态或未决审批卡的块）；当可折叠前序已完结块数 `>= 4` 时，在顶部收折为单行轻量 `更早过程 · …` 按钮，点击原位展开且后续推进不强行收回。
  - 审批挂起规则延续 `T-051`：存在 `pending`/`submitting` 审批卡时，全部计时暂停并仅在顶部汇总条保留唯一 `等待审批` 与呼吸点；正下方已挂载未决审批卡的工具行右侧不重复显示 `等待审批` 与呼吸点（已运行 ≥ 100ms 保留静态冻结秒表，刚起步拦截留白）；琥珀色严格限定于高风险 `ApprovalCard` 内部；锁定展开期间外层折叠按钮置 `aria-disabled="true"`、取消悬停反馈并隐去折叠箭头。禁止旋转、弹跳、彩虹环与边框扫光。
- **克制视图切换入口**：仅在外层时间轴展开时，于顶部汇总行右侧提供无框无底色的轻量切换按钮（`12px` 线性图标 `ListTree` / `AlignLeft` + `按步` / `过程`，`text-meta text-fg-secondary hover:bg-fill-hover hover:text-fg`）；外层收折时完全隐藏，不增加收折态视觉密度；审批挂起时仍可切入按步视图核查模型与指标且不抢占审批卡默认焦点。手动切换仅在当前生命周期阶段（运行态或终态）生效，大循环结束时自然落回终态按步回溯视图。
- **终态默认视图：按步回溯视图**：
  - **正常完成（自动收折）**：回合正常完成（`completed`）时，外层时间轴自动收折为紧贴底部正文上方的单行抬升汇总条（`min-h-8 py-1 px-2.5 flex-wrap bg-surface-raised shadow-card hover:bg-fill-hover rounded-sm`）：中性灰 `14px` 线性图标 `ListChecks`（`text-fg-secondary`）+ 状态步数（`text-ui font-medium text-fg tabular-nums`，如 `已完成 4 步`）+ 计时/平均速率微分组（总耗时与终态加权平均纯生成速率，发丝竖线隔开）、真实上下行 Token 微分组（千以下整数，千级起 k/M 缩写）与终态本轮缓存命中微分组（无真实上报时省略）+ 轻量 `ChevronRight`，不贴绿色徽章也不染彩色完成图标。若用户在本轮期间手动切换过总时间轴折叠状态，尊重用户选择，不在结束时强行抢夺。
  - **纯正文收尾步与单步简单问答**：若最后一步为无工具、非空正文的收尾步，该步正文零气泡零边框直接铺在画布底部；点开外层汇总条后（无论按步视图还是过程视图），**不得重复渲染已在底部铺出的收尾正文**。只有 1 步且无工具、无推理的简单纯文本问答，同样保留顶部轻量汇总条，下方直接渲染干净的助手正文。
  - **异常终态（保持展开）**：回合以 `failed`、`cancelled` 或 `max_steps_exceeded` 结束时，默认进入按步回溯视图且外层与全部步保持展开（汇总条前缀切为 `未完成`、`已停止`、`已达步数上限`），确保报错原因（`text-danger`）、已中止工具、中断前已流出的部分文本与步级模型/停止原因/Token 指标直接可见，并与 SQLite 历史加载保持同构。
- **单步容器、双行结构化步头与微分组（按步回溯展开态）**：
  - 点击汇总条原位平滑展开（`duration-180 ease-apple`），外层左侧绘制 `1px border-hairline` 竖向导轨，**严禁卡片套卡片、禁止彩色左竖条、禁止渐变、彩色胶囊与装饰阴影**。
  - 每步显示双行结构化步头（`min-h-7 py-1 rounded-sm hover:bg-fill-hover`），支持按步折叠/展开：
    - **首行**：`14px` 旋转 `ChevronRight`（审批锁定期保留占位但不可见）+ `第 K 步`（`shrink-0 font-medium text-fg`）+ 当前具体模型名（`min-w-0 flex-1 truncate font-mono text-meta text-fg-secondary`，带 `title` 悬浮全名，获充裕横向空间，绝不被大数字挤压）+ 右侧整步耗时（运行中为实时跳动 `X.Xs`、审批挂起显示静态冻结耗时或留空、终态为权威 `durationMs`）+ 正常非挂起运行中右端 `6px` `animate-breathe` 圆点。
    - **次行**：与 `第 K 步` 左对齐的独立指标带（`mt-1 flex flex-wrap items-center gap-x-2 gap-y-1 pl-5.5`），窄屏或大数字下自然换行且各步纵向对齐；若步骤既非等待首字态又无任何 TTFT/`tok/s`/真实 Token 指标则不渲染次行，保持紧凑单行。
  - **极简微分组（次行与顶部汇总条指标区共享）**：容器采用 `bg-surface-subtle rounded-xs px-1.5 py-0.5 text-meta tabular-nums`，组内相邻子项以 `h-2.5 w-px bg-hairline` 发丝竖线隔开，图标统一 `12px` `strokeWidth={1.6}`：
    - **计时/速率组**：`Clock` + 弱灰标签（`等待首字`/`首字`）+ 深墨数值（`font-medium text-fg`，等待首字期间实时跳动 `等待首字 X.Xs`，首个有效输出到达即刻锁定精确 `首字 Xms`）；有速率时竖线后接 `Gauge` + 深墨数值（百以下一位小数、百级取整、千级起 `1.2k`，`title` 给出精确值）+ 弱灰单位 `tok/s`；
    - **上下行 Token 组**：`ArrowUp` + 深墨上行；仅当收到真实下行时才以竖线隔开并渲染 `ArrowDown` + 深墨下行（流首仅知上行时绝不虚构 `↓0`）。数值四舍五入后小于 `1,000` 原样显示，千级起缩写为 `1.5k` / `12.3k` / `123k` / `1.2M`，悬浮 `title` 给出精确千分位；流中增长按 `400ms` 缓出逐帧过渡（首次出现直显、下降立即跳变、终态立即落定、`prefers-reduced-motion` 下不过渡）。展开详情 `<dl>` 网格始终显示精确值。
    - **缓存命中组**（[T-055](../specs/T-055-cache-hit-rate-ui.md)、[T-056](../specs/T-056-turn-summary-rate-and-cache.md)）：紧随 Token 组，弱灰标签 `缓存` + 深墨整数百分比（如 `缓存 47%`，非零不足 1% 显示 `<1%`），悬浮 `title` 给出精确缓存读 / 上行（及缓存写；回合级附前缀 `本轮` 与统计步数）；仅当协议真实上报缓存读时渲染，未上报绝不显示 `0%`。回合汇总条仅在终态展示本轮缓存命中率与本轮加权平均纯生成速率（按 `Σ下行 / Σ纯生成耗时` 与总耗时同组、以发丝竖线隔开），运行态保持精简不展示；展开详情 Token 段在 `缓存写` 后追加 `缓存命中`；会话级总耗时、平均速率与缓存命中率统一置于输入舱下方只读信息带（见第 6 节）。
  - **终态默认全步展开**：终态（含多步正常完成与异常终态）展开外层时间轴时，**所有 `第 1 步..第 N 步` 默认全部展开**，方便一次扫视全流程每步结果而无需逐个点击；单步步头仍可手动收起，步内各条推理与工具的原始大段详情保持按需点击展开。若流中用户主动切换至按步视图，保持已有后继的已完成步即时收起、运行/失败/末步展开的紧凑规则。
  - 步内依次呈现：① 推理摘要行（`14px` `Lightbulb`；无推理且无工具/可见正文时为 `模型响应` 行，按步视图下不重复复读步头已展示的模型名与同值耗时，运行态紧邻呼吸点跳动秒表；两者展开详情区 `UsageDetail` 改为结构化响应式 `<dl>` 键值网格，以 `border-t border-hairline` 分隔模型名（整行 `break-all`）、计时段（首字 / 模型 / 整步 / 速率）与 Token 段（上行 / 下行 / 缓存读 / 缓存写 / 推理））；② 该步中间文本或中断前部分文本（收尾步不重复）；③ 语义化工具调用行（运行态紧邻呼吸点跳动秒表、下方已挂未决审批卡时暂停并去掉重复状态与呼吸点，点击展开 `bg-surface-subtle rounded-sm font-mono text-meta` 详情块，失败时仅该步骤/工具图标与报错行切 `text-danger`）；④ 归属该步的流内审批卡；⑤ 无工具行承接的异常/中止状态行。

## 5. 流内审批卡（In-stream Approval Card）

高风险命令或工作区外路径触发停驻确认时，卡片在对话流中以嵌入式 macOS 系统确认样式呈现：

- **容器**：`overflow-hidden rounded-md border border-border-strong bg-surface-raised shadow-card`。**不加左侧彩色竖条**：圆角卡片上的异色左边框在转角处会出现斜接色块，且“彩色左竖条”本身是常见的模板化特征。顶部采用分栏淡染抬头带（常规审批 `bg-accent-tint` 配 `text-accent` 图标，高风险审批 `bg-warning-soft` 配 `text-warning` 警告图标与标签），主体区保持清晰留白与层次。
- **结构**：
  1. 顶部一行：
     - **常规审批**：位于 `bg-accent-tint border-b border-hairline` 淡染抬头带内，`16px` 对应工具的青瓷松石线性图标（`text-accent`）+ 权限标题（`text-heading text-fg`，动词与工具行一致，如“请求列出目录”“请求执行终端命令”），不贴“普通风险”标签；
     - **高风险审批**：位于 `bg-warning-soft border-b border-hairline` 琥珀抬头带内，`16px` 警告图标 `TriangleAlert`（`text-warning`）+ 权限标题 + `高风险` 纯文字标签（`text-meta font-medium text-warning`，不做彩色胶囊）。
  2. 说明行（按需渲染）：常规审批隐藏引擎默认回退话术（`工具 \`…\` 未命中任何放行规则…`）；特定策略理由与全部高风险理由完整展示，并将反引号片段安全渲染为行内 `<code>`，不裸露原始反引号。
  3. 中部详情：`bg-surface-subtle rounded-sm font-mono text-code` 完整展示规范化目标路径（`file_list` 的 `.` 还原为工作区目录路径）、完整命令或写入/编辑变更预览（`file_write` 完整内容、`file_edit` 语义增删色 diff）；单行短目标使用紧凑 `px-3 py-2`，多行/预览块使用 `px-3 py-2.5`；风险级别为高时底色换成 `bg-warning-soft`。超长可纵向滚，严禁截断隐藏危险参数。
  4. 底部操作栏，左右物理分离（`justify-between`）：
     - 左侧（仅常规审批）：`本会话始终允许`，最弱的纯文字按钮（`text-ui text-fg-secondary hover:bg-fill-hover rounded-sm`），明示仅对当前会话与工作区生效；
     - 右侧（二元主决策）：`拒绝`（描边按钮 `text-ui text-fg border border-border-strong rounded-sm`）+ `仅本次允许`（唯一青瓷松石实心按钮 `text-ui bg-ink text-on-ink btn-primary-depth hover:bg-ink-hover rounded-sm`，按 macOS 习惯放在最右）。
- **归步嵌入、折叠穿透、裁决退场与焦点规则**：审批卡作为临时阻塞确认门，仅在 `pending` / `submitting` 期间以完整卡片呈现并按 `(runId, stepIndex)` 精确归属到触发它的步骤内部（紧邻对应工具行下方并与步内正文左右对齐，严禁跨不同 `runId` 错配）；当外层时间轴或所属步骤处于折叠态时，只要存在未决审批卡，必须保证外层与该步强制展开且卡片对用户可见可交互，锁定展开期间忽略折叠切换点击以免破坏原有折叠记忆。一旦批准通过（`approved`），卡片立即退场并从会话内存清理，使当屏时间轴与 SQLite 历史加载保持视觉同构；已归属工具行的拒绝（`denied`）与中止（`aborted`）同样退去大卡片容器，分别由对应 `ToolRow` 的红色拒绝说明行与中性 `已中止` 说明行承接；仅当无对应工具行承接（`trailing` / 同轮兜底 / 轮次外兜底）且状态为 `denied` / `aborted` 时，收敛为无边框、无抬升底色与无参数块的单行轻量状态行。卡片出现时默认焦点一律落在 `拒绝`；风险级别为高时不渲染 `本会话始终允许`；当前可见会话同时有多张待审批卡时，只有最新一张拿默认焦点。

## 6. 底部悬浮输入舱（Floating Composer）

- 停靠层与遮挡（T-044）：`sticky bottom-0 z-10 w-full` 整宽贴底，内铺 `.composer-fade`（`absolute inset-x-0 -top-8 bottom-0 pointer-events-none`，位于 `relative` 工作列之前防盖输入舱）遮住底缝与两侧滚出正文；工作列 `max-w-[1000px] px-4 @lg:px-6 pt-2`（无统计 `pb-4`，有统计 `pb-2`）。
- 会话级指标信息带（[T-073](../specs/T-073-session-metrics-bar-ui.md)、[T-085](../specs/T-085-chat-compaction-ui.md)）：输入舱正下方无框居中带（`mt-2 text-meta text-fg-secondary tabular-nums`，发丝竖线分隔），按需呈耗时、速率、缓存命中与上下文占用（达阈值切 `text-warning`，硬裁剪/≥95% 切 `text-danger`）；点击上下文弹 `shadow-popover` 浮层呈三项分项条、阈值刻度与手动压缩入口；无数据隐藏。输入舱支持 `/compact [重点]`，压缩中主按钮切停止并响应 `Escape`。
- 容器：`bg-surface-raised rounded-lg shadow-composer px-3 @lg:px-4 pt-3 pb-2.5`，聚焦实色 `focus-within:ring-1 focus-within:ring-accent`（≥ 3:1，禁透明度修饰）。
- 输入区：自适应多行文本框（`text-body`，带 `aria-label`），`min-h-11` 经 `useAutoResizeTextarea` 扩至 `min(140px, 22vh)` 后滚动。
- 底部工具行：`border-t border-hairline` 分隔；左 `min-w-0 flex-1` 承载模型胶囊（`border-hairline bg-surface-subtle`，思考强度 `bg-accent-soft text-accent`，右上 `Blocks` 跳模型广场，窄栏左栏收至 `140px`）与工作区胶囊（已绑 `text-accent`），窄栏自适应截断；右单一 `32×32px` 实心主按钮（`shrink-0 rounded-full`，空输入禁用，生成/压缩切停止，审批阻塞暂退 `outline`）。上方回底按钮见第 3 节。

## 7. 独立设置页、现代控件与文案减负原则

- **非必要零说明原则（T-062）**：全应用控件本身已一目了然的位置（主题、名称、路径、权限动作、默认空态、通用输入框快捷键等）严禁堆砌 `description` 解释小字或复述型页眉副标题；输入格式校验与边界约束后置到提交失败时的内联报错；界面不直出后端内部标识（如 `file_read`、`terminal_exec`）或架构词（如“三层拦截”“持久化”）。
- **独立全页设置结构**：与对话页同构的 `40px` 底座顶栏 + 等高圆角嵌面（切页零跳动）：顶栏左 `220px` 放返回钮与“设置”（macOS 留 `72px`），右仅留 Windows/Linux 三键；左栏 `w-[220px]` 放 `SearchField` 与分类 Tab（选中态 `bg-surface-raised shadow-card` 配 `text-accent` 图标）；右栏 `rounded-sm bg-surface-canvas shadow-sheet` 主体居中 `max-w-[760px] mx-auto px-6 pt-5 pb-12`（`space-y-6`），搜索跨分类即时筛选。
- **现代控件选型**：
  - **2–3 项小集合互斥切换**：统一复用 `src/lib/ui/segmented-control.tsx` 的 `SegmentedControl`（`role="radiogroup"` + `role="radio"`、键盘左右/Home/End 导航、`bg-control-track control-track-inset` 微内凹槽 + `bg-control-active control-thumb-raised` 轻微立体抬升滑块），替代呆板的 2–3 项下拉框（如默认工具权限、自定义规则动作/风险/范围）；默认 `md` 档高 `32px`（`h-8`，`text-ui`），与 `TextField`、`Select`、`Button size="md"` 同高同字号。
  - **二元开关（Switch 原语）**：统一复用 `src/lib/ui/switch.tsx` 的 `Switch`（不收 `className`，`h-5.5 w-10` 轨道，关闭态 `bg-control-track control-track-inset`、开启态 `bg-accent`，圆点始终使用洁净亮白 `bg-control-knob control-thumb-raised`），替代各处手写 `role="switch"`。
  - **搜索输入（SearchField 原语）**：统一复用 `src/lib/ui/search-field.tsx` 的 `SearchField`（`size="md"` `h-8 text-ui` 用于侧栏设置搜索，`size="sm"` `h-7 text-meta` 用于卡片与弹窗内模型筛选，内置图标、Escape 清空与清空按钮）。
  - **主题外观**：使用 3 枚等宽微型桌面窗口预览卡（`浅色` / `深色` / `跟随系统`），通过 `src/styles.css` 局部作用域 `[data-theme-preview="light"|"dark"]` 精确复用全局 Token 渲染，零硬编码色值。
  - **多选项下拉（自定义 Select 原语）**：全站禁止使用浏览器原生 `<select>`，统一复用 `src/lib/ui/select.tsx` 的受控 `Select`（`role="combobox"` + Portal `role="listbox"`、`shadow-popover`、键盘导航与 `bg-fill-selected` 选中态）。
  - **单行文本输入（TextField 原语）**：设置行与对话框表单的文本输入统一复用 `src/lib/ui/text-field.tsx` 的 `TextField`（`h-8 rounded-sm border-border-strong bg-surface-canvas`，等宽标识加 `mono`），输入框 + 按钮的组合包进 `FieldCluster`；`SettingsRow` 控件槽里禁止原生 `<input>` / `<textarea>`。带图标与清空按钮的搜索框走 `SearchField`，不进宽度阶梯。
  - **按钮尺寸档位（Button 原语）**：`Button` 的 `outline` 变体采用 `bg-surface-raised` 实底以在浅灰分组内保持明确可点击感；设置域统一使用 `size` 档位（`xs` 24px / `sm` 28px / `md` 32px / `icon-xs` 20px / `icon-sm` 24px / `icon-md` 28px，图标按钮统一 `rounded-xs`）。
  - **行内控件宽度与高度**：设置行右侧控件按 `src/lib/ui/control-width.ts` 三档取宽（`TextField` / `Select` 不收 `className`，禁手写宽度）：
    - `field`（`w-60 max-w-full`，240px）：文本输入、`Select` 与 `FieldCluster`（内嵌 `fill` 输入框）统一宽度，同高 32px、右缘对齐，`Select` 不随选项缩窄。
    - `compact`（`w-24`）：仅限同排短数字（如步数上限）。`fill`（`w-full min-w-0 flex-1`）：兼容 `FieldCluster` 剩余宽与块级/网格填满（防 `size=20` 溢出）。
    - Switch、`SegmentedControl`（32px 高）、纯文字保持自身宽度。
    - 机械防线：`design-guard` 拦截控件槽内的原生文本输入与全站原生 `<select>`；E2E `assertSettingsControlWidths`（`e2e/layout-invariants.ts`）断言同一作用域内 field 档控件均为 240px、行内 `field` 控件与 `SegmentedControl` 同高 32px 且右缘对齐、行内文本输入与下拉框都挂了宽度档位。
  - **即时保存优先**：设置项变更（外观、工具权限、规则、禁止访问路径等）优先采用自动即时保存（带并发串行化与失败回滚报错），去掉底部常驻大按钮的心智负担，且不在分组标题右侧常驻多余的“已保存”小字，仅在失败时内联报错并回滚。
  - **短模式集合**：禁用路径等短等宽模式列表采用流式 Tag 胶囊组（`flex flex-wrap gap-1.5`，单项 `bg-surface-raised border-hairline rounded-xs`），替代占满整宽的沉重竖表。
- **模型广场（T-063）**：已添加服务商在 `760px` 设置列采用 `grid-cols-1 md:grid-cols-2` 单层抬升卡（`rounded-md bg-surface-raised shadow-card`，禁卡片套卡片与卡内展开模型），展示 `ProviderIconTile`、名称、摘要（「使用中」用 `bg-accent-soft text-accent`，缺密钥显琥珀 `未配密钥`，自定义网关显主机）及刷新/编辑/删除按钮；下方「快速添加」以单行抬升按钮承载 `18px` 图标与名称（空态用双列水平卡）；最底部设独立「模型测试」区（单一 `bg-surface-raised shadow-card` 容器 + 紧凑筛选/全选搜索栏 + `bg-surface-canvas` `max-h-[300px]` 列表，勾选行用 `bg-fill-selected`），支持多选并发与单测；每行全态常显与模型选择器一致的无框内联服务商标识（图标 + 名称，跨服务商同名模型以 `font-medium text-fg` 区分，同名服务商附主机或 ID），连通显 `text-success`，失败右侧仅留中性 `重试` 并在行下单处报错。
- **模态对话框原语（Dialog）**：设置中的多字段复合表单及不可逆危险删除确认统一复用 `src/lib/ui/dialog.tsx`（`bg-surface-scrim` 遮罩、`bg-surface-raised` 抬升面板、`rounded-lg`、`shadow-popover`、固定顶底栏与可滚动主体、`Tab` 焦点陷阱与关闭回焦）；层级 `z-40` 低于 `Select`（`z-50`）并在冒泡阶段响应 `Escape`；高危删除确认默认焦点落在安全的「取消」按钮，主危险动作使用 `Button variant="destructive"`。
- **分组与行原语**：每个分组为标题行（标题 `text-meta font-medium text-fg-secondary` 居左，与 `13px` 行标签拉开明确层级；可选 `action` 操作插槽居右，不把“新增/恢复”伪装成独立数据行）+ 分组列表容器（`bg-surface-raised shadow-card rounded-md`，内部行间以 `1px border-hairline` 分隔，首行上方与末行下方不画横线）。
- 原语为 `src/shared/settings-group.tsx` 的 `SettingsGroup` / `SettingsRow`，不收 `className`；`SettingsRow` 支持可选左侧 `icon` 线性图标，控件经 `control` 渲染函数拿到属性并直接展开：表单控件（默认 `kind="field"`）由 label 关联；按钮行用 `kind="action"`，保留自身文字作名称，行标签与说明一起进 `aria-describedby`。标签与说明带 `break-words`，防插件传入的长串盖住控件。
- 每行标签（及确有必要时的精简说明）居左，控件（Switch、SegmentedControl、Select、输入框、图标/按钮）居右对齐。用户 TS 插件的声明式 Schema 严格复用同一分组行组件，禁止注入自定义样式。

## 8. 图标与空白/错误态

- **图标规范**：常规交互图标统一使用 `lucide-react`（`strokeWidth={1.6}`；导航/按钮 `16px`，时间轴/元信息 `14px`，微分组 `12px`，空状态主图标 `24px text-fg-tertiary`）。品牌彩色标识收口在 `src/shared/provider-icon.tsx` 与 `src/shared/terminal-shell-icon.tsx`。
- **品牌彩色只用于厂商与终端 shell 标识**：官方 logo 由 `unplugin-icons` 在构建期从本地 Iconify JSON 集（`@proj-airi/lobe-icons` 与 `@iconify-json/{devicon,vscode-icons,logos}`）按需内联，运行时不联网（禁用 `@iconify/react`）。内置 AI 服务商映射见 `provider-icon.tsx`（自定义网关用 lucide `Server`）；受控终端 shell 映射见 `terminal-shell-icon.tsx`（PowerShell 7 黑底与 Windows PowerShell 5.1 蓝底按官方区分，Git Bash / bash / zsh 用各自官方标识，「自动」与 `/bin/sh` 用 lucide `Terminal`）。含 `<defs>` 渐变的图标在编译期用 `React.useId()` 作用域化 `id` / `url(#...)` / `href="#..."`，防多实例或隐藏副本冲突。品牌色不外溢为按钮、徽章或文字色；`~icons` 仅允许在上述两原语引入，由 `design-guard` 拦截（见 [anti-patterns.md](anti-patterns.md) 第 1 节）。
- **暗色可读性**：单色标识（OpenAI、OpenRouter、Moonshot）直接采用 `fill="currentColor"`，随容器语义前景色（`text-fg` / `text-fg-secondary`）在亮/暗与强制主题下自动切换，无需渲染双份 SVG；彩色标识（Anthropic、DeepSeek、智谱、DashScope）自带高对比品牌色，亮暗画布均清晰可辨。
- **空状态**：居中 1 个 `24px` 线性图标 + 1 句事实标题（`text-heading`）+ 仅在需要下一步引导时配 1 句精简事实说明（`text-ui text-fg-secondary`）与最多 1 个主动作按钮（常规可直接使用的新对话空态不堆砌多余说明），不放营销口号、插画或彩色渐变卡片。
- **错误提示**：内联显示在触发位置附近（`bg-danger-soft text-danger rounded-sm px-3 py-2 text-ui`），写明具体错误原因与可执行的下一步操作；同一错误只在一处呈现（对话步内失败由时间轴异常行/报错工具行唯一承接，不再在输入舱上方重复横幅；模型测试失败仅在模型行下展示原因；弹窗表单校验统一收口到底栏报错条）。
