---
status: accepted
updated: 2026-12-04
---

# ADR-0015 工具执行期增量输出通道契约

## 背景

- `Tool::execute`（`crates/agent-core/src/spi.rs:100`）只返回一次最终 `ToolOutput`；`AgentEvent`（`crates/agent-core/src/ir.rs:334`）在工具阶段只有 `ToolCallStarted` 与 `ToolCallFinished`。运行时在 `runtime.rs:959-960` 以 `race_cancel(&cancel, tool.execute(..))` 整体等待，期间不向外发任何事件。
- `terminal_exec`（`crates/tool-terminal/src/lib.rs:131`）已用两个 `StreamCollector`（`output.rs:79`）并发边读边存 `stdout`/`stderr`，但只在进程退出后合并成一段文本返回。`cargo test` 这类 30 秒以上的命令，在退出前用户看不到任何输出。
- M2 的 `@zach-agent/plugin-sdk`（[vision](../../product/vision.md) 里程碑表 M2 行）会把 Tool 接口开放给 TypeScript 插件。增量输出要是等 SDK 定型后再加，就得同时改 Rust SPI、`ts-plugin-host` 协议和已发布的 SDK 类型。现在首个正式版本前改，可以按 AGENTS.md“发布前不做兼容”直接破坏性修改。
- 本 ADR 演进 [ADR-0007](0007-protocol-agnostic-ir-and-plugin-spi.md) 第 3 节（`Tool` 签名与 `AgentEvent` 列表）、[ADR-0011](0011-sqlite-persistence-and-trace-timeline-contract.md) 第 4 节（`ChatStreamEvent` 列表）与 [ADR-0012](0012-builtin-tools-session-workspace-and-in-stream-approval.md) 第 2 节（终端输出采集），不替代其中任何一份；三份 ADR 中的对应条目已加指向本 ADR 的修订标注。内核与工具侧由 [T-033](../../specs/T-033-streaming-tool-output-core.md) 落地，宿主投影与前端由 [T-034](../../specs/T-034-streaming-tool-output-ui.md) 落地。

## 决策

### 1. Tool SPI：`execute` 增加非阻塞进度句柄（`agent-core`）

- 新增类型（`ir.rs`，`Serialize`/`Deserialize`，`rename_all = "snake_case"`）：
  - `ToolOutputChannel { Stdout, Stderr }`：非终端工具一律用 `Stdout`。
  - `ToolOutputDelta { channel: ToolOutputChannel, text: String }`：`text` 必须是完整的 UTF-8 字符序列，工具负责不在多字节字符中间切分。
- 新增 `ToolProgress`（`spi.rs`，`Clone + Send + Sync`，手写 `Debug`）：
  - `fn emit(&self, delta: ToolOutputDelta)`：同步、不阻塞、不返回错误。`execute` 返回之后或调用被取消之后再调用 `emit`，一律是空操作。
  - `fn noop() -> Self`：不连接任何消费者的句柄，供工具单测和直接调用 `execute` 的地方使用。
  - `fn from_fn(f: impl Fn(ToolOutputDelta) + Send + Sync + 'static) -> Self`：把每个增量交给回调，供工具 crate 的测试记录增量内容与到达时间（例如 `terminal_integration.rs` 断言首个增量早于进程退出）。
  - 内部只用 `std`（`Arc<Mutex<..>>` 与 `Waker` 槽位），不引入任何新依赖，守住 ADR-0007 第 4 节的依赖边界。
  - 防丢唤醒：运行时一侧“检查队列为空”与“登记 `Waker`”必须在同一临界区内完成；`emit` 在锁内入队并取出已登记的 `Waker`，出锁后再 `wake`。这与 ADR-0007 对 `CancelFuture` 的二次复查要求同理：终端工具从 `tokio::spawn` 的读协程跨线程 `emit`，而工具 Future 本身可能在进程退出前一直不自唤醒，丢一次唤醒就等于整条命令期间不显示输出。
- `Tool::execute` 改为 `execute(&self, call: ToolCallContext, cancel: CancelToken, progress: ToolProgress) -> BoxFuture<'_, Result<ToolOutput, CoreError>>`，返回类型和语义不变：最终 `ToolOutput` 仍是发给模型、写进 Trace、交给 `Hook::after_tool` 的唯一结果。不提供旧签名、默认方法或适配层。
- `ToolCallContext` 不加字段：它派生了 `Serialize`/`PartialEq`，也会传给 Hook，不应承载运行期句柄。

### 2. 新事件 `AgentEvent::ToolOutputDelta` 与事件顺序

- `AgentEvent::ToolOutputDelta { session_id, step_index, tool_use_id, channel: ToolOutputChannel, text: String }`，经 `emit_event` 发出，因此 `Hook::on_event` 也会收到。
- 同一 `tool_use_id` 的增量位置：在 `ToolCallStarted`（及可选的 `ApprovalRequested` → `ApprovalResolved { approved: true }`）之后；该调用有 `ToolCallFinished` 时位于其之前，没有时（取消、`execute` 返回 `Err`）位于本次运行的 `RunFinished` 之前。增量只会在 `Tool::execute` 运行期间及其返回后、`after_tool` 之前的排空阶段出现，不会出现在审批挂起期间。
- 运行时驱动方式：`execute` 的 Future 与进度队列放在同一个手写 `poll` 组合子里一起轮询（写法同 `race_cancel`，`runtime.rs:1630`）。队列非空就取出全部增量，由外层循环逐条 `emit_event(..).await`，**每发一条之前都检查 `cancel`**，再接着轮询工具；工具返回后先把剩余增量全部发完，再进入 `after_tool` 与 `ToolCallFinished`。
- 工具 Future 一旦返回，组合子先把结果（`Ok` 或 `Err`）保存下来，再进入排空阶段。排空阶段检测到取消不得把已保存的结果替换成 `Err(Cancelled)`，处理方式见下文“取消”。
- 进度队列的两条内核上限，防止 M2 插件工具或宿主异常时内存无界增长：
  - 入队时，相邻同 `channel` 的增量拼接成一条，因此队列长度不超过通道切换次数；
  - 单次调用中排队未发出的文本超过 `256 KiB` 后，新增量直接丢弃。只影响实时显示，最终 `ToolOutput` 不受影响。
- 取消分两种情况，两者都立即丢弃队列中尚未发出的增量、关闭句柄，此后不再发该调用的 `ToolOutputDelta`，也不发 `ToolCallFinished`，Trace 记 `TraceToolStatus::Cancelled`（ADR-0011 第 1 节，`T-026`）：
  - 工具尚未返回：丢弃工具 Future（保持 `ProcessTreeGuard` 的 `Drop` 清理语义），出参为内核取消文案 `cancelled_tool_output()`，与现状一致。
  - 工具已返回、处于排空阶段：沿用现有“工具已执行完毕则保留真实输出”的取消路径（`runtime.rs:1019-1025`），以保存下来的真实输出调用 `record_cancelled_tool` 并写入 `ToolResult`。否则像 `git commit` 这类已产生副作用的命令会被记成“已取消”，下一轮模型会误判提交没有发生。保存的结果是非取消的 `Err(err)` 时，以 `error_tool_output(&err)` 作为出参调用 `record_cancelled_tool`，运行按用户取消收口（`RunFinished(Cancelled)`），不走 `finish_failed`，也保留错误原因。
- 失败：`execute` 返回非取消的 `Err` 时，先发完已入队的增量，再走现有 `finish_failed` 路径。

### 3. 持久化与模型可见性

- 增量只用于界面实时显示：不写进 `TraceEntry`、`StoredMessage` 或发给模型的 `ToolResult`，也不传给 `after_tool`。Trace 和 Schema 都不变（`CURRENT_SCHEMA_VERSION` 维持现值）。
- 后果：切回会话后，历史时间轴只显示最终输出；被取消的终端调用只显示“已中止”，取消前的实时输出不保留（见“后果”）。

### 4. 受控终端：边读边推（`tool-terminal`）

- `StreamCollector` 读到数据时，同时做两件事：写入现有捕获缓冲（单流 `128 KiB`），以及把新字节交给增量编码器。增量编码器按 UTF-8 边界切分，残缺的尾部字节留到下一块再发；遇到非法 UTF-8 时按 `from_utf8_lossy` 替换后发出。
- 合并节奏：每个流最多每 `50 ms` 发一次，或者待发内容达到 `8 KiB` 时立即发。进程退出、超时或排空宽限到期时，把剩余内容一次发完。
- 单流累计已发出字节达到 `MAX_STREAM_CAPTURE_BYTES`（`128 KiB`）后，不再为该流发增量；管道仍照常排空，不让子进程阻塞在写操作上。
- 以下语义不变：64 KiB 最终合并截断与 `[输出已截断：丢弃了 N 字节]`、超时头 `timeout: …`、`exit_code: N` 与 `terminated_by_signal: N`、`ProcessTreeGuard` 的取消与 `disarm` 时序、敏感环境变量过滤、执行期高危命令与 `cwd` 防御。
- `tool-fs` 的四个工具只改签名，不发增量（单次输出 ≤ 64 KiB，执行时间很短）。

### 5. 宿主投影与脱敏（`src-tauri`）

- `ChatStreamEvent::ToolOutputDelta { stepIndex, toolUseId, channel: "stdout" | "stderr", text }`，继续沿用 `ChatStreamEnvelope` 的 `seq` 连续编号。
- 分片会把密钥切开，比如 `api_` 和 `key=sk-…` 落在两个增量里，逐片脱敏就会漏掉。因此宿主按 `(tool_use_id, channel)` 分别维护行缓冲，两个通道互不拼接：
  - 只下发完整行（以 `\n`、`\r\n` 或单独的 `\r` 结尾），每行经 `storage_sqlite::redact_text` 与 `redact_sensitive_text` 处理后再下发；
  - 跨行结构用抑制态兜住，抑制期间的行一律不下发，结束时以一行 `[REDACTED]` 代替：
    - 一行中**任意位置**出现 `-----BEGIN ` 且该行含 `PRIVATE KEY`（含 `PGP PRIVATE KEY BLOCK`）、同一行内没有对应的 `-----END `，即进入抑制态。该行 `-----BEGIN` 之前的部分照常脱敏下发，因此 `PRIVATE_KEY="-----BEGIN RSA PRIVATE KEY-----` 这类带键前缀的块也会被抑制。同一行内 BEGIN…END 都出现（如 JSON 里用 `\n` 转义的 `private_key`）时由 `redact_text` 行内替换，不进入抑制态；
    - PEM 抑制态在遇到含 `-----END ` 的行时结束（该行一并抑制）。块边界不依赖行内容格式：工具输出里的私钥正文常带行号（`tool-fs` 的 `N| ` 前缀，`read.rs:274`）、缩进（YAML `tls_key: |`）或 diff 的 `-`/`+` 前缀，按“首条非 base64 行”截止会让正文泄露。块结束于“含 END 的行”与“上限”中先到者：BEGIN 行之后满 `400` 行或累计 `32 KiB` 即结束抑制，上限之后的行照常脱敏下发。上限明显高于真实私钥体积：RSA-4096 PEM 约 51 行，RSA-4096 PGP 主密钥加子密钥导出约 105–110 行（约 6.7 KiB），RSA-8192 约翻倍，加 `N| ` 前缀后仍在上限内。没有 END 的残缺 BEGIN（例如 `grep "PRIVATE KEY"` 的结果）因此最多吞掉上限内的输出，不会吞掉之后的全部输出；
    - 敏感键后紧跟的引号值在本行未闭合（`password="abc` 换行 `def"`），即进入抑制态，直到出现闭合同种引号的行为止。是否“敏感键后未闭合引号”由 `storage-sqlite` 导出的单一判断函数（如 `pub fn unclosed_secret_quote(line: &str) -> Option<char>`）给出，`src-tauri` 不复制敏感键表，避免两份表各自演进；
  - 未结束的行超过 `8 KiB` 时丢弃，改为下发一行 `[实时输出已省略过长行]`；
  - 收到该调用的 `ToolCallFinished` 或本次运行的 `RunFinished` 时清空缓冲与抑制态，不补发残行，完整内容以最终输出为准。
- 行缓冲脱敏的强度不得弱于整段 `redact_text`：凡是 `redact_text(全文)` 中不再出现的原始秘密子串，在把全文按任意字节边界切成两片、经行缓冲下发后的拼接结果中也不得出现（性质测试，见“如何机械地守住”）。
- 最终输出与 Trace 共用的 `storage_sqlite::redact_text` 补一条规则：不跟在敏感键之后的裸 PEM 私钥块（`-----BEGIN … PRIVATE KEY-----` 到 `-----END … -----`）同样整块替换为 `[REDACTED]`；块的边界与上文抑制态**完全一致**：结束于“含 END 的行”与“BEGIN 后 400 行或 32 KiB”中先到者，不预读上限之外的 END，因此实时与最终两条路径替换的行范围相同，也不会把残缺 BEGIN 与几千行之后的无关 END 之间的内容整段替换；不依赖行前缀或缩进格式。现状只在敏感键之后处理 PEM（`crates/storage-sqlite/src/redact.rs:773`），`cat ~/.ssh/id_rsa` 的最终输出会原样进时间轴和 Trace；不补的话，实时侧打了码，`tool_call_finished` 到达后又被最终输出原文替换。这一条属于 [ADR-0008](0008-sqlite-storage-schema-and-trace-redaction.md) 第 5 节脱敏清单的加强，其余规则不变。

### 6. 前端

- 实时缓冲是前端视图层的字段，不属于 IPC DTO，`TraceToolCallDto` 的形状不变。每个调用的缓冲只保留最近 `64 KiB`。收到 `tool_call_finished` 后，由最终输出替换实时缓冲。`run_finished` 为 `cancelled`/`failed` 时，当前视图保留已收到的实时文本。
- `tool_output_delta` 按每帧批量合并：同一帧内的多个增量合成一次状态更新。不允许每个增量触发一次 `setState`。

## 备选方案与放弃原因

- **`execute` 改为返回 `BoxStream<Item = ToolEvent>`，最后一项是最终输出**：和 `ModelProvider::stream` 写法一致，但要新增“流必须恰好以一个 Output 结束”“Output 之后不得再有 Progress”等不变式，每个不流式的工具都得包一层流。最终输出和 Trace、`after_tool`、`ToolResult` 的关系也得重新规定。进度句柄方案保持返回类型不变，改动集中在一个参数上。
- **保留 `execute`，另加带默认实现的 `execute_streaming`**：同一能力有两个入口，实现方可能只覆盖其中一个，宿主和 SDK 也得说明调用哪一个，这实际上就是兼容层。按“发布前不做兼容”放弃。
- **把进度句柄放进 `ToolCallContext`**：会破坏它的 `Serialize`/`PartialEq` 派生，句柄还会随上下文传进 Hook。
- **在 `agent-core` 用 `tokio::sync::mpsc` 或 `futures-channel`**：违反 ADR-0007 第 4 节的依赖边界。`tokio` 被明确禁止，`futures-channel` 不在白名单里。`std` 的 `Mutex` 加 `Waker` 槽位已经够用。
- **增量写进 Trace**：每次调用最多多存 256 KiB 冗余文本（两路各 128 KiB），而最终输出已经是给模型和审计用的权威记录。代价是取消后，历史里看不到取消前的部分输出。
- **宿主逐片脱敏、不做行缓冲**：上面已说明，密钥会被分片切开而漏掉。
- **只在前端节流、工具侧不合并**：每读一次 `8 KiB` 就要经过一次内核事件、一次 Hook 和一次 IPC。`cargo build` 这类输出量大的命令会产生几千次 IPC。

## 后果（好的和坏的）

- **好**：长命令边跑边显示输出，用户可以早点判断是否停止。M2 SDK 可以直接把 `progress.emit` 映射成 TS 的 `ctx.emit()`，不用再改 SPI。最终输出、Trace、审批与取消语义都不变。
- **坏**：全部 `Tool` 实现和测试调用点都要改签名，共 17 处 `impl Tool`、约 70 处工具 `.execute(` 调用（2026-12-04 用 `rg "impl Tool for" crates src-tauri` 与 `rg "\.execute\(" crates src-tauri` 计数，后者已排除 SQLite 连接调用）。实时显示和历史回放不完全一致：被取消的终端调用，在切回会话后只显示“已中止”。宿主行缓冲会让没有换行的输出（比如不换行的提示符）等到进程结束才显示。

## 如何机械地守住这个决策

- `crates/agent-core/tests/react_loop.rs`：锁定增量位于 `ToolCallStarted` 之后、`ToolCallFinished`（无则 `RunFinished`）之前；取消后不再出现增量；排空阶段取消保留真实输出；批量发送中途取消即停发；跨线程 `emit` 能唤醒运行时；增量不进 Trace 和消息；相邻同通道合并；超过 256 KiB 后丢弃；`execute` 返回后再 `emit` 是空操作。
- `crates/agent-core/tests/manifest.rs`（现有）继续断言 `agent-core` 的依赖闭包里没有 `tokio*`。
- `crates/tool-terminal/tests/terminal_integration.rs`：锁定进程退出前就能收到首个增量；增量不切开 UTF-8 多字节字符；超过单流上限后停止发增量，最终输出逐字节不变；流式进行中取消，能清理进程树且不再发增量。
- `src-tauri/tests/ipc_contract.rs` 与 `src/test/ipc-golden-contract.test.ts`：共享黄金夹具中的 `streamEvents` 含 `tool_output_delta` 样本，并断言跨行密钥与 PEM 块已脱敏。
- `src-tauri/src/stream_redact.rs` 性质测试：复用 `storage-sqlite` 脱敏单测的敏感样本，在每个字节边界切成两片输入行缓冲，断言 `redact_text(全文)` 已去除的秘密子串不出现在拼接后的增量中。参照实现可能与被测实现一起退化，因此语料中的私钥块样本另外标注正文 base64 子串，对“全文 `redact_text`”与“行缓冲拼接结果”分别做绝对断言（子串不得出现）；语料包含 `N| ` 行号前缀、缩进 YAML、diff `-`/`+` 前缀三种变体，约 110 行的 PGP 私钥块，以及“BEGIN 缺 END、超过上限后才出现无关 END”的样本；同一份语料同时驱动行缓冲与 `redact_text`，另断言两边被替换的行范围一致，防止实时与最终边界分叉。
- `crates/storage-sqlite` 脱敏单测：裸 PEM 私钥块整块替换，含上述三种前缀变体，以及 BEGIN 无 END 时上限（400 行或 32 KiB）之后的行照常保留。
- 前端单测锁定按帧批量合并与 64 KiB 尾部缓冲。
