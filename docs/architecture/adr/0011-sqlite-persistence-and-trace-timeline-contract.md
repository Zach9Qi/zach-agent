---
status: accepted
updated: 2026-12-06
---

# ADR-0011 会话持久化、Trace 全链路与步骤时间轴契约

## 背景

`T-012` / `T-013` 已落地内存运行时与双栏工作台（[ADR-0010](0010-tauri-ipc-streaming-and-window-shell.md)），`T-016` 已落地 `crates/storage-sqlite`（[ADR-0008](0008-sqlite-storage-schema-and-trace-redaction.md)）。推进至左栏多会话持久化（[T-018](../../specs/T-018-session-list-and-sqlite-persistence.md)）与实时/历史步骤时间轴（[T-019](../../specs/T-019-trace-timeline-and-persistence.md)）前，须冻结 Trace 产生归属、多轮关联与 Schema v2、并发删除 TOCTOU 防护、流事件与历史 DTO 精确字段、双重脱敏隔离及前端分层落位。

本决策向后演进并兼容 [ADR-0007](0007-protocol-agnostic-ir-and-plugin-spi.md)、[ADR-0008](0008-sqlite-storage-schema-and-trace-redaction.md) 与 [ADR-0010](0010-tauri-ipc-streaming-and-window-shell.md)。

## 决策

### 1. Trace 产生、计时与多路径写盘（演进 ADR-0007）

- **归属 `agent-core::AgentRuntime`**：`TraceEntry` 的构建、计时与 `storage.append_traces` 调用统一留在 `crates/agent-core/src/runtime.rs`，保证桌面端、CLI 与无头服务端产生一致的审计轨迹。
- **单调计时口径**：使用 `std::time::Instant` 测量耗时（饱和钳位至 `i64::MAX` 毫秒）。`TraceToolRecord.duration_ms` 仅计 `Tool::execute` 执行耗时（未注册、`Hook::before_tool` 拒绝或未配置审批处理器失败关闭时记 `0`），不含 `ApprovalHandler::request_approval` 挂起耗时；`TraceEntry.duration_ms` 计本步模型请求、Hook 与工具总耗时，扣除人工审批挂起耗时。
- **步态枚举与唯一标识**：
  - `TraceStepStatus`（`#[serde(rename_all = "snake_case")]`）取值固定为 `Completed | Cancelled | Failed`，`TraceEntry` 新增 `#[serde(default)] pub status: TraceStepStatus` 与 `#[serde(default, skip_serializing_if = "Option::is_none")] pub error: Option<String>`。
  - **工具调用状态**（2026-12-03 修订，[T-026](../../specs/T-026-tool-call-cancelled-status.md)）：`TraceToolStatus`（`#[serde(rename_all = "snake_case")]`）取值固定为 `Completed | Error | Cancelled`，`TraceToolRecord` 增必填字段 `status: TraceToolStatus`（不设 `serde(default)`）。工具在 `Hook::before_tool`、审批等待、`Tool::execute` 或 `Hook::after_tool` 期间被取消时记 `Cancelled`（`after_tool` 期间取消保留工具真实出参，其余三处出参为内核取消文案）；其余记录点按出参 `is_error` 记 `Error`/`Completed`。发给模型的 `ToolResult` 不受影响：前三处取消路径与未开始的工具仍为 `is_error: true`，`after_tool` 期间取消原样发送真实出参（保持其原始 `is_error`）；取消收尾时未开始的剩余工具只补消息配对，不进 `TraceEntry.tool_calls`。
  - `TraceEntry.id` 格式固定为 `{run_id}:step:{step_index}`。`TurnRequest` 新增 `#[serde(default, skip_serializing_if = "Option::is_none")] pub run_id: Option<String>`；缺省时 `AgentRuntime` 生成 `{session_id}:run:{turn_seq}:{nonce}-{seq}`：`seq` 为进程级单调 `AtomicU64`，避免同进程内空入参且 Step 0 失败后重试发生主键冲突；`nonce` 为进程首次生成时固定的“启动毫秒时间戳 + 进程号”十六进制串，避免计数随重启归零后与上一进程写下的 `traces.id` 全局主键冲突。
- **防孤儿与防重入写盘规则**：
  - **正常步末**：先 `append_messages`，成功后再调用 `append_traces`（`status: Completed`）并随后发出 `StepFinished`；若 `append_messages` 失败则中止且不写 Trace；若 `append_traces` 自身返回 `Err`，直接经 `finish_failed` 退出，禁止兜底重试写入。
  - **工具阶段取消**：在无 `race_cancel` 保护下先完成取消配对 `append_messages`；若其返回 `Err(CoreError::Cancelled)` 则跳过 `append_traces` 防产生孤儿 Trace；否则写入 `status: Cancelled`、`error: None` 的 `TraceEntry` 再收敛 `Cancelled`。
  - **步间取消**：上一步已提交、下一步尚未开始时命中取消检查点，为下一步写入零耗时、无模型名与响应（`model`/`stop_reason` 均为 `None`）、`status: Cancelled` 的 `TraceEntry`（尽力单次写入），保证回合最后一条 Trace 能表达取消终态。
  - **其余报错或已入步取消路径**：对已进入当前步的上下文/Hook/模型流/工具报错或模型阶段取消，构造残缺/部分 `TraceEntry`（报错路径置 `status: Failed, error: Some(err.to_string())`，取消路径置 `status: Cancelled, error: None`）并单次尽力调用 `let _ = self.storage.append_traces(...).await;`，绝不重入写入、绝不覆盖原始 `CoreError`。

### 2. 多轮关联与 SQLite Schema v2（演进 ADR-0007 / ADR-0008）

- **`turn_seq` 锚点规则**：`TraceEntry` 新增 `#[serde(default)] pub run_id: String` 与 `#[serde(default)] pub turn_seq: u64`。若本轮 `TurnRequest.messages` 含 `Role::User` 消息，取**本轮写入的末条 `Role::User` 消息的 `seq`**；否则取持久化历史中**末条 `Role::User` 消息的 `seq`**；历史亦无 `Role::User` 时取 `0`。
- **Schema v2**：`storage-sqlite::CURRENT_SCHEMA_VERSION` 为 `2`。`traces` 在 ADR-0008 v1 列之后追加 `turn_seq INTEGER NOT NULL`、`run_id TEXT NOT NULL`、`status TEXT NOT NULL`、`error TEXT NULL`（均由写入方显式给出，不设默认值），并以 `idx_traces_session_turn_step (session_id, turn_seq ASC, step_index ASC, created_at_ms ASC, id ASC)` 取代 v1 的 `idx_traces_session_step`。`configure_and_init_schema` 在 `BEGIN IMMEDIATE` 事务中对 `user_version == 0` 直接建 v2 表并设 `2`，`== 2` 不动，其余取值零侵入拒绝。2026-12-03 修订（[T-021](../../specs/T-021-sqlite-schema-single-version.md)）：按 AGENTS.md“发布前不做兼容”删除原 v1 → v2 无损迁移，v1 库被拒绝并提示删除重建。后续 [ADR-0012](0012-builtin-tools-session-workspace-and-in-stream-approval.md) 第 3 节（`T-023`）升至 v3 增 `sessions.workspace_root`，[ADR-0018](0018-step-model-timing-and-directional-tokens.md) 第 2 节（`T-037`）升至 v4 增 `traces.{first_token_ms, model_duration_ms}`。
- `load_traces` 按 `turn_seq ASC, step_index ASC, created_at_ms ASC, id ASC` 返回；`append_traces` 对 `TraceEntry.error` 同步执行内联凭据脱敏；`storage-sqlite` 公开导出 `redact_tool_arguments`、`redact_tool_output`、`redact_text` 供 `src-tauri` 复用。

### 3. `Storage` SPI 会话管理扩展（演进 ADR-0007 / ADR-0008）

- `agent_core::Storage` 扩为 9 个对象安全方法，同步更新工作区全部 6 个实现（`NoopStorage`、`SqliteStorage`、`InMemoryStorage` 及 3 个测试桩；后续 `T-023` 按 [ADR-0012](0012-builtin-tools-session-workspace-and-in-stream-approval.md) 扩至 10 方法，增 `update_session_workspace`）：
  - `rename_session<'a>(&'a self, session_id: &'a str, title: &'a str) -> BoxFuture<'a, Result<Option<SessionRecord>, CoreError>>`：校验 `session_id` 与 `title` 去空白非空（否则 `InvalidInput`），仅更新 `sessions.title`（**不修改 `updated_at_ms`**，保持左栏日期分组顺序），未命中返回 `Ok(None)`，命中返回更新后的 `Ok(Some(SessionRecord))`。
  - `delete_session<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Result<bool, CoreError>>`：`DELETE FROM sessions WHERE id = ?1` 依托 `ON DELETE CASCADE` 级联删除 `messages` 与 `traces`，返回是否实际删除。

### 4. 事件流演进与全量 DTO 契约（演进 ADR-0007 / ADR-0010）

- **兼容现有事件序**：`AgentEvent::ToolCallFinished` 增 `duration_ms: u64`；`StepFinished` 增 `duration_ms: u64`、`usage: TokenUsage`、`#[serde(default)] stop_reason: Option<StopReason>`、`#[serde(default)] model: Option<String>`（[ADR-0018](0018-step-model-timing-and-directional-tokens.md) 第 1/3 节再演进 `StepStarted.model`、`ModelCompleted`/`ModelFinished` 及 `first_token_ms`/`model_duration_ms`）。**`StepFinished` 仅在步正常完成时发射**（不新增 `error` 死字段，审批/工具取消或出错路径不补发 `StepFinished`，保持 `runtime_integration.rs:773` 与 `react_loop.rs` 顺序快照兼容）；流内活跃步统一由 `run_finished` 收口闭合。
- **`ChatStreamEvent` 扩展（`tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase"`）**：
  - `step_finished { stepIndex, durationMs, usage, stopReason?, model? }`（升级原单字段负载）
  - `tool_call_started { stepIndex, toolUseId, toolName, arguments }`（`arguments` 经 `redact_tool_arguments` 脱敏）
  - `tool_call_finished { stepIndex, toolUseId, toolName, output, durationMs }`（`output: ToolOutputDto` 经 `redact_tool_output` 脱敏）
  - `tool_output_delta { stepIndex, toolUseId, channel, text }`（2026-12-04 修订，[ADR-0015](0015-streaming-tool-output-channel.md) 第 5 节，随 [T-034](../../specs/T-034-streaming-tool-output-ui.md) 生效：宿主按 `(toolUseId, channel)` 行缓冲后逐行脱敏下发，跨行 PEM 块与多行引号值以抑制态合并为 `[REDACTED]`，不落盘）
  - `redacted_thinking { stepIndex, blockIndex }`（仅传位置索引提示加密推理，严禁传任何 `opaque`/`payload`/`item_id`/`data`；同步更新 `src-tauri/src/dto.rs:294` 注释，将 `chat_bridge.rs:734` 演进为校验密文字段黑名单而非屏蔽事件标签字面量）。
- **新增与演进 DTO 精确定义（外层均 `#[serde(rename_all = "camelCase")]`，输入结构体均 `#[serde(deny_unknown_fields)]`）**：

| 类型 | 精确字段与序列化约束 |
|---|---|
| `SessionIdInput` | `{ sessionId: string }`（`trim()` 非空，否则 `INVALID_INPUT`） |
| `RenameSessionInput` | `{ sessionId: string, title: string }`（`title` 先 `trim()`：非空、`chars().count() <= 120`、无控制字符 `c.is_control()`） |
| `SessionSummaryDto` | `{ id: string, title: string, model?: string, createdAtMs: number, updatedAtMs: number, isActive: boolean }`（`model` `skip_serializing_if = "Option::is_none"`） |
| `DeleteSessionAck` | `{ deleted: boolean }` |
| `ToolResultContentDto` | `#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]`: `text { text }` \| `image { source }`（URL 经脱敏） |
| `ToolOutputDto` | `{ content: ToolResultContentDto[], isError: boolean }`（映射内核 `is_error`） |
| `TraceToolCallDto` | `{ toolUseId: string, toolName: string, arguments: unknown, output?: ToolOutputDto, durationMs?: number, status: "running" \| "completed" \| "error" \| "cancelled" }`（2026-12-03 修订，[T-026](../../specs/T-026-tool-call-cancelled-status.md)：增 `cancelled`；`status` 是工具结局的唯一依据，与 `output.isError` 无关；`running` 仅由前端实时归并产生，`cancelled` 在实时侧由 `run_finished { outcome: "cancelled" }` 收口仍在运行的工具得到） |
| `StopReasonDto` | `#[serde(tag = "kind", content = "value", rename_all = "snake_case")]` 同 `StopReason`（`end_turn`/`tool_use`/…） |
| `TraceStepDto` | `{ id: string, stepIndex: number, model?: string, durationMs?: number, firstTokenMs?: number, modelDurationMs?: number, stopReason?: StopReasonDto, usage?: TokenUsageDto, thinkingText?: string, hasRedactedThinking?: boolean, text?: string, toolCalls: TraceToolCallDto[], error?: string, status: "running" \| "completed" \| "cancelled" \| "failed" }`（可选字段均 `skip_serializing_if`；2026-12-06 演进：[ADR-0017](0017-step-aggregated-turn-timeline.md) 增 `text`，[ADR-0018](0018-step-model-timing-and-directional-tokens.md) 增 `firstTokenMs`/`modelDurationMs`） |
| `ChatMessageDto` | `T-018` 冻结：`{ id: string, role: "user" \| "assistant", content: string, status?: "completed" \| "cancelled" \| "max_steps_exceeded" \| "failed" }`；`T-019` 向后兼容新增：`usage?: TokenUsageDto`（`skip_serializing_if = "Option::is_none"`）、`steps?: TraceStepDto[]`（`skip_serializing_if = "Vec::is_empty"`）；与 `TraceStepDto.text` 及收尾步展示关系见 [ADR-0017](0017-step-aggregated-turn-timeline.md) 第 1–2 节 |
| `SessionDetailDto` | `{ session: SessionSummaryDto, messages: ChatMessageDto[], isActive: boolean }` |

### 5. SQLite 路径、IPC 权限与消除 TOCTOU 竞态（演进 ADR-0010）

- **落盘与故障策略**：数据库位于 `app.path().app_data_dir().join("zach-agent.sqlite")`（区别于 `app_config_dir/connection.json`）。`SqliteStorage::open` 先 `create_dir_all` 父目录；文件损坏或高版本时记录错误并拒绝启动，绝不覆盖或清空库文件。
- **新增 4 个最小授权 IPC 命令**（本批共 9 命令，后续 `T-023` 按 [ADR-0012](0012-builtin-tools-session-workspace-and-in-stream-approval.md) 第 5 节扩至 11 命令及 `"dialog:allow-open"`；同步更新 `commands.rs`、`lib.rs`、`build.rs`、`capabilities/default.json`、`tests/config_contract.rs`）：

| 命令 | 权限标识 | 参数与前端 `invoke` | 返回值与缺失会话语义 |
|---|---|---|---|
| `list_sessions` | `allow-list-sessions` | `()`；`invoke("list_sessions")` | `Result<Vec<SessionSummaryDto>, IpcError>` |
| `get_session_detail` | `allow-get-session-detail` | `(input: SessionIdInput)`；`invoke("get_session_detail", { input })` | 缺失报 `INVALID_INPUT` |
| `rename_session` | `allow-rename-session` | `(input: RenameSessionInput)`；`invoke("rename_session", { input })` | 缺失或标题不合规报 `INVALID_INPUT` |
| `delete_session` | `allow-delete-session` | `(input: SessionIdInput)`；`invoke("delete_session", { input })` | 运行中/删除中报 `RUN_ALREADY_ACTIVE`；缺失幂等 `Ok({ deleted: false })` |

- **并发槽位互斥与消除 TOCTOU**：
  - `RunRegistry` 内部槽位由单一活跃记录演进为 `SessionSlot::Running { run_id, cancel } | SessionSlot::Deleting`。新增 `try_acquire_delete(session_id) -> Result<DeleteSlotGuard, IpcError>`，在 `storage.delete_session.await` 期间持独占槽位并在结束或 `Drop` 时自动释放，期间任意并发 `send_message` 或重复 `delete_session` 同步返回 `RUN_ALREADY_ACTIVE`。
  - `spawn_message_run` 在 `try_acquire` 抢占 `Running` 槽位**之后**，对非空 `existing_session_id` 必须二次调用 `storage.get_session(&session_id).await` 确认记录仍存在；若已被前序窗口期删除，则立即释放槽位并返回 `INVALID_INPUT`。
- **多会话前台状态**：`src/app/App.tsx` 按 `sessionId` 维护后台流与 `loadSeq` 防乱序；切换或“新建会话”不强杀后台运行，由左栏呼吸点指示进度，显式停止仍走 `cancel_run`。

### 6. 历史 `StoredMessage` 聚合、脱敏与兜底规则（演进 ADR-0008 / ADR-0010）

- **纯文本聚合红线**：`project_session_detail` 以按 `seq ASC` 排列的 `Role::User` 划分回合 `[user_seq_i, user_seq_{i+1})`（首条 `User` 前孤立记录归虚拟前置区间）。投影逻辑 `role: "assistant"` 消息 `content` 时**仅提取回合内 `Role::Assistant` 的 `ContentBlock::Text` 块**（过滤空串按 `"\n\n"` 连接，与实时 `text_delta` 保持一致），**严禁将 `Role::Tool`（`ToolResult`）文本、`ToolUse` 或 `Thinking` 混入正文**，并彻底剔除 `Thinking.opaque` 与 `RedactedThinking.opaque`。
- **步骤与多步降级对齐（`T-019`，2026-12-06 经 [ADR-0017](0017-step-aggregated-turn-timeline.md) 第 1 节演进）**：从同回合 `Role::Assistant` 消息序列抽取只读推理摘要 `(thinking_text, has_redacted)`（`Thinking.text` 经 `redact_text` 脱敏，`RedactedThinking` 仅置标志位）及单步非空正文 `text`（按块以 `"\n\n"` 拼接，不经 `redact_text`）。同一回合内 `turn_traces` 按各 `run_id` 首次出现序及步内 `step_index ASC` 排序后与消息按索引对齐：
  - 若 `traces.len() > assistant_msgs.len()`（如 `persist_partial_on_error` 漏落 `Assistant` 消息），多余尾部 Trace 直接按自身标量与工具字段生成 `TraceStepDto`；
  - 按索引对齐的落地细则（`src-tauri/src/session_projection.rs`）：以游标顺序消费 `Assistant` 消息，`stop_reason == None` 的 Trace（模型流中途失败、无响应）不消费消息；含工具的 Trace 只与包含其首个 `tool_use_id` 的消息配对，防止“首个工具即失败、消息未落盘”的 Trace 错配到同回合下一次重试的消息；
  - Trace 步骤的 `TraceToolCallDto.status` 直接映射 `TraceToolRecord.status`（2026-12-03 修订，[T-026](../../specs/T-026-tool-call-cancelled-status.md)）；
  - 若存在无 `TraceEntry` 配对的 `Assistant` / `Tool` 历史消息（如 `T-018` 旧会话或未写入 Trace 的尾部），含推理或工具块、或 `steps` 已非空且含非空正文时合成只读兜底 `TraceStepDto`（`durationMs: None, status: "completed"`，入出参经 `redact_tool_*` 脱敏，工具状态只按 `ToolResult.is_error` 取 `completed`/`error`，不从文案推断 `cancelled`；详见 [ADR-0017](0017-step-aggregated-turn-timeline.md) 第 1 节），不向前端输出独立 `role: "tool"` 消息；
  - 回合 `status` 取最后一条 Trace：`failed`/`cancelled` 直接映射；最后一步为 `completed`、`stop_reason == ToolUse` 且 `tool_calls` 非空（本该继续却无下一步）推断为 `max_steps_exceeded`，`ToolUse` 但无工具块的响应内核按正常完成收尾，投影同样记为 `completed`；会话仍在运行时末回合不做该推断。
  - 步间取消的边界 Trace（`status: Cancelled`、`model`/`stop_reason` 为 `None`、无工具）只参与回合 `status` 判定，不投影为 `TraceStepDto`、不计入用量，使历史步数与实时流一致（实时流在该检查点不发 `step_started`）；进入步后的取消 Trace 带模型名，照常投影。
  - 读取投影对 `Thinking.text`、`ToolCall` 入出参与 `TraceEntry.error` 再次执行 `redact_*` 脱敏防线。

### 7. 前端原语与分层落位（对齐 ADR-0003 / ADR-0006）

- 通用折叠原语 `Collapse` 置于 `src/lib/ui/collapse.tsx`；时间轴置于 `src/features/chat/StepTimeline.tsx`；左栏分组会话列表置于 `src/features/window-chrome/SessionList.tsx`。严禁业务组件 import `src/features/design-specimen/`。

## 备选方案与放弃原因

- **保留 `StepFinished.error` 并在取消/报错路径补发 `StepFinished`**：破坏 `approval-policy/tests/runtime_integration.rs:773` 与 `react_loop.rs` 既有事件顺序快照，且在取消时语义失真。
- **仅靠 `RunRegistry::is_active` 预检实现 `delete_session`**：在异步 `get_secret` / `delete_session` 间隙存在 TOCTOU 竞态，可能撕裂或产生孤儿运行。
- **用 `ToolResult` 中文文本反推 `cancelled` 状态**：脆弱且耦合显示文案；在 Schema v2 与 `TraceEntry` 显式存储 `status` 可直接消除歧义。
- **前端按“已取消步骤的最后一个报错工具”推断工具中止**（`T-019` 实现，`T-026` 删除）：工具真实报错后再取消、或 `after_tool` 期间取消且出参报错时，会把真实错误显示成中止；改为工具层显式 `status`。
- **取消路径补发带状态的 `ToolCallFinished`**：会改变 `AgentEvent` 事件序与既有顺序快照；被打断的工具在 M1 串行执行下就是收到 `run_finished { outcome: "cancelled" }` 时仍在运行的那个，前端收口即可得到同一结论。
- **`TraceToolStatus` 缺省反序列化为 `Completed` 或递增 `CURRENT_SCHEMA_VERSION`**：前者是发布前禁止的兼容兜底；后者在当时 DDL 不变时没有必要，`T-023` 前生产运行时不注册内置工具，本地库 `tool_calls_json` 均为空数组（`T-023` 升至 Schema v3 时同步新建）。

## 后果（好的和坏的）

- **好**：全链路数据来源、脱敏防线与多轮排序彻底收敛；TOCTOU 竞态与左栏对比度缺口在设计期消除；两阶段 DTO 契约明确且互不阻塞。
- **坏**：`Storage` 新增 2 个方法需同步更新 6 处实现；`T-018` 与 `T-019` 修改重叠文件域，须严格按 `T-018 → T-019` 串行实施。

## 如何机械地守住这个决策

- `crates/agent-core/` 测试锁定 `TraceEntry.id` 唯一性、多 `User`/空入参 `turn_seq` 规则、三路径写盘、`append_messages` 取消跳过 `append_traces`、审批取消不发 `StepFinished`，以及四处取消记录点工具 `status: Cancelled` 与“工具报错后再取消”时该工具仍为 `Error`。
- `crates/storage-sqlite/` 锁定 v2 直建列形状、非当前版本（含 v1）零侵入拒绝、级联删除、`rename_session` 不改时间、`TraceEntry.error` 脱敏、工具 `status` 往返以及缺 `status` 的 `tool_calls_json` 读取报错。
- `src-tauri/tests/` 锁定 9 命令 ACL 正负向、`DeleteSlotGuard` + 二次 `get_session` 并发竞态、`SessionDetailDto` 对 `Role::Tool` / `opaque` / 全量敏感模式零残留、以及前端 Vitest/E2E 共享黄金 DTO 契约（含 `cancelled` 工具样本）。
- 前端门禁锁定分层与 `design-guard`，单测防退化检查左栏无 `bg-danger-soft` / `bg-surface-subtle` 及双模式截图验收。
