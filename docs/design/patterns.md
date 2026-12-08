---
status: active
updated: 2026-12-09
---

# 核心界面原型与组件模式

本文件定义 `zach-agent` 主工作台、核心 Agent 交互组件与设置视图的布局和细节规范。颜色、字号、圆角、阴影与动效一律使用 [tokens.md](tokens.md) 的语义类（如 `text-ui`、`rounded-sm`、`shadow-composer`），不写任意值括号；布局尺寸（宽、高、间距）可以用 Tailwind 间距类或 `max-w-[680px]` 这类布局括号。图标尺寸写 `lucide-react` 的 `size` 属性。

## 1. 通顶双栏无边框窗口壳与内嵌画布纸张

默认窗口尺寸 `1280 × 800`（最小 `880 × 560`），整体以 `bg-surface-sidebar` 为外框底座，取消横贯全宽的传统标题栏，保持左右两栏独立通顶：

- **左栏（Sidebar）**：默认宽 `248px`（允许收折），底色 `bg-surface-sidebar`。顶部保留 `44px` 拖拽区（`data-tauri-drag-region`），展示克制品牌徽标与收折侧栏按钮。
- **右栏（Main Canvas Sheet）**：`flex-1 min-w-0`，底色 `bg-surface-canvas`。常规非最大化窗口下外围保留 `6px` 底座边距（左栏展开时左侧 `0px`，收折时四边 `6px`）并配 `rounded-md shadow-sheet` 形成立体内嵌画布纸张；窗口最大化时自动归零边距与圆角、补齐左栏 `1px border-hairline`，确保 Windows 右上角窗口三键紧贴屏幕边缘。顶部 `44px` 粘性导航条使用 `.surface-glass border-b border-hairline`，承载当前会话标题、已绑定工作区微标签与右侧缓存命中率胶囊。
- **跨平台窗口控制**：
  - **macOS**：Rust 窗口启用原生 `titleBarStyle: "Overlay"`，原生红黄绿交通灯嵌在左栏左上角；左栏顶部为交通灯预留 `72px` 左侧安全距。
  - **Windows**：保持 `decorations: false`，只在右栏顶部最右侧渲染 3 个极简控件（宽 `44px`、高 `44px`、`rounded-none`、居中 `12×12` 视口 / `10×10` 等宽 Windows 线性图标；最大化时中间按钮自动切为重叠双框“还原”图标并同步 `aria-label="还原"`）；最小化/最大化悬停用 `bg-fill-hover`，关闭悬停用 `bg-danger text-on-danger`。
  - **浏览器预览 / 非 Tauri 环境**：自动隐藏窗口控制按钮，避免出现失效按钮。

## 2. 左栏导航与会话列表

- **顶部区**：青瓷微染品牌徽标 + 收折侧栏图标按钮 + 微抬升「新建会话」操作行（`bg-surface-raised shadow-card`，图标保持中性 `text-fg-secondary`，不做高饱和整块彩底按钮）。
- **中间会话列表**：
  - 按时间分组（今天 / 昨天 / 更早），分组标题用 `text-meta text-fg-secondary`。
  - 每条会话高 `34px`、`rounded-sm`、单行 `truncate`、`text-ui`。
  - 选中态采用实体抬升卡面 `bg-surface-raised text-fg font-medium shadow-card`，**不加左侧彩色竖条、不整行染彩底**；运行中会话右端展示 `6px` 青瓷松石呼吸点（`bg-accent dot-accent-halo animate-breathe`）。
  - 删除/重命名按钮仅在行悬停或焦点内淡入。
- **底部固定入口**：上方一条 `1px border-hairline`，仅呈现当前已开放的入口（现阶段为独立的 `设置`，后续功能实际交付时再追加对应入口，不放灰置的“后续版本”占位项），每项为 `16px` 线性图标 + `text-ui` 文字，行为与会话项保持一致。
- 左栏内不使用 `bg-surface-subtle`：亮色下它与 sidebar 对比仅 1.03:1，等于不可见。

## 3. 主画布对话流

- **工作列约束**：居中 `max-w-[840px] w-full mx-auto px-6`，扣除左右 `24px` 内边距后内宽 `792px`，在常规 `1280px` 窗口下保持约 84% 空间利用率，确保代码块、Diff、终端输出、步骤时间轴微分组与流内审批卡舒展清晰。轮次之间留白 `28px`，段落间距 `12px`。
- **用户消息**：
  - 右对齐，最大宽度 `78%`。
  - 容器使用 `border border-accent-border bg-accent-tint text-fg text-body rounded-lg px-4 py-2.5`，以极轻同色系微染面清晰区分用户与助手，零大阴影。
- **就绪新会话居中启动台**：桌面端模型与密钥均已就绪且当前无消息时，不把输入舱沉底留出大面积空白，而是采用黄金分割略偏下居中构图（上方留足空间确保 `ModelSwitcher` 向上弹层零裁切）：居中青瓷松石轻标志 + `开始新对话` 标题 + 当前模型/工作区就绪锚点 + 悬浮输入舱 + 3 项简洁工程起手卡片（点击仅填入草稿并聚焦输入框，不自动发送，零营销套话）。非就绪态（预览、未配服务商/密钥、加载中）维持居中引导与底部输入舱停靠。
- **助手消息**：
  - **零气泡、零边框、零机器人头像**，直接左对齐铺在 `bg-surface-canvas` 上，正文 `text-body`。
  - Markdown 标题、列表、表格、引用块遵循纸面排版：代码块使用 `bg-surface-subtle border border-hairline rounded-md font-mono text-code`，右上角放安静的复制图标按钮。
  - 辅助操作（复制、重试）放在消息末尾左侧，低对比 `text-fg-secondary`，默认轻淡、悬停清晰。
- **贴底跟随与快速回底按钮**（T-042、T-043，`useStickToBottom`）：打开或切换会话直接落到最新一轮；停在底部（距底 ≤ `32px`）时，流式正文、步骤展开与审批卡出现都自动滚到新底部。用户向上翻看历史（`scrollTop` 减小且离底超过阈值）即解除跟随，滚轮向上先暂停并在 `150ms` 内确认主画布确实上移；自己滚回底部或点击回底按钮恢复跟随，发送新消息强制回到底部。当存在对话记录且确认不在底部时，输入舱正上方居中悬浮一枚 `32×32px` 圆形按钮（不占文档流高度，外层 `bg-surface-raised shadow-composer rounded-full`，内层 `Button variant="plain"`，`16px` 线性图标）：静止态为 `ArrowDown`，运行中切换为带 `animate-breathe` 的 `ChevronsDown`，点击立即落底并恢复跟随。
- **滚动条**（T-042）：全站统一 macOS 风格细滚动条，无轨道、无箭头，圆角滑块在指针悬停滚动区域或滚动期间显出（停滚且离开后自动隐藏；静止可见 `5px`，悬停滑块 `7px` 且加深），颜色取 `--scrollbar-thumb` / `--scrollbar-thumb-hover`。

## 4. 汇总条与双模式时间轴（运行态过程叙事流 / 终态按步回溯）

Agent 执行推理、中间正文输出、文件读写与命令执行时，按生命周期区分**运行态过程叙事流**与**终态按步回溯视图**（`T-052`）：

- **运行态默认视图：过程叙事流（默认展开）**：
  - 顶部保留单行抬升汇总状态条（`min-h-8 py-1 px-2.5 flex-wrap bg-surface-raised shadow-card`，允许窄屏自然折行）：`6px` 青瓷松石呼吸点（`rounded-full bg-accent dot-accent-halo animate-breathe`）、按阶段切换的当前状态（`等待审批` → 正在执行的工具动作如 `正在运行 cargo test` → `等待模型响应` → `正在思考` → `正在生成`）、实时跳动总耗时微分组与实时累计真实上下行 Token 微分组（严禁离线估算或 `~` 前缀）。
  - **去掉“第 K 步”步头与单步指标带**，将跨步过程拍平为按时间推进的连续语义流，并在语义边界自动收缩已完成细节（均尊重用户手动展开/收起）：
    1. **叙述正文**：中间说明文本与末段流式正文直接以 `text-body text-fg` 左对齐铺在阅读列（无气泡、无边框、无缩进），充当阶段分隔且在大循环结束切入落底正文时不跳动；
    2. **思考过程**：进行中自动展开限高（`max-h-24`）自动贴底的实时预览（加密思考仅呈单行占位），思考结束（开始输出正文或调工具）自动收折为单行 `已思考 …`，点击可看全文；
    3. **只读探索簇**：连续的 `file_read` / `file_list`（无报错、无中止、无未决、被拒或已中止审批卡）自动跨步合并并吸收其间无正文已完成思考；活跃时展开明细，离场后收折为单行语义摘要（如 `已查阅 3 个文件、1 个目录`）；仅 1 项只读工具且无吸收思考时直接渲染单行工具不套组；报错、中止或带未决/被拒/已中止审批卡的只读调用必须独立露出，审批获批放行后恢复正常合并；
    4. **变更与终端里程碑**：`file_edit` / `file_write` / `terminal_exec` 与未知工具各自保留独立语义行；`file_edit` 附克制语义色 `+N`（`text-success`）与 `-M`（`text-danger`）行变更统计，展开 Diff 增删行同步采用 `bg-success-soft text-success` / `bg-danger-soft text-danger`；`terminal_exec` 运行中（非审批挂起）自动展开实时输出，退出码 0 且推进到后续块后自动收起详情仅留单行，报错时自动保持展开；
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
    - **缓存命中组**（[T-055](../specs/T-055-cache-hit-rate-ui.md)、[T-056](../specs/T-056-turn-summary-rate-and-cache.md)）：紧随 Token 组，弱灰标签 `缓存` + 深墨整数百分比（如 `缓存 47%`，非零不足 1% 显示 `<1%`），悬浮 `title` 给出精确缓存读 / 上行（及缓存写；回合级附前缀 `本轮` 与统计步数）；仅当协议真实上报缓存读时渲染，未上报绝不显示 `0%`。回合汇总条仅在终态展示本轮缓存命中率与本轮加权平均纯生成速率（按 `Σ下行 / Σ纯生成耗时` 与总耗时同组、以发丝竖线隔开），运行态保持精简不展示；展开详情 Token 段在 `缓存写` 后追加 `缓存命中`；会话级命中率以只读弱灰文本 `缓存命中 47%` 置于标题栏标题右侧、窗口三键之前，无可统计步骤时不渲染。
  - **终态默认全步展开**：终态（含多步正常完成与异常终态）展开外层时间轴时，**所有 `第 1 步..第 N 步` 默认全部展开**，方便一次扫视全流程每步结果而无需逐个点击；单步步头仍可手动收起，步内各条推理与工具的原始大段详情保持按需点击展开。若流中用户主动切换至按步视图，保持已有后继的已完成步即时收起、运行/失败/末步展开的紧凑规则。
  - 步内依次呈现：① 推理摘要行（`14px` `Lightbulb`；无推理且无工具/可见正文时为 `模型响应` 行，运行态紧邻呼吸点跳动秒表；两者展开详情区 `UsageDetail` 改为结构化响应式 `<dl>` 键值网格，以 `border-t border-hairline` 分隔模型名（整行 `break-all`）、计时段（首字 / 模型 / 整步 / 速率）与 Token 段（上行 / 下行 / 缓存读 / 缓存写 / 推理））；② 该步中间文本或中断前部分文本（收尾步不重复）；③ 语义化工具调用行（运行态紧邻呼吸点跳动秒表、下方已挂未决审批卡时暂停并去掉重复状态与呼吸点，点击展开 `bg-surface-subtle rounded-sm font-mono text-meta` 详情块，失败时仅该步骤/工具图标与报错行切 `text-danger`）；④ 归属该步的流内审批卡；⑤ 无工具行承接的异常/中止状态行。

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

- 停靠层与底距：停靠层 `sticky bottom-0 z-10 w-full` 贴着画布底边，输入舱再收进
  `mx-auto w-full max-w-[840px] px-6 pt-2 pb-4` 的工作列，距画布底部 `16px` **只由工作列 `pb-4` 提供**；
  不要在停靠层再写 `bottom-4`（会叠成 32px，并让投影与按钮定位跟着漂）。
- 容器：`bg-surface-raised rounded-lg shadow-composer px-4 pt-3 pb-2.5`。聚焦时用实色 1px 焦点环 `focus-within:ring-1 focus-within:ring-accent`（对比度 ≥ 3:1），不做外发光，不用 `ring-accent/35` 这类透明度修饰：文本框本身无边框，这个环是唯一的焦点指示。
- 输入区：无边框自适应多行文本框（`text-body`，占位符 `text-fg-tertiary`，必须带 `aria-label`），默认 1–2 行（`min-h-11`），经 `useAutoResizeTextarea` 跨平台按 `scrollHeight` 扩展至 `min(140px, 22vh)`（默认窗口约 6 行、最小 `560px` 窗口约 5 行）后内部滚动，清空后自动回缩。
- 底部工具行：顶部以 `border-t border-hairline` 分隔；左侧放模型选择轻实体胶囊（`border-hairline bg-surface-subtle`，开启思考时展示 `bg-accent-soft text-accent` 强度微标）与工作区纯选择器胶囊（已绑定时文件夹图标显 `text-accent`）；右侧单一 `32×32px` 青瓷松石实心主按钮（`rounded-full`，`bg-ink text-on-ink btn-primary-depth hover:bg-ink-hover`），空输入时禁用降透明度，生成中切为停止图标。当存在未决审批卡阻塞当前回合时，输入区占位符切为审批等待提示，停止按钮临时退为描边态（`variant="outline"`），把当前视野内唯一的实心主动作权重留给审批卡的 `仅本次允许`。
- 上方快速回底悬浮按钮（T-043）：当存在对话记录且主画布确认不在底部时，在粘性输入舱容器正上方居中悬浮（`absolute inset-x-0 bottom-full mb-1`，外层 `pointer-events-none`，不占文档流高度），复用 `bg-surface-raised shadow-composer rounded-full`，位于输入舱工具弹层（`z-20`）下方以免遮挡选择面板。
- 停靠层与正文遮挡（T-044）：输入舱是悬浮层，正文会从它下方 `16px` 底缝与工作列两侧露出半截行。停靠层（`sticky bottom-0 z-10 w-full`）整宽铺满，内部再收 `max-w-[840px] px-6` 的工作列；停靠层里 `absolute inset-x-0 -top-8 bottom-0` 铺一层 `.composer-fade`（`pointer-events-none`、`aria-hidden`）盖成画布实色并向上渐隐，正文退到输入舱之后而不是被切出半行。遮挡层必须排在工作列之前并让工作列 `relative`，否则会盖住输入舱本身。

## 7. 独立设置页、现代控件与文案减负原则

- **非必要零说明原则（T-062）**：全应用控件本身已一目了然的位置（主题、名称、路径、权限动作、默认空态、通用输入框快捷键等）严禁堆砌 `description` 解释小字或复述型页眉副标题；输入格式校验与边界约束后置到提交失败时的内联报错；界面不直出后端内部标识（如 `file_read`、`terminal_exec`）或架构词（如“三层拦截”“持久化”）。
- **独立全页设置结构**：进入设置时隐藏聊天会话侧栏，采用类 macOS System Settings 的通顶双栏全页布局：
  - 左栏（设置导航，`w-[248px]` 与聊天主侧栏等宽防切页跳动，`bg-surface-sidebar`）：顶部 `44px` 拖拽区放极简返回图标按钮（`Button size="icon-md"`）与“设置”标题（macOS 预留 `72px` 安全距）；下方放统一 `SearchField` 搜索框（左栏禁 `bg-surface-subtle`）以及垂直分类 Tab 列表（选中态使用 `bg-surface-raised shadow-card` 实体抬升卡配 `text-accent` 图标）。
  - 右栏（内容区，`bg-surface-canvas` 内嵌微圆角画布 Sheet）：顶部保留 `.surface-glass border-b border-hairline` 粘性顶栏与 Windows/Linux 窗口控制条（不与正文大标题重复书写当前分类名），主体居中 `max-w-[760px] mx-auto px-6 pt-5 pb-12`，区块间距统一 `space-y-6`；输入搜索词时跨分类即时筛选并展示可交互的匹配设置区块，无匹配时展示克制空态。
- **现代控件选型**：
  - **2–3 项小集合互斥切换**：统一复用 `src/lib/ui/segmented-control.tsx` 的 `SegmentedControl`（`role="radiogroup"` + `role="radio"`、键盘左右/Home/End 导航、`bg-control-track control-track-inset` 微内凹槽 + `bg-control-active control-thumb-raised` 轻微立体抬升滑块），替代呆板的 2–3 项下拉框（如默认工具权限、自定义规则动作/风险/范围）；默认 `md` 档高 `32px`（`h-8`，`text-ui`），与 `TextField`、`Select`、`Button size="md"` 同高同字号。
  - **二元开关（Switch 原语）**：统一复用 `src/lib/ui/switch.tsx` 的 `Switch`（不收 `className`，`h-5.5 w-10` 轨道，关闭态 `bg-control-track control-track-inset`、开启态 `bg-accent`，圆点始终使用洁净亮白 `bg-control-knob control-thumb-raised`），替代各处手写 `role="switch"`。
  - **搜索输入（SearchField 原语）**：统一复用 `src/lib/ui/search-field.tsx` 的 `SearchField`（`size="md"` `h-8 text-ui` 用于侧栏设置搜索，`size="sm"` `h-7 text-meta` 用于卡片与弹窗内模型筛选，内置图标、Escape 清空与清空按钮）。
  - **主题外观**：使用 3 枚等宽微型桌面窗口预览卡（`浅色` / `深色` / `跟随系统`），通过 `src/styles.css` 局部作用域 `[data-theme-preview="light"|"dark"]` 精确复用全局 Token 渲染，零硬编码色值。
  - **多选项下拉（自定义 Select 原语）**：全站禁止使用浏览器原生 `<select>`，统一复用 `src/lib/ui/select.tsx` 的受控 `Select`（`role="combobox"` + Portal `role="listbox"`、`shadow-popover`、键盘导航与 `bg-fill-selected` 选中态）。
  - **单行文本输入（TextField 原语）**：设置行与对话框表单的文本输入统一复用 `src/lib/ui/text-field.tsx` 的 `TextField`（`h-8 rounded-sm border-border-strong bg-surface-canvas`，等宽标识加 `mono`），输入框 + 按钮的组合包进 `FieldCluster`；`SettingsRow` 控件槽里禁止原生 `<input>` / `<textarea>`。带图标与清空按钮的搜索框走 `SearchField`，不进宽度阶梯。
  - **按钮尺寸档位（Button 原语）**：`Button` 的 `outline` 变体采用 `bg-surface-raised` 实底以在浅灰分组内保持明确可点击感；设置域统一使用 `size` 档位（`xs` 24px / `sm` 28px / `md` 32px / `icon-xs` 20px / `icon-sm` 24px / `icon-md` 28px，图标按钮统一 `rounded-xs`）。
  - **行内控件宽度与高度**：设置行右侧控件按 `src/lib/ui/control-width.ts` 的三档取宽，`TextField` / `Select` 不收 `className`，调用点不得手写宽度：
    - `field`（`w-60 max-w-full`，240px）：文本输入、`Select` 与“输入框 + 按钮”组合（`FieldCluster` 整体 240px，内部输入框用 `fill`）的统一宽度，同组控件等宽、同高（32px）且右缘对齐，`Select` 不按选中文字缩窄。
    - `compact`（`w-24`）：仅限与开关或按钮同排的短数字（如单轮步数上限）。
    - Switch、`SegmentedControl`（默认 32px 高）、纯文字值保持自身宽度。
    - 机械防线：`design-guard` 拦截控件槽内的原生文本输入与全站原生 `<select>`；E2E `assertSettingsControlWidths`（`e2e/layout-invariants.ts`）断言同一作用域内 field 档控件均为 240px、行内 `field` 控件与 `SegmentedControl` 同高 32px 且右缘对齐、行内文本输入与下拉框都挂了宽度档位。
  - **即时保存优先**：设置项变更（外观、工具权限、规则、禁止访问路径等）优先采用自动即时保存（带并发串行化与失败回滚报错），去掉底部常驻大按钮的心智负担，且不在分组标题右侧常驻多余的“已保存”小字，仅在失败时内联报错并回滚。
  - **短模式集合**：禁用路径等短等宽模式列表采用流式 Tag 胶囊组（`flex flex-wrap gap-1.5`，单项 `bg-surface-raised border-hairline rounded-xs`），替代占满整宽的沉重竖表。
- **模型广场（T-063）**：已添加服务商在 `760px` 设置列内采用 `grid-cols-1 md:grid-cols-2` 紧凑双列网格，每个服务商为单层抬升卡片（`rounded-md bg-surface-raised shadow-card`，严禁卡片套卡片、不在卡片内展开模型列表），头部展示内凹图标托盘（`ProviderIconTile`，`bg-surface-subtle border-hairline` 配 `20px` 厂商 logo）、名称与精简摘要（「使用中」徽章采用 `bg-accent-soft text-accent`，缺密钥显示琥珀 `未配密钥`，自定义网关展示主机地址）及行内刷新/编辑/删除按钮；下方设独立的「模型测试」区块（抬升卡片容器 + `bg-surface-subtle` 顶部筛选搜索区 + `max-h-[300px] overflow-y-auto` 的 `bg-surface-raised` 模型列表），支持多选并发测试与单模型即测，连通通过态采用 `text-success`，失败时右侧仅留中性 `重试` 按钮，错误原因仅在行下单处展示；底部「快速添加」采用紧凑单行抬升按钮直接承载 `18px` 图标与 `text-ui font-medium` 名称，空态采用双列水平卡避免长预设名截断。
- **模态对话框原语（Dialog）**：设置中的多字段复合表单及不可逆危险删除确认统一复用 `src/lib/ui/dialog.tsx`（`bg-surface-scrim` 遮罩、`bg-surface-raised` 抬升面板、`rounded-lg`、`shadow-popover`、固定顶底栏与可滚动主体、`Tab` 焦点陷阱与关闭回焦）；层级 `z-40` 低于 `Select`（`z-50`）并在冒泡阶段响应 `Escape`；高危删除确认默认焦点落在安全的「取消」按钮，主危险动作使用 `Button variant="destructive"`。
- **分组与行原语**：每个分组为标题行（标题 `text-meta font-medium text-fg-secondary` 居左，与 `13px` 行标签拉开明确层级；可选 `action` 操作插槽居右，不把“新增/恢复”伪装成独立数据行）+ 分组列表容器（`bg-surface-raised shadow-card rounded-md`，内部行间以 `1px border-hairline` 分隔，首行上方与末行下方不画横线）。
- 原语为 `src/lib/ui/settings-group.tsx` 的 `SettingsGroup` / `SettingsRow`，不收 `className`；`SettingsRow` 支持可选左侧 `icon` 线性图标，控件经 `control` 渲染函数拿到属性并直接展开：表单控件（默认 `kind="field"`）由 label 关联；按钮行用 `kind="action"`，保留自身文字作名称，行标签与说明一起进 `aria-describedby`。标签与说明带 `break-words`，防插件传入的长串盖住控件。
- 每行标签（及确有必要时的精简说明）居左，控件（Switch、SegmentedControl、Select、输入框、图标/按钮）居右对齐。用户 TS 插件的声明式 Schema 严格复用同一分组行组件，禁止注入自定义样式。

## 8. 图标与空白/错误态

- **图标规范**：常规交互图标统一使用 `lucide-react`，默认 `strokeWidth={1.6}`；导航/按钮 `16px`，时间轴与元信息 `14px`，微分组内联图标 `12px`，空状态唯一主图标 `24px text-fg-tertiary`。内置 AI 服务商品牌标识统一收口在 `src/lib/ui/provider-icon.tsx`。
- **品牌彩色只用于厂商标识**：内置服务商使用主流 AI 厂商官方 logo，由 `unplugin-icons` 在构建期通过 `ExternalPackageIconLoader` 从本地 `@proj-airi/lobe-icons`（`@lobehub/icons` 的 Iconify JSON 集，全部归一化至 `24×24` 视口）按需内联为 React 组件（`~icons/lobe-icons/<图标>`），运行时不联网，不用 `@iconify/react`。对应关系：Anthropic `lobe-icons:claude-color`（官方橙色 `#D97757`）、OpenAI `lobe-icons:openai`、DeepSeek `lobe-icons:deepseek-color`、OpenRouter `lobe-icons:openrouter`、Moonshot `lobe-icons:moonshot`、智谱 `lobe-icons:chatglm-color`、DashScope `lobe-icons:qwen-color`；自定义网关没有品牌，用 lucide `Server`。含 `<defs>` 渐变的图标在编译期自动注入 `React.useId()` 作用域化 id，避免多实例同页渲染或隐藏容器冲突。品牌色只出现在 logo 图形内部，不外溢为按钮、徽章、背景或文字色，其余界面保持中性灰阶。`~icons` 只允许在 `provider-icon.tsx` 引入，由 `design-guard` 拦截其他位置（见 [anti-patterns.md](anti-patterns.md) 第 1 节）。
- **暗色可读性**：单色标识（OpenAI、OpenRouter、Moonshot）直接采用 `fill="currentColor"`，随容器语义前景色（`text-fg` / `text-fg-secondary`）在亮/暗与强制主题下自动切换，无需渲染双份 SVG；彩色标识（Anthropic、DeepSeek、智谱、DashScope）自带高对比品牌色，亮暗画布均清晰可辨。
- **空状态**：居中 1 个 `24px` 线性图标 + 1 句事实标题（`text-heading`）+ 仅在需要下一步引导时配 1 句精简事实说明（`text-ui text-fg-secondary`）与最多 1 个主动作按钮（常规可直接使用的新对话空态不堆砌多余说明），不放营销口号、插画或彩色渐变卡片。
- **错误提示**：内联显示在触发位置附近（`bg-danger-soft text-danger rounded-sm px-3 py-2 text-ui`），写明具体错误原因与可执行的下一步操作；同一错误只在一处呈现（对话步内失败由时间轴异常行/报错工具行唯一承接，不再在输入舱上方重复横幅；模型测试失败仅在模型行下展示原因；弹窗表单校验统一收口到底栏报错条）。
