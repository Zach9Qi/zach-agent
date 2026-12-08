---
status: active
updated: 2026-12-08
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
`T-001`～`T-034`（第 1～6 批：骨架/设计系统、微内核 IR/SPI、三协议适配器、SQLite 持久化、审批与沙箱工具、多配置设置页、上下文预算、推理强度、Markdown 与流式工具输出，共 33 项，`T-017` 并入 `T-016`）已全部完成并归档至 [M1 归档索引](../../specs/archive-M1.md)。下表仅保留 2026-12-06 在双平台手动冒烟前补立的近期批次（`T-035`～`T-043`，按 [ADR-0017](../../architecture/adr/0017-step-aggregated-turn-timeline.md)、[ADR-0018](../../architecture/adr/0018-step-model-timing-and-directional-tokens.md)、[ADR-0019](../../architecture/adr/0019-live-model-progress-and-structured-step-metrics-ui.md) 及人类体验反馈实施）。

| 任务 | 一句话范围 | 依赖 | 风险 | 状态 |
|---|---|---|---|---|
| T-008～T-034 | M1 主体（IR/SPI、三协议、SQLite、时间轴、沙箱工具、审批闭环、多配置设置、上下文预算、推理强度、Markdown 与工具流式输出），明细见 [archive-M1.md](../../specs/archive-M1.md) | - | medium/high | done |
| T-035 | 按步聚合的步骤正文 DTO 与历史投影契约：`TraceStepDto` 增 `text`、`session_projection` 按步提取与 `fallback_step` 尾步补全、统一脱敏边界与双端黄金夹具（[spec](../../specs/T-035-step-text-projection-and-dto.md)，[ADR-0017](../../architecture/adr/0017-step-aggregated-turn-timeline.md)） | - | high | done |
| T-036 | 前端按步聚合时间轴、流内审批归位与流式同构：`text_delta` 按 `(stepIndex, blockIndex)` 归并、流中展开/完成自动收折/异常保持展开、轻量步头与审批卡 `(runId, stepIndex)` 归步穿透（[spec](../../specs/T-036-step-aggregated-timeline-ui.md)，[ADR-0017](../../architecture/adr/0017-step-aggregated-turn-timeline.md)） | T-035 | high | done |
| T-037 | 单步模型名、首字/模型计时、Schema v4 与流事件/DTO 契约：`agent-core` `first_token_ms`/`model_duration_ms` 与 `StepStarted.model`、`storage-sqlite` Schema v4、`ModelFinished` 脱敏投影、双端黄金夹具与最小 TS 接入（[spec](../../specs/T-037-step-model-timing-metrics-contract.md)，[ADR-0018](../../architecture/adr/0018-step-model-timing-and-directional-tokens.md)） | - | high | done |
| T-038 | 单步模型、首字/速率与上下行 Token 展示 UI：固定千分位 `↑上行 ↓下行` 汇总条与步头分栏、TTFT 与 `tok/s` 计算/回落、`fallback_step` 指标补齐、详情区扩展与双模式截图核验（[spec](../../specs/T-038-step-metrics-and-directional-tokens-ui.md)，[ADR-0018](../../architecture/adr/0018-step-model-timing-and-directional-tokens.md)） | T-037 | medium | done |
| T-039 | 实时模型进度流事件契约与双端最小接入：零改动 `agent-core`/SQLite v4，新增 `PartialUsageDto`/`model_progress`、过滤 `MessageStart` 占位 `output_tokens`、末位 `Hook::before_model` + `LiveModelProgressTracker` 首字触发、双端黄金夹具与视图层暂停/合并接入（[spec](../../specs/T-039-live-model-progress-ipc.md)，[ADR-0019](../../architecture/adr/0019-live-model-progress-and-structured-step-metrics-ui.md)） | - | high | done |
| T-040 | 全链路动态计时、审批暂停与结构化步头指标 UI：`useLiveClock`、审批挂起统一暂停与中性 `等待审批`、双行结构化步头与左对齐指标微分组（流首无虚构 `↓0`）、`<dl>` 详情网格与亮/暗三视口截图核验（[spec](../../specs/T-040-live-timers-and-structured-step-ui.md)，[ADR-0019](../../architecture/adr/0019-live-model-progress-and-structured-step-metrics-ui.md)） | T-039 | medium | done |
| T-041 | 指标带 Token 平滑与缩写、流中逐步收起：千级起 k/M 缩写与速率缩写（`title` 精确值）、流中 Token 缓出逐帧过渡、每步完成即收起（[spec](../../specs/T-041-smooth-compact-step-metrics.md)） | T-040 | medium | done |
| T-042 | macOS 风格细滚动条与对话贴底跟随：全局细滑块悬停显出、停在底部时自动跟随新内容、上翻解除、发送回底（[spec](../../specs/T-042-mac-scrollbar-and-auto-follow.md)） | - | medium | done |
| T-043 | 对话流快速回到底部悬浮按钮：不在底部时在输入舱上方居中显示圆形悬浮按钮，静止态单向下箭头、运行中切双向下箭头配柔和呼吸，点击落底并恢复跟随（[spec](../../specs/T-043-scroll-to-bottom-button.md)） | T-042 | medium | done |

关键路径：Windows 与 macOS 双平台手动冒烟与计划归档。

## 风险
- 推理内容的不透明载荷（Anthropic `signature` / `redacted_thinking.data`、Responses `encrypted_content`）跨协议不可互用，切换模型时必须丢弃或降级（[ADR-0007](../../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md)）。
- 钥匙串在 Windows / macOS / Linux 行为不一致，双平台冒烟须覆盖真实凭据存取。
- 流式 HTTP 依赖只进适配器 crate，不进 `agent-core`（由工作区结构测试约束）。

## 决策日志
- 2026-12-01～2026-12-04（第 1～6 批 `T-008`～`T-034`）：采用纵向切片先行与首个正式版本前不做数据迁移原则；三协议适配器以 Anthropic Messages 为首切口并在各自 crate 做真实形状往返；契约依次冻结于 [ADR-0007](../../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md)（IR/SPI）、[ADR-0008](../../architecture/adr/0008-sqlite-storage-schema-and-trace-redaction.md)（SQLite/脱敏）、[ADR-0009](../../architecture/adr/0009-approval-policy-and-workspace-boundary.md)（审批策略）、[ADR-0010](../../architecture/adr/0010-tauri-ipc-streaming-and-window-shell.md)（IPC/无边框壳）、[ADR-0011](../../architecture/adr/0011-sqlite-persistence-and-trace-timeline-contract.md)（持久化/时间轴）、[ADR-0012](../../architecture/adr/0012-builtin-tools-session-workspace-and-in-stream-approval.md)（工具/流内审批）、[ADR-0013](../../architecture/adr/0013-multi-profile-providers-and-persistent-policy.md)（多配置/策略持久化）、[ADR-0014](../../architecture/adr/0014-reasoning-effort-and-unbounded-steps.md)（推理强度/步数）与 [ADR-0015](../../architecture/adr/0015-streaming-tool-output-channel.md)（工具增量输出）。
- 2026-12-06（第 7～9 批 `T-035`～`T-040`）：双平台冒烟前补立按步聚合时间轴（[ADR-0017](../../architecture/adr/0017-step-aggregated-turn-timeline.md)）、单步模型/TTFT/速率与上下行 Token（[ADR-0018](../../architecture/adr/0018-step-model-timing-and-directional-tokens.md)，Schema 直升 v4）、实时模型进度与双行结构化指标 UI（[ADR-0019](../../architecture/adr/0019-live-model-progress-and-structured-step-metrics-ui.md)，零改动 `agent-core`/SQLite v4，仅显示真实返回 Token、审批挂起统一停表）。
- 2026-12-06（`T-041`～`T-043`）：按人类实机体验反馈追加 3 项前端单 PR `medium` 优化（千级起缩写与流中平滑/逐步收起、macOS 细滚动条与贴底跟随、居中悬浮回底按钮）。

## 进展
- 2026-12-01～2026-12-05：完成 `T-008`～`T-034` 全部 6 批任务并归档至 [M1 归档索引](../../specs/archive-M1.md)，[ADR-0007](../../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md)～[ADR-0015](../../architecture/adr/0015-streaming-tool-output-channel.md) 全部转为 `accepted`。
- 2026-12-06：完成 `T-035`～`T-043`（PR #71～#82），[ADR-0017](../../architecture/adr/0017-step-aggregated-turn-timeline.md)～[ADR-0019](../../architecture/adr/0019-live-model-progress-and-structured-step-metrics-ui.md) 全部转为 `accepted`。
- 2026-12-06～2026-12-08：完成 M1.5 架构边界重组（[M1.5-architecture-refactor.md](../completed/M1.5-architecture-refactor.md)）、输入舱遮罩/双模式时间轴/提示缓存/服务商预设与模型广场重设计（`T-044`～`T-066` 全部 `done` 并随 `T-035`～`T-043` 归档至 [archive-M1.5.md](../../specs/archive-M1.5.md)）及测试分层策略收口；仅待完成 Windows/macOS 双平台手动冒烟后将本计划移入 `docs/exec-plans/completed/`。
