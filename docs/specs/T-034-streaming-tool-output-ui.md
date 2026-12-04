---
status: done
updated: 2026-12-04
task: T-034
---

# T-034 工具增量输出：IPC 事件、行级脱敏与时间轴实时显示

## 目标
用户在时间轴中能看到 `terminal_exec` 的输出随命令执行逐行出现。下发给前端的每一行都经过与 Trace 相同的脱敏，强度不弱于对全文整段脱敏；被切到两个分片里的密钥、跨行的 PEM 私钥块和多行引号值也不会泄露。最终输出与 Trace 补上裸 PEM 私钥块的脱敏，实时显示与结束后显示一致。

## 背景与现状
- [T-033](T-033-streaming-tool-output-core.md) 合入后，内核会发出 `AgentEvent::ToolOutputDelta`，但 `src-tauri/src/dto.rs:1081` 的 `project_agent_event` 对它返回 `None`，前端收不到。
- 宿主在 `src-tauri/src/runtime.rs:1742-1751` 的 `run_turn_with_sink` 回调中逐个投影事件，再由 `StreamEmitter`（`runtime.rs:640`）按 `seq` 递增下发。工具出参在投影时经 `ToolOutputDto::redacted` 整段脱敏（`dto.rs:1148`）。
- 共享黄金夹具 `src/test/fixtures/session-ipc-golden.json` 的 `streamEvents` 由 Rust 侧 `ipc_contract.rs:2639` 断言，TS 侧 `src/test/ipc-golden-contract.test.ts:185-219` 断言事件类型列表并归并为步骤。
- 前端 `src/app/App.tsx:1104-1110` 对工具类事件调用 `syncSteps()`，`applyStepEvent`（`src/features/chat/trace-steps.ts:51`）归并为 `TraceStepDto`。终端调用的展开区与输出区由 [T-032](T-032-tool-call-presentation.md) 建立。
- 契约见 [ADR-0015](../architecture/adr/0015-streaming-tool-output-channel.md) 第 5、6 节，以及 [ADR-0011](../architecture/adr/0011-sqlite-persistence-and-trace-timeline-contract.md) 第 4 节的修订标注。

## 范围
- 做：
  - **`src-tauri`**：
    - `ChatStreamEvent::ToolOutputDelta { step_index, tool_use_id, channel: ToolOutputChannelDto, text }`，`ToolOutputChannelDto` 序列化为 `"stdout"`/`"stderr"`；
    - 新模块 `src-tauri/src/stream_redact.rs`，实现 `ToolOutputLineRedactor`：按 `tool_use_id` 和 `channel` 维护行缓冲，只输出完整行，行内调用 `storage_sqlite::redact_text` 与 `redact_sensitive_text`，用抑制态兜住跨行的 PEM 块（行内任意位置出现 `-----BEGIN ` 且含 `PRIVATE KEY`）与敏感键后未闭合的多行引号值（ADR-0015 第 5 节），未结束行超过 8 KiB 时丢弃并输出占位行；
  - **`storage-sqlite`**：`redact_text` 新增裸 PEM 私钥块规则（不跟在敏感键之后的 `-----BEGIN … PRIVATE KEY-----` 至 `-----END … -----` 整块替换为 `[REDACTED]`；块结束于含 END 的行与 BEGIN 后 400 行或 32 KiB 中先到者，不预读上限外的 END，边界与实时抑制态一致且不依赖行前缀或缩进，见 ADR-0015 第 5 节），补单测；导出 `pub fn unclosed_secret_quote(line: &str) -> Option<SecretQuote>` 作为“敏感键后未闭合引号”的唯一判断来源，`stream_redact.rs` 直接调用，不复制敏感键表；实现 PR 同步在 ADR-0008 第 5 节脱敏清单加一条；
    - 在 `run_turn_with_sink` 回调中，`ToolOutputDelta` 先经过行缓冲再投影。收到同一 `tool_use_id` 的 `ToolCallFinished`，或本次运行结束时，清空对应缓冲，不补发残行。
  - **黄金夹具**：`streamEvents` 增加 `tool_output_delta` 样本，至少一条普通行和一条已脱敏行；Rust 与 TS 两端同步断言。
  - **前端**：
    - `src/types/chat.ts` 的 `ChatStreamEvent` 增加 `tool_output_delta`；
    - 定义前端视图层类型 `TimelineToolCall = TraceToolCallDto & { liveOutput?: LiveOutput }`，其中 `LiveOutput` 为 `{ text: string; truncated: boolean }`，只保留尾部 64 KiB。`applyStepEvent` 把增量追加进 `liveOutput`；`tool_call_finished` 时删除 `liveOutput`；`closeRunningSteps` 保留 `liveOutput`；
    - 新增 `createFrameBatcher`，按 `requestAnimationFrame` 合并同一帧内的 `tool_output_delta`，页面不可见或没有 `requestAnimationFrame` 时退回 50 ms 定时器，`run_finished` 前强制刷新；
    - T-032 的 `terminal_exec` 展开区在 `status: "running"` 且有 `liveOutput` 时，在输出区显示实时文本（等宽、限高可滚动、跟随底部）；`truncated` 为真时，顶部显示一行 `text-fg-secondary` 的“仅显示最近 64 KiB 输出”。
  - **E2E**：`e2e/tauri-mock.ts` 支持按时间间隔下发 `tool_output_delta`。
- 不做：
  - 内核与工具侧的任何改动（属于 T-033）。
  - 实时输出落盘、历史回放中的部分输出（见 T-033 待澄清 Q1）。
  - ANSI 颜色转义渲染（终端已注入 `NO_COLOR=1`、`TERM=dumb`，ADR-0012 第 2 节）。
  - 运行态胶囊文字随输出变化（保持 T-032 的 `正在运行 <command>`，避免频繁闪动）。
  - 修改 `TraceToolCallDto` 的 IPC 形状。

## 行为规格
### 宿主行缓冲与脱敏
- 给定同一调用依次收到 `stdout` 增量 `"a\nb"` 和 `"c\n"`，那么依次下发 `text: "a\n"` 和 `text: "bc\n"`。
- 给定增量 `"export API_"` 和 `"KEY=sk-ant-xxxx\n"`，那么下发的那一行中，原始密钥值已被替换为 `[REDACTED]`，原值在任何 `tool_output_delta` 中都不出现。
- 给定连续输入 `-----BEGIN PRIVATE KEY-----`、3 行 base64、`-----END PRIVATE KEY-----`（按任意边界切分），那么这 5 行在下发中合并为一行 `[REDACTED]`，base64 行的内容不出现。
- 给定 `cat .env` 输出 `PRIVATE_KEY="-----BEGIN RSA PRIVATE KEY-----`、若干行 base64、`-----END RSA PRIVATE KEY-----"`（按任意边界切分），那么 base64 行的内容不出现在任何 `tool_output_delta` 中。
- 给定 `password="abc` 换行 `def"`，那么 `abc` 与 `def` 都不出现在任何 `tool_output_delta` 中。
- 给定一行 JSON `"private_key": "-----BEGIN PRIVATE KEY-----\nMIIE...\n-----END PRIVATE KEY-----\n",`（`\n` 为转义字面量）后接 `"client_email": "a@b.c"` 行，那么私钥部分为 `[REDACTED]`，`client_email` 行照常下发。
- 给定一行含 `-----BEGIN PRIVATE KEY-----` 但之后没有 END，后接 420 行普通文本（末行为 `done`），那么 BEGIN 之后 400 行内被抑制，上限之后的行（含 `done`）照常下发，不会吞掉之后的全部输出；`redact_text` 对同一全文替换的行范围与之相同。
- 给定约 110 行的 `-----BEGIN PGP PRIVATE KEY BLOCK-----` 块（按任意边界切分），那么正文与 END 行都不出现在任何 `tool_output_delta`、`tool_call_finished.output` 与 Trace 中。
- 给定残缺 BEGIN 之后 1000 行才出现一个无关的 `-----END PRIVATE KEY-----`，那么实时与最终输出都只替换 BEGIN 后 400 行，之后的行照常显示。
- 给定私钥块以 `file_read` 的 `N| ` 行号前缀、YAML 缩进（`tls_key: |` 下两空格缩进）或 `git diff` 的 `-`/`+` 前缀形式出现，那么正文 base64 子串不出现在任何 `tool_output_delta`、`tool_call_finished.output` 与 Trace 中。
- 给定 `storage-sqlite` 脱敏单测中的任一敏感样本，当在每个字节边界切成两片依次输入行缓冲，那么凡是 `redact_text(全文)` 中已去除的原始秘密子串，都不出现在下发文本的拼接结果中。
- 给定终端最终输出含裸 PEM 私钥块（`cat ~/.ssh/id_rsa`），那么 `tool_call_finished.output` 与 Trace 中该块为 `[REDACTED]`，结束后时间轴不显示私钥原文。
- 给定未结束的行累计超过 8 KiB，那么这部分不下发，改为下发一次 `[实时输出已省略过长行]\n`；之后从下一个换行处恢复正常。
- 给定 `\r\n` 与单独的 `\r`，那么都视为行结束。
- 给定 `stdout` 与 `stderr` 交替到达，那么两个通道各自维护缓冲，下发的 `channel` 与来源一致，同一通道内的顺序不变。
- 给定调用结束时缓冲中有残行 `"tail"`，那么不下发 `"tail"`；`tool_call_finished.output` 照常包含完整输出。
- 给定运行被取消或失败，那么清空该运行的全部缓冲，不再下发 `tool_output_delta`。
- 给定任意 `tool_output_delta`，那么它的 `seq` 与前后事件连续，并且位于同一 `toolUseId` 的 `tool_call_started` 之后；该调用有 `tool_call_finished` 时在其之前，否则（取消、失败）在 `run_finished` 之前。

### 前端
- 给定实时收到 3 个 `tool_output_delta`，然后收到 `tool_call_finished`，那么运行中的展开区按到达顺序显示 3 段文本；结束后显示 T-032 的最终输出视图，`liveOutput` 被删除。
- 给定累计超过 64 KiB 的增量，那么 `liveOutput.text` 只保留最后 64 KiB（不在 UTF-16 代理对中间截断），`truncated` 为 `true`。
- 给定同一帧内到达 500 个 `tool_output_delta`，那么只触发 1 次消息状态更新；`run_finished` 到达时，先同步刷新尚未提交的增量，再收口。
- 给定 `run_finished { outcome: "cancelled" }`，那么被中止的终端调用仍显示已收到的实时文本，状态为 `cancelled`（中性）；切回该会话后，显示历史投影（“已中止”，没有实时文本）。
- 给定后台会话（非当前可见）收到增量，那么照常归并进该会话状态，不抢焦点；切回后可以看到。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `stream_redact.rs` 单测覆盖上述宿主行缓冲规格：密钥跨片、裸 PEM 跨片任意切分、带键前缀的 PEM、同行 JSON 转义 PEM、BEGIN 无 END 时上限后照常下发、约 110 行 PGP 私钥块、上限后才出现的无关 END、行号/缩进/diff 前缀三种私钥块、多行引号值、8 KiB 过长行、`\r` 与 `\r\n`、双通道交错、残行不补发、取消与失败时清空、`seq` 连续，以及按每个字节边界两片切分的性质测试 `line_redaction_is_never_weaker_than_whole_text`（语料含上述三种前缀变体与大 PGP 块，对私钥正文 base64 子串在全文 `redact_text` 与行缓冲拼接结果上分别做绝对断言，不只以 `redact_text` 为参照，并断言两边被替换的行范围一致）；`chat_bridge.rs` 用发增量的 mock 工具跑通全链路（含取消路径无 `tool_call_finished` 时的位置断言），断言事件序与已脱敏文本 | `cargo test -p zach-agent` |
| A1b | `storage-sqlite` 脱敏单测新增：裸 PEM 私钥块整块替换、同行 JSON 转义 PEM、行号/缩进/diff 前缀三种私钥块整块替换、BEGIN 无 END 时上限（400 行或 32 KiB）之后的行照常保留、约 110 行 PGP 私钥块整块替换、上限外的无关 END 不扩大替换范围、`unclosed_secret_quote` 正反例；既有脱敏单测全部继续通过 | `cargo test -p storage-sqlite` |
| A1c | 结构守护：`src-tauri` 测试断言 `src/stream_redact.rs` 源码中不出现敏感键字面量（如 `"password"`、`"client_secret"`、`"api_key"`），强制复用 `storage_sqlite::unclosed_secret_quote` | `cargo test -p zach-agent` |
| A2 | 黄金夹具：`ipc_contract.rs` 断言 `streamEvents` 含 `tool_output_delta`（普通行和脱敏行各一条），字段为 `stepIndex`/`toolUseId`/`channel`/`text`；`ipc-golden-contract.test.ts` 更新事件类型列表断言，并把增量归并进 `liveOutput`；原始密钥值在夹具中不出现 | `cargo test -p zach-agent --test ipc_contract && bun run test -- src/test/ipc-golden-contract.test.ts` |
| A3 | 前端单测：`trace-steps.test.ts` 覆盖追加、64 KiB 尾部截断（含代理对边界）、`tool_call_finished` 清除、`closeRunningSteps` 保留；`frame-batcher.test.ts` 用假定时器覆盖同帧合并、`run_finished` 前强制刷新、无 `requestAnimationFrame` 时退回 50 ms；`StepTimeline.test.tsx` 覆盖运行中显示实时文本与截断提示；`App.test.tsx` 覆盖后台会话增量归并 | `bun run test` |
| A4 | E2E：`e2e/step-timeline.spec.ts` 新增场景：mock 按 200 ms 间隔下发 3 个增量后再结束，断言第一个增量文本在 `tool_call_finished` 之前可见；中途点停止后，仍可见已收到的文本，且工具行为中性 | `bun run test:e2e` |
| A5 | 全量门禁 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && bun run lint && bun run typecheck && bun run build && python harness/bin/hx.py check slop && python harness/bin/hx.py check tests && python harness/bin/hx.py check docs` |
| A6 | 内置浏览器亮/暗双模式截图（`t034-terminal-live-{light,dark}.png`，运行中带实时输出与截断提示），逐条核对 [anti-patterns.md](../design/anti-patterns.md) 第 2 节；运行指示只用 `animate-breathe`；样式只用 [tokens.md](../design/tokens.md) 语义类，`design-guard` 零未豁免报错 | A4 的 Playwright 用例输出截图并人工核对 |

## 设计要点
- 宿主行缓冲放在投影层而不是 `tool-terminal`：M2 插件工具同样走 `ToolOutputDelta`，不能指望第三方工具按行对齐。脱敏属于宿主的职责（ADR-0008 第 5 节、ADR-0011 第 4 节）。
- `ToolOutputLineRedactor` 写成纯同步结构体，不持有 `Channel`，便于单测。`run_turn_with_sink` 回调已经是同步 `FnMut`，直接调用即可，不需要新任务或新锁。
- 前端的 `liveOutput` 不进 IPC 类型：`TraceToolCallDto` 继续由 Rust DTO 与黄金夹具约束，实时字段只存在于 `TimelineToolCall`。
- 帧批处理放在 `App.tsx` 的事件分发处，只对 `tool_output_delta` 生效；其他事件仍按原样立即处理，并且先刷新已排队的增量，保证顺序。
- 涉及 IPC 契约与脱敏安全，实现 PR 须调用 `reviewer` 审查。合入时在 ADR-0011 第 4 节 `ChatStreamEvent` 列表中补上 `tool_output_delta`（本规划已加修订标注，实现 PR 核对）。
- 涉及文件：`crates/storage-sqlite/src/redact.rs`、`docs/architecture/adr/0008-*.md`、`src-tauri/src/{dto.rs,runtime.rs,stream_redact.rs,lib.rs}`、`src-tauri/tests/{ipc_contract.rs,chat_bridge.rs}`、`src/test/fixtures/session-ipc-golden.json`、`src/test/ipc-golden-contract.test.ts`、`src/types/chat.ts`、`src/features/chat/{trace-steps.ts,trace-steps.test.ts,frame-batcher.ts,frame-batcher.test.ts,tool-presenters.tsx,StepTimeline.tsx,StepTimeline.test.tsx}`、`src/app/{App.tsx,App.test.tsx}`、`e2e/{step-timeline.spec.ts,tauri-mock.ts}`。预计 diff 约 400 行。

## 待澄清
2026-12-04 人类确认：以下各项全部采纳推荐默认值，已写进行为规格。
- Q1 时间轴展开时，运行中的终端行是否自动展开详情以显示实时输出？推荐**自动展开**：时间轴已展开说明用户在看过程；完成后保持当前展开状态，不自动收起。胶囊仍默认收敛，不因输出到达而展开（patterns.md 第 4 节“默认收敛”）。
- Q2 实时输出保留头部还是尾部？推荐**尾部 64 KiB**：观察长命令时最新的输出最有用。最终输出仍由工具保留头部 64 KiB（ADR-0012 第 2 节），因此运行中和结束后显示的片段可能不同；结束后以最终输出为准。
