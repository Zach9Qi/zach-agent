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
`T-008`～`T-016`、`T-020` 已完成并达成“能对话”切片。第四批聚焦持久化与可观测的 [ADR-0011](../../architecture/adr/0011-sqlite-persistence-and-trace-timeline-contract.md) 与两份 spec（[T-018](../../specs/T-018-session-list-and-sqlite-persistence.md)、[T-019](../../specs/T-019-trace-timeline-and-persistence.md)）已冻结并登记至 [任务表](../../specs/README.md)，按 `T-018 → T-019` 顺序推进；其余任务（`T-021`～`T-025`）在对应前置完成或下批规划时补写 spec，届时可能合并或再拆分。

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
| T-019 | 汇总胶囊与步骤时间轴（含 Trace 全链路）：`agent-core` 单步/工具计时与多路径 Trace 落盘、`storage-sqlite` Schema v2 迁移与 `turn_seq` 归属、`ChatStreamEvent` 工具扩展、`Collapse` 原语与 `StepTimeline` | T-013、T-016、T-018 | high | todo |
| T-020 | 审批策略引擎：allow / ask / deny 规则、工作区边界判定，挂接 T-009 的审批挂起点 | T-009 | high | done |
| T-021 | 文件沙箱工具：工作区内读写，越界走审批 | T-020 | high | todo |
| T-022 | 受控终端工具：命令执行、超时与输出截断，高危命令默认 deny | T-020 | high | todo |
| T-023 | 流内审批卡 UI 与恢复执行的 IPC 命令 | T-012、T-013、T-020 | high | todo |
| T-024 | 设置页与运行时完整组装：模型与网关（三协议的 base URL / 模型名）、钥匙串、外观、默认安全策略，接入内置沙箱/终端工具，复用 T-007 原语 | T-011、T-012、T-013、T-014、T-015、T-020、T-021、T-022 | medium | todo |
| T-025 | 基础上下文预算插件：实现 `Context` 并接入 `src-tauri` 运行时组装，按模型窗口裁剪历史并保留工具调用配对 | T-009、T-012 | medium | todo |
| T-026 | Trace 工具调用显式 `cancelled` 状态：`TraceToolRecord.status`、`ToolCallStatusDto::Cancelled` 与前端按状态渲染，删除 `isAbortedTool` 启发式（[spec](../../specs/T-026-tool-call-cancelled-status.md)） | T-019 | high | todo |

关键路径：第二批与第三批“能对话”切片（`T-012 → T-013`）已全部合并；当前聚焦第四批“持久化与可观测”切片，按 `T-018 → T-019` 顺序实施。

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

## 进展
- 2026-12-01：计划建立，[ADR-0007](../../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md) 与 T-008～T-010 spec（[T-008](../../specs/T-008-ir-and-spi.md)、[T-009](../../specs/T-009-react-loop.md)、[T-010](../../specs/T-010-provider-anthropic.md)）已落盘，待确认后开工。完成后移到 docs/exec-plans/completed/，并把 status 改成 done。
- 2026-12-01：T-008 完成，已在 `crates/agent-core/` 落地协议无关 IR、六类 SPI trait 与 `ApprovalHandler`、`SecretString`、`CancelToken`、`CoreError` 及依赖边界机械守卫，[ADR-0007](../../architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md) 转为 `accepted`。
- 2026-12-01：T-009 完成，已在 `crates/agent-core/` 实现 `ResponseAccumulator`、`ApprovalBroker` 与 `AgentRuntime` 可中断 ReAct 循环及 15 组集成测试，未新增任何运行时依赖。
- 2026-12-01：T-010 完成，新增 `crates/provider-anthropic` 实现 Anthropic Messages 流式协议适配、SSE 跨分片解码、首包前重试/全链路取消、真实形状夹具往返与本地 mock HTTP 集成测试。
- 2026-12-01：完成第二批 5 份并行任务 spec（[T-011](../../specs/T-011-keychain-credentials.md)、[T-014](../../specs/T-014-provider-openai-chat.md)、[T-015](../../specs/T-015-provider-openai-responses.md)、[T-016](../../specs/T-016-storage-sqlite.md)、[T-020](../../specs/T-020-approval-policy.md)）与 ADR-0008 / ADR-0009 冻结，待合并至 `main` 后扇出并行开发。
- 2026-12-01：T-011 完成，`src-tauri/src/keychain.rs` 以 keyring 3.6.3 实现 `KeychainCredentialStore`（阻塞调用卸载到 `spawn_blocking`、错误固定文案脱敏、`BadEncoding` 字节清零），Linux 走 zbus 纯 Rust Secret Service 免 libdbus；三平台编译已验证，真实系统钥匙串的运行期往返仅在注入驱动与 keyring mock 后端上覆盖。
- 2026-12-02：T-014 完成，新增 `crates/provider-openai-chat` 实现 OpenAI Chat Completions 流式协议适配（含 `developer`/`system` 与 `max_completion_tokens`/`max_tokens`/`stream_options` 兼容选项、出站全量丢弃推理块与 `ToolResult` 图片降级、非冲突 IR 块索引合成、`choices: null`/半行断流容错、首包前传输与 429/5xx 指数退避重试、四处取消与密钥脱敏），12 项单测与 15 项本地 mock HTTP 集成测试全绿。
- 2026-12-02：T-015 完成，新增 `crates/provider-openai-responses` 实现 OpenAI Responses（`/v1/responses`）流式协议适配（默认无状态 `store: false` + `include: ["reasoning.encrypted_content"]`，可选 `store`/`previous_response_id`、同源与有/无状态推理载荷鉴权、`reasoning` 延迟开块区分 `Thinking`/`RedactedThinking`、`incomplete`/`failed`/`event: error` 映射、首包前传输与 429/5xx 退避重试、四处取消与全链路活跃密钥精确脱敏），13 项单测与 16 项本地 mock HTTP 集成测试全绿。
- 2026-12-02：T-016 完成，新增 `crates/storage-sqlite` 实现单文件 SQLite `Storage` 插件（`rusqlite` bundled + `spawn_blocking`、WAL/外键/忙等待与 `PRAGMA user_version` v1 迁移、高版本/负版本零侵入拒绝、`BEGIN IMMEDIATE` 批量事务原子写入与 `sessions.updated_at_ms` 同步、Trace 深层 JSON/内联凭据/URL 强制脱敏并保留 IR 与 Base64），14 项单测与 6 项集成测试全绿，[ADR-0008](../../architecture/adr/0008-sqlite-storage-schema-and-trace-redaction.md) 转为 `accepted`。
- 2026-12-02：T-020 完成，新增 `crates/approval-policy` 实现 `allow / ask / deny` 审批策略引擎（`deny > ask > allow`、失败安全默认 `ask(Medium)`、相对/绝对路径模式锚点隔离、跨平台工作区路径边界校验与软链接/目录联接/悬空链接/最深祖先逃逸防御、Windows 盘符/大小写/UNC/设备路径/`\\?\` 前缀处理、三步两级复合命令拆解与 7 类内置高危命令默认 `Deny` 基线、`agent_core::Hook::before_tool` 与 `AgentRuntime`/`ApprovalBroker` 对接），16 项单测与 12 项集成测试全绿，经三轮独立审查批准，[ADR-0009](../../architecture/adr/0009-approval-policy-and-workspace-boundary.md) 转为 `accepted`。
- 2026-12-02：完成第三批“能对话”切片规划，新增 [ADR-0010](../../architecture/adr/0010-tauri-ipc-streaming-and-window-shell.md) 与 [T-012](../../specs/T-012-tauri-chat-bridge.md)、[T-013](../../specs/T-013-minimal-chat-workbench-ui.md) spec 并登记至任务表，待合并后按 `T-012 → T-013` 实施。
- 2026-12-02：T-012 完成，`src-tauri/` 落地 `config.rs`（非敏感 `connection.json` URL 校验与同目录原子落盘）、`dto.rs`（脱敏 DTO/事件投影与二次错误擦除）、`runtime.rs`（`InMemoryStorage`、`RunRegistry` 锁先释放与 panic/abort RAII 兜底守卫）、`commands.rs`（5 个最小授权 IPC 命令）及 `lib.rs` 跨平台无边框窗口装配，`src-tauri` 54 项单测与集成测试（含本地 mock HTTP 流、多轮 `Thinking.opaque` 隔离与 `mock_builder` 真实 ACL 负向测试）全绿。
- 2026-12-02：T-013 完成，达成 M1“能对话”纵向切片里程碑：新增 `src/types/chat.ts`、`src/lib/theme.ts`、`src/services/chat.ts` 及跨平台通顶双栏窗口壳（`Sidebar`/`TitleBar`）、主画布流式对话（`ChatWorkspace`）与最小设置视图（`SettingsView`，经 slot 注入 `AppInfoPanel`），补齐 `ListRow` 禁用态并升级 Vitest 与 Playwright E2E 覆盖流式多轮、切设置保留状态、停止取消、新建会话隔离旧 `runId`、主题切换及无 Tauri 降级，亮/暗双模式截图核验通过，[ADR-0010](../../architecture/adr/0010-tauri-ipc-streaming-and-window-shell.md) 转为 `accepted`。
- 2026-12-02：完成第四批“持久化与可观测”切片规划，新增 [ADR-0011](../../architecture/adr/0011-sqlite-persistence-and-trace-timeline-contract.md) 与 [T-018](../../specs/T-018-session-list-and-sqlite-persistence.md)、[T-019](../../specs/T-019-trace-timeline-and-persistence.md) spec 并更新任务表，待合并后按 `T-018 → T-019` 顺序实施。
- 2026-12-02：T-018 完成：`agent-core::Storage` 扩为 9 方法并同步 6 处实现；`storage-sqlite` 支持缺失父目录自动建库、重命名不改时间与级联删除；`src-tauri` 在 `.setup` 接入 `app_data_dir/zach-agent.sqlite`、`RunRegistry` 新增 `SessionSlot::Deleting` + `DeleteSlotGuard` 与拿锁后二次 `get_session` 消除 TOCTOU、新增 4 个最小授权会话管理 IPC 命令（全表 9 命令）并实现 `project_session_detail` 严禁混入 `Role::Tool`/`opaque`；前端新增 `SessionList` 时间分组、行内重命名/删除确认与 `App.tsx` 多会话独立后台流及 `loadSeq` 防乱序，全量门禁与亮/暗双模式截图验收通过。
- 2026-12-03：T-021 完成，按“发布前不做兼容”删除 `storage-sqlite` 的 v1 DDL 与 v1→v2 迁移，改为单份 Schema v2 直建（新增列去掉回填默认值），`user_version` 非 0 且非 2 一律零侵入拒绝并提示删库重建；同步修订 [ADR-0008](../../architecture/adr/0008-sqlite-storage-schema-and-trace-redaction.md) 与 [ADR-0011](../../architecture/adr/0011-sqlite-persistence-and-trace-timeline-contract.md)。
- 2026-12-03：规划 [T-026](../../specs/T-026-tool-call-cancelled-status.md)，修订 [ADR-0011](../../architecture/adr/0011-sqlite-persistence-and-trace-timeline-contract.md) 第 1、4、6 节：工具调用显式 `cancelled` 状态取代前端“已取消步骤的最后一个报错工具”启发式，修正工具报错后再取消被显示为中止的误判。编号跳过 `T-022`～`T-025`，它们已在上表预留给终端工具、审批卡、设置页与上下文预算。
