---
status: active
updated: 2026-12-06
---

# 执行计划：M1 日常主力使用的极简多模型桌面助手

## 目标与完成标准
范围以 [vision](../../product/vision.md) 里程碑表 M1 一行为准。采用纵向切片先行：先打通“能对话”，再横向扩展持久化、可观测、工具与审批、设置、上下文预算。

完成标准：
- 三个模型协议（Anthropic Messages、OpenAI Responses、OpenAI Chat Completions）都只是 agent-core 协议无关 IR 的适配器，内核循环只认 IR；
- 会话与 Trace 落盘到单文件 SQLite，重启后可恢复；
- 文件沙箱与受控终端工具经审批策略（allow / ask / deny）执行，ask 时流内展开审批卡，确认后循环恢复；
- 双栏无边框 UI，调用过程以汇总胶囊原位展开为步骤时间轴；
- API 密钥只在系统钥匙串，不进前端持久化、日志与 Trace；
- 每个任务的验收命令全绿，Windows 与 macOS 手动冒烟通过，Linux 编译与单测通过。

## 任务拆分
`T-008`～`T-021` 与 `T-026` 均已完成并合入 `main`（含“能对话”切片与第四批“持久化与可观测”切片及配套收尾，详见 [任务表](../../specs/README.md)）；原预留给文件沙箱工具的 `T-021` 编号已用于 SQLite Schema 单版本直建，文件沙箱工具重编为 `T-027`。第五批“工具与审批闭环”（`T-027`、`T-022`、`T-023`）已按 [ADR-0012](../../architecture/adr/0012-builtin-tools-session-workspace-and-in-stream-approval.md) 完成；`T-024` 已按 [ADR-0013](../../architecture/adr/0013-multi-profile-providers-and-persistent-policy.md) 完成；`T-025`（[spec](../../specs/T-025-context-budget.md)）已沿用 [ADR-0007](../../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md) 既定 `Context` SPI 完成实现与运行时接入。第六批 `T-031`～`T-034`（Markdown 渲染、工具调用展示、终端输出流式显示）已完成并归档至 [M1 归档索引](../../specs/archive-M1.md)。2026-12-06 补立第七批 `T-035`～`T-036`（[ADR-0017](../../architecture/adr/0017-step-aggregated-turn-timeline.md)）、第八批 `T-037`～`T-038`（[ADR-0018](../../architecture/adr/0018-step-model-timing-and-directional-tokens.md)）与第九批 `T-039`～`T-040`（实时模型进度流事件与全链路动态计时/双行结构化指标 UI，[ADR-0019](../../architecture/adr/0019-live-model-progress-and-structured-step-metrics-ui.md)），排在双平台冒烟之前。

| 任务 | 一句话范围 | 依赖 | 风险 | 状态 |
|---|---|---|---|---|
| T-008 | agent-core 协议无关 IR 与插件 SPI：消息/内容块/工具定义/停止原因/用量/流式增量事件，`ModelProvider` / `Tool` / `Storage` / `Context` / `Hook` / `CredentialStore` trait 与错误类型 | - | medium | done |
| T-009 | 可中断 ReAct 循环：mock provider 与 mock tool 驱动，覆盖多轮工具调用、取消、审批挂起与恢复、生命周期事件顺序 | T-008 | medium | done |
| T-010 | 首个协议适配 crate：Anthropic Messages（流式 SSE，本地 mock server 测试，含真实形状 fixture 往返） | T-008 | medium | done |
| T-011 | 系统钥匙串凭据存取：src-tauri 实现 agent-core 声明的凭据 trait，密钥不出 Rust 侧 | T-008 | high | done |
| T-012 | Tauri 桥接与最小运行时组装：`get_runtime_status`/`save_connection_config`/`send_message`/`cancel_run` 与 `Channel` 事件流、`InMemoryStorage` 历史权威源、跨平台窗口构建与 capability 最小授权 | T-009、T-010、T-011 | high | done |
| T-013 | 最小双栏对话工作台 UI：macOS Overlay 交通灯 / Windows 自绘顶栏、亮/暗手动与跟随系统切换、左栏新建会话与底部占位/最小设置、右栏纯文本分段流式对话与停止按钮（**完成即达成“能对话”里程碑**） | T-012 | medium | done |
| T-014 | OpenAI Chat Completions 适配 crate（tool_calls / role=tool、流式 tool_calls 按 index 拼接、无推理块时的降级） | T-010 | medium | done |
| T-015 | OpenAI Responses 适配 crate（function_call / function_call_output、reasoning item 与 encrypted_content 回传、previous_response_id 可选） | T-010 | medium | done |
| T-016 | SQLite 会话与 Trace 存储插件（原 T-016 + T-017 合并）：实现 `Storage`，单文件 SQLite 持久化会话列表、消息（IR）与结构化 Trace（每步耗时、Token 用量、工具入参出参及密钥脱敏）与迁移 | T-009 | high | done |
| T-017 | （已合并至 T-016，保留编号避免下游重排） | - | - | merged |
| T-018 | 左栏会话持久化、列表与切换：`Storage` 新增重命名/级联删除、`SqliteStorage` 接入 `app_data_dir`、新增 `list_sessions`/`get_session_detail`/`rename_session`/`delete_session`、左栏时间分组与行内管理、后台多会话流隔离 | T-013、T-016 | high | done |
| T-019 | 汇总胶囊与步骤时间轴（含 Trace 全链路）：`agent-core` 单步/工具计时与多路径 Trace 落盘、`storage-sqlite` Schema v2 与 `turn_seq` 归属、`ChatStreamEvent` 工具扩展、`Collapse` 原语与 `StepTimeline`（[spec](../../specs/T-019-trace-timeline-and-persistence.md)） | T-013、T-016、T-018 | high | done |
| T-020 | 审批策略引擎：allow / ask / deny 规则、工作区边界判定，挂接 T-009 的审批挂起点 | T-009 | high | done |
| T-021 | SQLite Schema 单版本直建，删除 v1→v2 迁移（原预留的文件沙箱工具改由 T-027 承接，[spec](../../specs/T-021-sqlite-schema-single-version.md)） | T-019 | low | done |
| T-022 | 受控终端工具（`crates/tool-terminal/`）：`terminal_exec`、超时/取消整棵进程树清理、敏感环境过滤、64 KiB 截断与高危命令纵深防御（[spec](../../specs/T-022-tool-controlled-terminal.md)） | T-020 | high | done |
| T-023 | 流内审批卡 UI、恢复执行 IPC、按会话工作区绑定与运行时闭环组装：Schema v3、10 方法 `Storage`、`ApprovalBroker::*_for`、`SessionApprovalStore`/Hook、11 命令 + `dialog:allow-open`、`tool-fs`/`tool-terminal` 装配（[spec](../../specs/T-023-in-stream-approval-and-workspace-binding.md)） | T-012、T-013、T-019、T-020、T-022、T-027 | high | done |
| T-024 | 设置页 UI、三协议多配置切换、`/v1/models` 同步与持久化安全策略：多 Profile 钥匙串隔离、`ModelSwitcher` 浮层、`policy.json` 五工具默认动作/自定义规则/禁用路径（[spec](../../specs/T-024-settings-multi-profile-and-policy.md)） | T-011、T-014、T-015、T-023 | high | done |
| T-025 | 基础上下文预算插件（`crates/context-budget/`）：模型窗口解析、小窗口感知预算公式、离线确定性 Token 估算、保配对两级裁剪/兜底并接入 `src-tauri` 运行时组装（[spec](../../specs/T-025-context-budget.md)） | T-009、T-012 | medium | done |
| T-026 | Trace 工具调用显式 `cancelled` 状态：`TraceToolRecord.status`、`ToolCallStatusDto::Cancelled` 与前端按状态渲染，删除 `isAbortedTool` 启发式（[spec](../../specs/T-026-tool-call-cancelled-status.md)） | T-019 | high | done |
| T-027 | 文件沙箱工具（`crates/tool-fs/`，原预留 T-021）：`file_read`/`file_write`/`file_edit`/`file_list`、工作区边界与禁用模式纵深复核、二进制拦截与输出截断（[spec](../../specs/T-027-tool-file-sandbox.md)） | T-020 | high | done |
| T-030 | 按模型推理强度与可配置执行步数：IR `ReasoningEffort` 七值并集与按协议可选档位、Anthropic 改 `output_config.effort`、`max_steps` 默认不设上限、`connection.json` 按模型档位/2 条新 IPC 与输入舱/设置页入口（[spec](../../specs/T-030-reasoning-effort-and-step-limit.md)） | T-024、T-025 | high | done |
| T-031 | 助手消息 Markdown 渲染与外链安全打开：`react-markdown` + `remark-gfm` 映射语义 Token、代码块复制、禁原始 HTML 与远程图片、`opener:allow-open-url` 仅 http(s) 与主窗口导航拦截（[spec](../../specs/T-031-assistant-markdown-rendering.md)） | T-019、T-023 | high | done |
| T-032 | 内置工具调用的语义化展示：按工具名的展示注册表（中文动作与精简目标、`file_edit` 按行差异、`terminal_exec` 命令/输出/退出码），未知工具保持通用兜底（[spec](../../specs/T-032-tool-call-presentation.md)） | T-019、T-022、T-027 | medium | done |
| T-033 | 工具增量输出（内核与工具）：`Tool::execute` 增 `ToolProgress`、`AgentEvent::ToolOutputDelta`、内核合并与 256 KiB 排队上限、`tool-terminal` 边读边推（[spec](../../specs/T-033-streaming-tool-output-core.md)，[ADR-0015](../../architecture/adr/0015-streaming-tool-output-channel.md)） | T-022、T-023 | high | done |
| T-034 | 工具增量输出（宿主与前端）：`ChatStreamEvent::ToolOutputDelta`、宿主行缓冲逐行脱敏与 PEM 抑制、黄金夹具、前端按帧批量合并与 64 KiB 尾部实时显示（[spec](../../specs/T-034-streaming-tool-output-ui.md)） | T-032、T-033 | high | done |
| T-035 | 按步聚合的步骤正文 DTO 与历史投影契约：`TraceStepDto` 增 `text`、`session_projection` 按步提取与 `fallback_step` 尾步补全、统一脱敏边界与双端黄金夹具（[spec](../../specs/T-035-step-text-projection-and-dto.md)，[ADR-0017](../../architecture/adr/0017-step-aggregated-turn-timeline.md)） | - | high | done |
| T-036 | 前端按步聚合时间轴、流内审批归位与流式同构：`text_delta` 按 `(stepIndex, blockIndex)` 归并、流中展开/完成自动收折/异常保持展开、轻量步头与审批卡 `(runId, stepIndex)` 归步穿透（[spec](../../specs/T-036-step-aggregated-timeline-ui.md)，[ADR-0017](../../architecture/adr/0017-step-aggregated-turn-timeline.md)） | T-035 | high | done |
| T-037 | 单步模型名、首字/模型计时、Schema v4 与流事件/DTO 契约：`agent-core` `first_token_ms`/`model_duration_ms` 与 `StepStarted.model`、`storage-sqlite` Schema v4、`ModelFinished` 脱敏投影、双端黄金夹具与最小 TS 接入（[spec](../../specs/T-037-step-model-timing-metrics-contract.md)，[ADR-0018](../../architecture/adr/0018-step-model-timing-and-directional-tokens.md)） | - | high | done |
| T-038 | 单步模型、首字/速率与上下行 Token 展示 UI：固定千分位 `↑上行 ↓下行` 汇总条与步头分栏、TTFT 与 `tok/s` 计算/回落、`fallback_step` 指标补齐、详情区扩展与双模式截图核验（[spec](../../specs/T-038-step-metrics-and-directional-tokens-ui.md)，[ADR-0018](../../architecture/adr/0018-step-model-timing-and-directional-tokens.md)） | T-037 | medium | done |
| T-039 | 实时模型进度流事件契约与双端最小接入：零改动 `agent-core`/SQLite v4，新增 `PartialUsageDto`/`model_progress`、过滤 `MessageStart` 占位 `output_tokens`、末位 `Hook::before_model` + `LiveModelProgressTracker` 首字触发、双端黄金夹具与视图层暂停/合并接入（[spec](../../specs/T-039-live-model-progress-ipc.md)，[ADR-0019](../../architecture/adr/0019-live-model-progress-and-structured-step-metrics-ui.md)） | - | high | done |
| T-040 | 全链路动态计时、审批暂停与结构化步头指标 UI：`useLiveClock`、审批挂起统一暂停与中性 `等待审批`、双行结构化步头与左对齐指标微分组（流首无虚构 `↓0`）、`<dl>` 详情网格与亮/暗三视口截图核验（[spec](../../specs/T-040-live-timers-and-structured-step-ui.md)，[ADR-0019](../../architecture/adr/0019-live-model-progress-and-structured-step-metrics-ui.md)） | T-039 | medium | done |
| T-041 | 指标带 Token 平滑与缩写、流中逐步收起：千级起 k/M 缩写与速率缩写（`title` 精确值）、流中 Token 缓出逐帧过渡、每步完成即收起（[spec](../../specs/T-041-smooth-compact-step-metrics.md)） | T-040 | medium | done |
| T-042 | macOS 风格细滚动条与对话贴底跟随：全局细滑块悬停显出、停在底部时自动跟随新内容、上翻解除、发送回底（[spec](../../specs/T-042-mac-scrollbar-and-auto-follow.md)） | - | medium | done |
| T-043 | 对话流快速回到底部悬浮按钮：不在底部时在输入舱上方居中显示圆形悬浮按钮，静止态单向下箭头、运行中切双向下箭头配柔和呼吸，点击落底并恢复跟随（[spec](../../specs/T-043-scroll-to-bottom-button.md)） | T-042 | medium | doing |

关键路径：Windows 与 macOS 双平台手动冒烟与计划归档。

## 风险
- IR 设计失误会在三个适配器与存储层同时返工：T-008 先过 ADR-0007 的三协议对照表，T-010 用真实形状 fixture 回验，T-014/T-015 发现缺口时先改 ADR 再改 IR。
- 推理内容的不透明载荷（Anthropic `signature` / `redacted_thinking.data`、Responses `encrypted_content`）跨协议不可互用，切换模型时必须丢弃或降级，规则写进 ADR-0007。
- SQLite 落盘 IR 后改 IR 字段即数据迁移，T-016 前 IR 应基本冻结。
- 钥匙串在 Windows / macOS / Linux 行为不一致，T-011 需三平台验证路径。
- 流式 HTTP 依赖（HTTP 客户端、SSE 解析）只进适配器 crate，不进 agent-core。

## 决策日志
- 2026-12-01：采用纵向切片先行，由人类确定。
- 2026-12-01：首个协议选 Anthropic Messages，因为：它的内容块模型（text / image / tool_use / tool_result / thinking + signature / redacted_thinking）覆盖 IR 中最多的块种类，tool_result 可携带图片，用量含缓存读与缓存写两项，流式事件按块 index 显式开闭，能最早暴露 IR 的缺口。Chat Completions 字段最少，放第二个验证降级规则；Responses 的 item 模型与服务端状态最特殊，放第三个。
- 2026-12-01：三协议线格式的映射往返测试放在各适配器任务（T-010 / T-014 / T-015）而不是 T-008：agent-core 不得知道任何线格式，在内核测试里写映射等于把适配器代码放错层。T-008 用“能力清单”测试证明 IR 能构造出 ADR-0007 对照表的每一行。
- 2026-12-01：协议字段已对照官方文档核对（2026-12-01），记录在 [ADR-0007](../../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md)。
- 2026-12-01：将强耦合的 T-016（SQLite 会话存储）与 T-017（Trace 落盘）合并为 T-016 单个任务交付，共享同一 `Storage` trait 与单文件 SQLite Schema；保留原任务编号，T-019 改为依赖 T-016。
- 2026-12-01：新增 [ADR-0008](../../architecture/adr/0008-sqlite-storage-schema-and-trace-redaction.md)（冻结单文件 SQLite Schema、迁移与 Trace 脱敏契约）与 [ADR-0009](../../architecture/adr/0009-approval-policy-and-workspace-boundary.md)（冻结审批策略优先级与路径边界防御契约）；确认 `agent-core` 既有 IR 与 SPI 完全覆盖第二批 5 个任务，并行实施均不修改 `crates/agent-core/` 与根 `Cargo.toml`。
- 2026-12-02：新增 [ADR-0010](../../architecture/adr/0010-tauri-ipc-streaming-and-window-shell.md)（`T-012`/`T-013` 流式 Channel、钥匙串边界与跨平台无边框窗口）与 [ADR-0011](../../architecture/adr/0011-sqlite-persistence-and-trace-timeline-contract.md)（`T-018`/`T-019` SQLite 持久化、Trace 计时与步骤时间轴）。
- 2026-12-03：新增 [ADR-0012](../../architecture/adr/0012-builtin-tools-session-workspace-and-in-stream-approval.md)（`T-027`/`T-022`/`T-023` 内置文件沙箱、受控终端、Schema v3、工作区绑定与流内审批闭环）与 [ADR-0013](../../architecture/adr/0013-multi-profile-providers-and-persistent-policy.md)（`T-024` 多 Profile 隔离钥匙串、`/v1/models` 有界同步、16 项 IPC 命令、`policy.json` 防绕过持久化与 `ModelSwitcher`）。
- 2026-12-03：定稿 `T-025`（[spec](../../specs/T-025-context-budget.md)，纯离线 `crates/context-budget/` 沿用 ADR-0007 `Context` SPI）。
- 2026-12-03：新增 [ADR-0014](../../architecture/adr/0014-reasoning-effort-and-unbounded-steps.md)（`accepted`）：Anthropic 改用 `output_config.effort` 与 `thinking: {type: "adaptive"}`，IR 扩为七值并集与按协议可选档位、按“配置 × 模型”保存、步数默认不设上限并在设置页配置，Anthropic 支持可选 `maxOutputTokens` 并与 `context-budget` 联动。
- 2026-12-04：人类决定把三项工作纳入 M1，并排在双平台手动冒烟之前：助手 Markdown 渲染、工具调用语义化展示、终端输出流式显示。理由：
  - 冒烟的目的是验证“日常主力使用”。现状下，助手正文只按空行分段（`ChatWorkspace.tsx:56`），时间轴直接显示 `terminal_exec` 这类内部工具名和 JSON，终端命令执行完才有输出。这三点会直接影响冒烟结论。
  - 流式输出要改 Tool SPI，必须在 M2 `@zach-agent/plugin-sdk` 把 Tool 接口开放给 TS 插件之前完成。
- 2026-12-04：规划时把终端流式输出拆成 `T-033`（内核与工具）和 `T-034`（宿主与前端）。原因：`Tool::execute` 签名迁移涉及 17 处实现、约 70 处调用，单个 PR 会远超 400 行。拆分后只有 `T-034` 依赖 `T-032` 的终端输出区，`T-033` 可以与 `T-031`、`T-032` 并行。契约写入 [ADR-0015](../../architecture/adr/0015-streaming-tool-output-channel.md)（`proposed`，演进 ADR-0007、ADR-0011、ADR-0012）。增量不落盘、宿主按行缓冲后再脱敏。`T-031` 因新增 opener IPC 权限，风险定为 high。
- 2026-12-04：人类确认 4 任务拆分、`T-031` 风险 high，以及 `T-031`～`T-034` 各 spec“待澄清”的全部推荐默认值。
- 2026-12-06：人类拍板在 M1 双平台冒烟前补立“Turn 消息时间线按每一步（Step）聚合展示（方案 B）”，零改动 `agent-core` 与 SQLite Schema。规划拆分为高风险纵切 `T-035`（`TraceStepDto.text` 与历史投影、黄金夹具）→ `T-036`（前端按步聚合时间轴、流式默认展开/完成收折/异常留存、单步轻量步头与审批卡 `(runId, stepIndex)` 归步穿透），冻结契约至 [ADR-0017](../../architecture/adr/0017-step-aggregated-turn-timeline.md)（`proposed`）并演进 [patterns.md](../../design/patterns.md) 第 4–5 节。
- 2026-12-06：人类拍板补立第八批 `T-037`～`T-038` 并确认全部取舍：每步实时/历史展示当前模型、TTFT 与 `tok/s`，外层汇总条与步头统一采用固定英文千分位 `↑上行 ↓下行`；首个正式版本前不做数据迁移与兼容层，SQLite Schema 直升 `v4`；新增脱敏 `ModelFinished` 流事件使长工具/审批前即可见模型指标。契约写入 [ADR-0018](../../architecture/adr/0018-step-model-timing-and-directional-tokens.md)（`proposed`）并同步演进 [patterns.md](../../design/patterns.md) 第 4 节。
- 2026-12-06：人类拍板补立第九批 `T-039`～`T-040` 并确认全部 4 项取舍：仅显示模型真实返回 Token（Anthropic `message_start` 即显真实上行及缓存并过滤占位 `output_tokens`，禁估算与 `↓0` 虚构）；全链路实时动态计时并在存在 `pending`/`submitting` 审批卡时统一暂停并显示中性 `等待审批`（与后端 `StepTrace::exclude_wait` 一致）；步头采用双行结构化布局保障长模型名不被挤压且各步指标纵向对齐；次行与汇总条采用灰阶微分组、`UsageDetail` 改为 `<dl>` 键值网格，零改动 `agent-core` 与 SQLite v4。契约写入 [ADR-0019](../../architecture/adr/0019-live-model-progress-and-structured-step-metrics-ui.md)（`proposed`）并更新 [patterns.md](../../design/patterns.md) 第 4 节。

## 进展
- 2026-12-01：计划建立（完成后移至 `docs/exec-plans/completed/` 并置 `status: done`）；`T-008`～`T-011` 完成（`agent-core` IR/SPI 与可中断 ReAct 循环、`provider-anthropic` 流式适配、`src-tauri` `KeychainCredentialStore`），[ADR-0007](../../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md) 转为 `accepted`。
- 2026-12-02：第二批完成：`T-014`（`provider-openai-chat`）、`T-015`（`provider-openai-responses`）、`T-016`（`storage-sqlite` 单文件持久化与脱敏，[ADR-0008](../../architecture/adr/0008-sqlite-storage-schema-and-trace-redaction.md) `accepted`）、`T-020`（`approval-policy` 策略引擎与路径/命令防御，[ADR-0009](../../architecture/adr/0009-approval-policy-and-workspace-boundary.md) `accepted`）。
- 2026-12-02：第三批“能对话”切片完成：`T-012`（`src-tauri` 对话桥接、5 命令最小 ACL、跨平台无边框窗口）与 `T-013`（双栏工作台 UI、流式对话、主题与最小设置），[ADR-0010](../../architecture/adr/0010-tauri-ipc-streaming-and-window-shell.md) 转为 `accepted`。
- 2026-12-02：`T-018` 完成：`Storage` 扩至 9 方法，`src-tauri` 接入 `zach-agent.sqlite` 与 4 个会话管理命令，前端落地 `SessionList` 与多会话后台流隔离。
- 2026-12-03：`T-019` 完成：`agent-core` 单步/工具计时与三路径 Trace 落盘、`storage-sqlite` Schema v2、`src-tauri` 流事件与历史投影对齐、前端 `Collapse` 与 `StepTimeline`，[ADR-0011](../../architecture/adr/0011-sqlite-persistence-and-trace-timeline-contract.md) 转为 `accepted`。
- 2026-12-03：`T-021` 完成：按“发布前不做兼容”删除 `storage-sqlite` v1 DDL 与 v1→v2 迁移改为 Schema v2 单版本直建，同步修订 ADR-0008 与 ADR-0011。
- 2026-12-03：`T-026` 完成：修订 ADR-0011 并全链路新增工具调用显式 `cancelled` 状态（`TraceToolStatus` / `ToolCallStatusDto::Cancelled`），前端删除 `isAbortedTool` 启发式。
- 2026-12-03：第五批完成：`T-027`（`tool-fs` 文件沙箱）、`T-022`（`tool-terminal` 受控终端）与 `T-023`（`agent-core` `workspace_root`/复合键 `ApprovalBroker`/全工作区 lints 门禁、SQLite Schema v3、`src-tauri` 11 命令 + `dialog:allow-open`/TOCTOU 槽位/内存始终允许复检及前端流内审批卡与工作区绑定），[ADR-0012](../../architecture/adr/0012-builtin-tools-session-workspace-and-in-stream-approval.md) 转为 `accepted`。
- 2026-12-03：`T-024` 完成：三协议 crate 落地 `/v1/models` 有界同步与归一化；`src-tauri` 落地多 Profile 隔离钥匙串、三协议单次快照路由、16 项最小授权 IPC 命令与 `policy.json` 持久化安全策略（含跨工具 `Allow` 防绕过校验）；前端落地 `SettingsView` 多配置/安全策略分组与输入舱 `ModelSwitcher` 浮层，[ADR-0013](../../architecture/adr/0013-multi-profile-providers-and-persistent-policy.md) 转为 `accepted`。
- 2026-12-03：`T-025` 完成：新增纯离线 `crates/context-budget/` 实现 `Context` 并接入 `src-tauri` `ChatRuntime`，通过 `AgentRuntime` 多步、三协议编码往返及 `SqliteStorage` 全量保留验证。
- 2026-12-03：`T-030` 完成：`agent-core` 升级 `ReasoningEffort` 七值并集与 `Option<NonZeroU32>` 默认不设上限步数、`provider-anthropic` 切换至 `thinking: {type: "adaptive"}` + `output_config.effort` 与档位默认 `max_tokens`、`context-budget` 增补 `effective_output_tokens` 并按 `ContextInput.max_output_tokens` 对齐输出预留、`src-tauri` 扩展按模型 `reasoningEfforts`/`maxSteps`/`maxOutputTokens` 与 18 项最小授权命令、前端落地 `ModelSwitcher` 内联单选组与设置页步数/输出上限配置，[ADR-0014](../../architecture/adr/0014-reasoning-effort-and-unbounded-steps.md) 转为 `accepted`。
- 2026-12-04～2026-12-05：第六批 `T-031`～`T-034` 全部完成并归档至 [M1 归档索引](../../specs/archive-M1.md)：落地助手 Markdown 渲染与 `opener:allow-open-url` 安全外链、内置工具语义化展示与按行灰阶差异、`Tool::execute` 四参数 `ToolProgress` 与 `terminal_exec` 边读边推、`ChatStreamEvent::ToolOutputDelta` 行级脱敏（含裸 PEM 抑制）与按帧批量合并，`ADR-0015` 转为 `accepted`。
- 2026-12-06：完成按步聚合 Turn 时间轴方案 B 规划与实现：`T-035` 落地 `TraceStepDto.text` 历史投影与双端黄金夹具，`T-036` 落地前端按步聚合时间轴、流式按块归并、两级折叠生命周期、`mergeDetailWithTerminal` 去重补全与审批卡 `(runId, stepIndex)` 归步穿透，通过亮/暗双模式截图验收，[ADR-0017](../../architecture/adr/0017-step-aggregated-turn-timeline.md) 转为 `accepted`。
- 2026-12-06：完成第八批单步模型、计时与上下行 Token 规划与实现：`T-037` 落地内核 `first_token_ms`/`model_duration_ms` 与 `StepStarted.model`、SQLite Schema v4、`ModelFinished` 脱敏投影与双端黄金夹具，`T-038` 落地固定千分位 `↑上行 ↓下行`、TTFT 与 `tok/s` 速率计算、步头左右分栏截断保护、详情区细分与 `fallback_step` 指标及用量同步，通过亮/暗双模式截图核验，[ADR-0018](../../architecture/adr/0018-step-model-timing-and-directional-tokens.md) 转为 `accepted`。
- 2026-12-06：完成第九批实时模型进度与全链路动态计时、双行结构化步头指标 UI：`T-039` 在零改动 `agent-core` 与 SQLite v4 前提下落地 `PartialUsageDto` / `model_progress`、`LiveModelProgressHook` 首字触发、双端黄金夹具与前端审批暂停/恢复计时；`T-040` 落地 `useLiveClock`、全链路实时秒表与中性 `等待审批` 停表、双行结构化步头与左对齐极简微分组（流首无虚构 `↓0`）及 `<dl>` 详情网格，通过亮/暗双模式与 `680×800`/`920×800`/`1280×800` 三档视口截图核验，[ADR-0019](../../architecture/adr/0019-live-model-progress-and-structured-step-metrics-ui.md) 转为 `accepted`。
- 2026-12-06：按人类反馈补立 `T-041`：指标带 Token 与速率缩写、流中 Token 平滑递增、流中每步完成即收起，仅改前端展示与折叠策略。
- 2026-12-06：按人类反馈补立 `T-042`：滚动条改为 macOS 风格细滑块，主画布对话贴底跟随，仅改前端样式与滚动行为。
- 2026-12-06：按人类反馈补立 `T-043`：不在底部时在输入舱上方居中渲染快速回底圆形悬浮按钮，运行中切换为带柔和呼吸的双下箭头。
