---
status: active
updated: 2026-12-03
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
`T-008`～`T-021` 与 `T-026` 均已完成并合入 `main`（含“能对话”切片与第四批“持久化与可观测”切片及配套收尾，详见 [任务表](../../specs/README.md)）；原预留给文件沙箱工具的 `T-021` 编号已用于 SQLite Schema 单版本直建，文件沙箱工具重编为 `T-027`。第五批“工具与审批闭环”（`T-027`、`T-022`、`T-023`）已按 [ADR-0012](../../architecture/adr/0012-builtin-tools-session-workspace-and-in-stream-approval.md) 完成；`T-024` 已按 [ADR-0013](../../architecture/adr/0013-multi-profile-providers-and-persistent-policy.md) 完成；`T-025`（[spec](../../specs/T-025-context-budget.md)）已沿用 [ADR-0007](../../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md) 既定 `Context` SPI 完成实现与运行时接入。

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
| T-030 | 按模型推理强度与可配置执行步数：IR `ReasoningEffort` 七值并集与按协议可选档位、Anthropic 改 `output_config.effort`、`max_steps` 默认不设上限、`connection.json` 按模型档位/2 条新 IPC 与输入舱/设置页入口（[spec](../../specs/T-030-reasoning-effort-and-step-limit.md)） | T-024、T-025 | high | todo |

关键路径：`T-008`～`T-027` 已完成；冒烟中发现推理强度无入口、步数写死 16，新增 `T-030`，完成后再做 Windows 与 macOS 手动冒烟并归档本执行计划。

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
- 2026-12-02：新增 [ADR-0010](../../architecture/adr/0010-tauri-ipc-streaming-and-window-shell.md)，定稿 `T-012` / `T-013` 契约：流式事件采用 `{ input, onEvent }` 绑定的 `tauri::ipc::Channel`，后台先释放会话锁再发送唯一 `run_finished`（前置同步校验区分 `MISSING_API_KEY`/`CREDENTIAL_ERROR`）；`T-018` 前由 `InMemoryStorage` 作为历史权威源以保留 `Thinking.opaque`；为在 `T-024` 前达成“能对话”，增设 `get_runtime_status`/`save_connection_config` 最小连接与钥匙串配置闭环（仅返回 `apiKeyConfigured: bool`）；主窗口采用 `create: false` + `WebviewWindowBuilder::from_config` 实现 macOS `Overlay` 与 Windows 无边框单一配置真相源；`T-013` 正文先用安全纯文本分段渲染并在顶层保留会话转录状态。
- 2026-12-02：新增 [ADR-0011](../../architecture/adr/0011-sqlite-persistence-and-trace-timeline-contract.md)，定稿 `T-018` / `T-019` 契约：`TraceEntry` 由 `agent-core::AgentRuntime` 计时（扣除审批挂起）并以 `{run_id}:step:{step_index}`、`turn_seq`（末条 `User` `seq`）、`status` 与 `error` 随各步/取消/错误落盘（防孤儿与防重入）；`storage-sqlite` 升至 Schema v2；`Storage` SPI 增 `rename_session`/`delete_session`；`src-tauri` 接入 `app_data_dir/zach-agent.sqlite`、以 `RunRegistry` `DeleteSlotGuard` + 二次查库消除 TOCTOU、扩展 `ChatStreamEvent`（取消/出错不补发 `StepFinished`，统一由 `run_finished` 收口），`project_session_detail` 仅聚合作者 `Text` 并与实时流共享 `storage-sqlite` 脱敏与 `TraceStepDto`；前端左栏禁 `bg-danger-soft`/`bg-surface-subtle`；风险均定 `high` 并按 `T-018 → T-019` 实施。
- 2026-12-03：新增 [ADR-0012](../../architecture/adr/0012-builtin-tools-session-workspace-and-in-stream-approval.md)，定稿第五批“工具与审批闭环”（`T-027`、`T-022`、`T-023`）并精简 `T-024`：`T-027`（`crates/tool-fs/`）与 `T-022`（`crates/tool-terminal/`，零 `unsafe` RAII 进程树清理与 `raw_arg` 传参）显式配置 `[lints] workspace = true`、仅依赖 `agent-core` 与 `approval-policy` 并支持双 worktree 并行；`T-023` 扩展 `SessionRecord.workspace_root`、10 方法 `Storage`、`manifest.rs` 全工作区 lints 校验、Schema v3 单版本直建、per-run `ApprovalBroker` 与 `*_for` 防碰撞、不可变基线引擎配 `SessionApprovalStore` 每次调用期词法/安全前缀复检（禁写入 `PolicyConfig.rules` 通配，不覆盖显式 `Ask` 且在 Rust 侧硬拦高风险/基线 `Deny`）、`INVALID_WORKSPACE` 错误码与 `ChatStreamEvent` 审批事件（11 命令 + `dialog:allow-open`）及 `ChatWorkspace` / `ApprovalCard` UI；`T-024` 收敛为设置页 UI、三协议切换与持久化策略规则配置。
- 2026-12-03：新增 [ADR-0013](../../architecture/adr/0013-multi-profile-providers-and-persistent-policy.md)，定稿 `T-024` 契约（不改 `agent-core` 与 SQLite v3）：三协议各自实现固有 `list_models`（`Accept: application/json`、Anthropic `after_id` 20 页上限与 `HashSet` 防循环、2 MiB 成功体与 4096 B 错误体有界读取、`trim()`+`<=128` 字符统一归一化、15s/30s 超时与取消脱敏）；破坏性升级 `connection.json` 与 `RuntimeStatusDto`/16 项最小授权 IPC 命令（删旧 `save_connection_config`），按 `provider-profile:<id>` 隔离钥匙串，分存 `syncedModels`/`customModels` 并封闭激活态收敛与 `send_message` 单次快照前置校验，`sync_provider_models` 草稿临时密钥即用即丢且禁跨变址 URL 复用旧密钥；`policy.json` 关闭 `inspect_default_command_keys` 并收紧 `Allow` 须指定内置单工具、`commandPattern` 须绑定 `terminal_exec` 堵住跨工具绕过，持久化五工具默认动作（`ask` 不生成规则以兼容流内“始终允许”）、自定义规则（允许 `pathPattern`/`commandPattern` 含内部普通空格）、9 条禁用路径双层注入、强制开启高危基线且保存清空 `SessionApprovalStore`；前端落地 `SettingsView` 与 `ModelSwitcher` 浮层。
- 2026-12-03：定稿 `T-025`（[spec](../../specs/T-025-context-budget.md)，沿用 ADR-0007 `Context` SPI，不改微内核/IPC/Schema/UI）：新增纯离线 `crates/context-budget/`（窗口查表、25% 封顶小窗口预留、ASCII/CJK/图片固定估算、孤立工具清理、两级裁剪与 UTF-8 安全截断兜底），接入 `src-tauri` 运行时。
- 2026-12-03：新增 [ADR-0014](../../architecture/adr/0014-reasoning-effort-and-unbounded-steps.md)（`proposed`）：对照官方文档确认 Anthropic `thinking.type: "enabled"` + `budget_tokens` 已废弃且 4.7+ 模型返回 400，改用 `output_config.effort` 五档；OpenAI/Gemini（经兼容端点）取值随模型；IR 改七值并集、按协议给可选档位、删 `budget_tokens`、不降级。人类定推理强度按“配置 × 模型”保存、步数默认不设上限并在设置页配置。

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
