---
status: todo
updated: 2026-12-04
task: T-033
---

# T-033 工具增量输出：Tool SPI、内核事件与终端边读边推

## 目标
`terminal_exec` 执行期间，`agent-core` 按读到的顺序对外发出 `AgentEvent::ToolOutputDelta`，宿主不必等进程退出就能拿到输出。Tool SPI 在 M2 插件 SDK 定型前具备增量输出能力。

## 背景与现状
- `Tool::execute`（`crates/agent-core/src/spi.rs:100-104`）只返回一次最终 `ToolOutput`。运行时在 `runtime.rs:959-960` 用 `race_cancel(&cancel, tool.execute(call.clone(), cancel.clone()))` 整体等待，期间不发事件。`AgentEvent`（`ir.rs:334`）在工具阶段只有 `ToolCallStarted`（`:352`）和 `ToolCallFinished`（`:370`）。
- `tool-terminal`（`crates/tool-terminal/src/lib.rs:173-180`）用两个 `StreamCollector`（`output.rs:79`）后台读取 stdout/stderr，进程退出后才由 `format_and_truncate_output`（`output.rs:203`）合并成一段文本返回。
- 全仓库共有 17 处 `impl Tool for`、约 70 处工具 `.execute(` 调用，包括 `tool-fs` 的 4 个工具、`tool-terminal`，以及各 crate 和 `src-tauri/tests` 中的 mock 工具。
- 契约见 [ADR-0015](../architecture/adr/0015-streaming-tool-output-channel.md)（`proposed`，随本任务合入转为 `accepted`）。

## 范围
- 做：
  - **`agent-core`**：
    - 新增 `ToolOutputChannel`、`ToolOutputDelta`（`ir.rs`）和 `ToolProgress`（`spi.rs`，含 `emit`、`noop` 与供测试记录用的 `from_fn`），从 `lib.rs` 导出；
    - `Tool::execute` 增加第四个参数 `progress: ToolProgress`；
    - 新增 `AgentEvent::ToolOutputDelta { session_id, step_index, tool_use_id, channel, text }`；
    - 在 `runtime.rs` 新增只依赖 `std` 的进度队列和驱动组合子，按 ADR-0015 第 2 节发出增量、合并相邻同通道增量、执行 256 KiB 排队上限，取消时丢弃未发出的增量。
  - **全部 `Tool` 实现与调用点**：改为新签名。`tool-fs` 和各 mock 工具忽略 `progress`；直接调用 `execute` 的测试传 `ToolProgress::noop()`。
  - **`tool-terminal`**：`StreamCollector` 接收 `ToolProgress` 与通道，按 ADR-0015 第 4 节边读边推（UTF-8 边界、每流 50 ms 或 8 KiB 合并、累计达 128 KiB 后停止推送）。
  - **`src-tauri`**：只做到能编译。`project_agent_event` 为 `AgentEvent::ToolOutputDelta` 显式写一个返回 `None` 的分支，并加注释说明由 [T-034](T-034-streaming-tool-output-ui.md) 接入。`ScriptedTool` 等测试工具改签名。
  - **ADR**：实现 PR 中把 ADR-0015 改为 `accepted`，同步更新 ADR 目录 README 索引，并核对 ADR-0007 第 3 节、ADR-0012 第 2 节的修订标注与实现一致。
- 不做：
  - `ChatStreamEvent`、黄金夹具、宿主行缓冲脱敏和前端（属于 T-034）。
  - 修改最终 `ToolOutput` 的内容和格式、Trace、`StoredMessage`、`after_tool` 的语义，或 SQLite Schema。
  - `tool-fs` 发增量。
  - 并行执行工具（M1 仍串行）。
  - 旧签名的适配层或默认方法（AGENTS.md“发布前不做兼容”）。

## 行为规格
### 内核事件顺序
- 给定 mock 工具在 `execute` 中依次 `emit` 增量 `stdout "a"`、`stderr "b"`、`stdout "c"`，然后返回输出 `X`，当记录全部 `AgentEvent`，那么顺序为：`ToolCallStarted` → `ToolOutputDelta(stdout,"a")` → `ToolOutputDelta(stderr,"b")` → `ToolOutputDelta(stdout,"c")` → `ToolCallFinished(X)`。增量全部位于该调用的开始与结束事件之间。
- 给定 mock 工具的 Future 挂在一个永不自唤醒的通道上，另一线程通过 `ToolProgress` 克隆 `emit` 一个增量，那么在测试放行工具之前就已观察到该 `ToolOutputDelta`（跨线程唤醒不丢失）。
- 给定工具需要审批，那么在 `ApprovalResolved { approved: true }` 之前不出现该调用的 `ToolOutputDelta`。
- 给定工具在一次轮询内连续 `emit` 1000 个 `stdout` 增量（每个 1 字节），那么发出的 `ToolOutputDelta` 少于 1000 个，且所有 `text` 拼接后正好是这 1000 字节，顺序不变。
- 给定工具排队未发出的文本超过 256 KiB（mock 让运行时的 Hook `on_event` 挂起，以阻止排空），那么超出部分被丢弃，发出总量不超过 256 KiB 加最后一次被接收增量的长度；最终 `ToolCallFinished.output` 与工具返回值逐字节相同。
- 给定工具已经返回，之后又通过保存下来的 `ToolProgress` 克隆调用 `emit`，那么不发任何事件，也不 panic。
- 给定 `Hook::on_event`，那么它会收到 `ToolOutputDelta`。

### 取消与失败
- 给定工具已经发出两个增量、尚未返回时运行被取消，那么取消之后不再出现该调用的 `ToolOutputDelta`，也没有 `ToolCallFinished`；Trace 中该工具 `status: Cancelled`，出参为内核取消文案（与 [T-026](T-026-tool-call-cancelled-status.md) 一致）。
- 给定工具已返回输出 `X`、剩余增量仍在排空（mock Hook 的 `on_event` 挂起），此时运行被取消，那么剩余增量不再发出，没有 `ToolCallFinished`；Trace 中该工具 `status: Cancelled`，但出参与 `ToolResult` 都是真实输出 `X`，不是取消文案（沿用 `runtime.rs:1019-1025` 的保留真实输出路径）。
- 给定一批已出队的 3 个增量正在逐条发送，发完第 1 个后运行被取消，那么第 2、3 个不再发出。
- 给定工具发出增量后返回 `Err(CoreError::Tool { .. })`，排空中途运行被取消，那么 Trace 中该工具 `status: Cancelled`、出参为该错误的 `error_tool_output` 文本，运行以 `RunFinished(Cancelled)` 收口，不 panic。
- 给定工具发出增量后返回 `Err(CoreError::Tool { .. })`，那么已入队的增量先发完，再出现 `RunFinished(Failed)`。

### 不落盘、不进模型
- 给定发过增量的一次运行，那么 `load_traces` 的 `TraceToolRecord.output`、`load_messages` 的 `ToolResult` 中都不含任何只出现在增量里、不在最终输出中的文本，`after_tool` 收到的也只有最终输出。

### 受控终端
- 给定命令先输出 `first`、睡眠 1.5 秒、再输出 `second`，当以 `ToolProgress::from_fn` 记录到达时间执行，那么第一个包含 `first` 的增量的到达时间，比 `execute` 返回早至少 1 秒（同时约束读协程的 50 ms 截止发送不会滞留到下一次读）。
- 给定命令输出多字节 UTF-8 文本（中文字符和 4 字节字符各 2000 个），那么所有增量的 `text` 都不含 `U+FFFD`，拼接后等于原文。
- 给定命令向 stdout 输出 1 MiB，那么 stdout 增量累计不超过 128 KiB，进程正常退出（管道不会因为停止推送而堵塞）；最终输出与改造前一样，仍是 64 KiB 截断加 `[输出已截断：丢弃了 N 字节]`。
- 给定命令持续输出时运行被取消，那么进程树被清理（沿用现有的取消清理测试断言），之后不再收到增量。
- 给定命令超时，那么超时前的输出已经以增量形式发出，最终输出状态头为 `timeout: …`。
- 给定空命令、高危命令或越界 `cwd`，那么不拉起进程、不发增量，返回 `is_error: true`（现有行为不变）。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `react_loop.rs` 新增：`tool_output_deltas_are_ordered_between_started_and_finished`、`tool_output_deltas_wait_for_approval`、`adjacent_same_channel_deltas_are_merged`、`queued_delta_bytes_are_capped_at_256_kib`、`emit_after_execute_returns_is_noop`、`hooks_observe_tool_output_deltas`、`cancel_stops_deltas_and_records_cancelled_trace`、`cancel_during_post_return_drain_keeps_real_output`、`cancel_mid_batch_stops_remaining_deltas`、`cancel_during_drain_after_tool_error_records_error_output`、`deltas_emitted_from_another_thread_wake_runtime`、`failed_tool_flushes_queued_deltas_before_run_finished`、`deltas_are_not_persisted_in_trace_or_messages`；既有事件顺序快照继续通过 | `cargo test -p agent-core` |
| A2 | `agent-core` 的 `[dependencies]` 不新增条目；依赖闭包仍不含 `tokio*`（`tests/manifest.rs` 与 `tests/common/` 中 `EXACT_FORBIDDEN_CRATES` / `PREFIX_FORBIDDEN_CRATES` 的现有断言） | `cargo test -p agent-core --test manifest` |
| A3 | `terminal_integration.rs` 新增：`streams_first_chunk_before_process_exit`、`stream_deltas_never_split_utf8`、`stream_deltas_stop_at_capture_cap_and_final_output_unchanged`、`cancel_during_streaming_kills_tree_and_stops_deltas`、`timeout_streams_partial_output_then_reports_timeout`；`output.rs` 单测覆盖增量编码器的 UTF-8 尾部保留与 50 ms / 8 KiB 合并；既有截断、超时、环境过滤、进程树测试全部继续通过 | `cargo test -p tool-terminal` |
| A4 | 签名迁移：全部 `impl Tool for` 使用四参数签名；`tool-fs`、`approval-policy`、`context-budget`、三个 provider、`storage-sqlite`、`src-tauri` 测试全部通过；`project_agent_event` 对 `ToolOutputDelta` 返回 `None`（`ipc_contract.rs` 新增一条断言） | `cargo test --workspace` |
| A5 | 全量门禁 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && bun run lint && bun run typecheck && python harness/bin/hx.py check slop && python harness/bin/hx.py check tests && python harness/bin/hx.py check docs` |

## 设计要点
- 契约全文见 ADR-0015 第 1–4 节。本任务改公共 SPI 和内核事件，实现 PR 须调用 `reviewer` 审查。
- 驱动组合子：与 `race_cancel`（`runtime.rs:1630`）同样手写 `Future::poll`。每次 `poll` 先查 `cancel`，再轮询工具 Future，然后检查队列；队列非空就返回 `Progress(Vec<ToolOutputDelta>)`，由外层循环逐条 `emit_event(..).await`（每条之前查 `cancel`）后再继续驱动。工具 Future 必须在组合子内部持有，不能每轮重建，否则会丢失进度并重复执行。
- 工具 Future 返回后，组合子把结果保存在自身状态里，之后的 `poll` 不再轮询工具。排空阶段查到 `cancel` 时，返回“已完成但被取消”并带上保存的结果，由外层走 `record_cancelled_tool(&call, output)`，不能返回 `Err(Cancelled)`；保存的是非取消 `Err(err)` 时，出参用 `error_tool_output(&err)`，运行仍按取消收口（ADR-0015 第 2 节）。
- `ToolProgress` 的 `emit` 只做“加锁、合并或追加、取出 `Waker`、出锁后唤醒”，不分配异步任务。组合子在同一临界区内检查队列为空并登记 `Waker`。`noop()` 内部是 `None`，`emit` 直接返回；`from_fn` 直接调用回调，不经过队列。
- `tool-terminal` 的推送节奏放在读协程里：读到字节后先写入捕获缓冲，再交给增量编码器；编码器按截止时间或累计字节决定是否 `emit`。读协程永不等待消费方，`emit` 不阻塞，因此子进程不会因为 UI 慢而写阻塞。
- 签名迁移以机械替换为主（约 70 处调用、17 处实现），预计这部分约 150 行。加上核心逻辑和测试，总 diff 预计约 450 行，略超 400 行上限：签名迁移无法再拆，拆开后中间状态无法编译；新增测试约占一半。审查时按“签名迁移 / 内核 / 终端”三段阅读。
- 涉及文件：`crates/agent-core/src/{ir.rs,spi.rs,lib.rs,runtime.rs}`、`crates/agent-core/tests/{react_loop.rs,ir_capability.rs,manifest.rs}`、`crates/tool-terminal/src/{lib.rs,output.rs}`、`crates/tool-terminal/tests/terminal_integration.rs`、`crates/tool-fs/src/{read.rs,write.rs,edit.rs,list.rs,lib.rs}`、`crates/tool-fs/tests/*.rs`、`crates/{approval-policy,context-budget,storage-sqlite,provider-anthropic,provider-openai-chat,provider-openai-responses}/tests/*.rs`、`src-tauri/src/dto.rs`、`src-tauri/tests/{chat_bridge.rs,providers_and_policy.rs,ipc_contract.rs}`、`docs/architecture/adr/{0015-*.md,README.md}`。

## 待澄清
2026-12-04 人类确认：以下各项全部采纳推荐默认值，已写进行为规格。
- Q1 增量是否落盘？推荐**不落盘**（ADR-0015 第 3 节）：最终输出已经是模型和审计的权威记录。代价是被取消的终端调用在切回会话后只显示“已中止”，看不到取消前的部分输出。如果要保留，需要改 T-026 的取消记录契约，让 `Cancelled` 工具的出参改为“已收到的增量加取消标记”，另立任务。
