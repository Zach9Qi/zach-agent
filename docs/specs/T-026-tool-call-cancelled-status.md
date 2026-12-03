---
status: done
updated: 2026-12-03
task: T-026
---

# T-026 Trace 工具调用显式 cancelled 状态

## 目标
被用户停止打断的工具调用在 Trace、IPC 与时间轴上带显式 `cancelled` 状态，前端不再靠“已取消步骤的最后一个报错工具”推断中止，真实报错后再取消的工具稳定显示为错误。

## 背景与现状
- 内核 `TraceToolRecord`（`crates/agent-core/src/ir.rs:393`）只存 `output` 与 `duration_ms`。工具阶段取消时，`runtime.rs:756`（`before_tool` Hook 期间）、`:888`（审批等待期间）、`:955`（`Tool::execute` 期间）用 `cancelled_tool_output()`（`:1380`，`is_error: true`）记录；`:1009`（工具已执行完、`after_tool` Hook 期间取消）保留真实出参。`:1041` 起的取消收尾为未开始的剩余工具补 `ToolResult`（`is_error: true`）进消息，但不进 Trace。实时流在上述取消路径上都不发 `ToolCallFinished`。
- 宿主 `session_projection.rs:355` `tool_status(is_error)` 只产出 `Completed`/`Error`，`ToolCallStatusDto`（`src-tauri/src/dto.rs:315`）与 TS `ToolCallStatus`（`src/types/chat.ts:94`）均无 `cancelled`。
- 前端 `src/features/chat/trace-steps.ts:112` `isAbortedTool` 判定“步骤 `cancelled` 且工具 `error` 且为本步最后一个工具”即中止；`closeRunningSteps`（`:120`）取消时把 running 工具改为 `error` 并补“已中止”出参；`StepTimeline.tsx:180-190` 据此决定中性色，`:184` 注释已承认契约缺 `cancelled`。
- 已知误判（仅影响配色，说明文字取出参首行）：
  - (a) `runtime.rs:697` 工具间取消检查点：前一个工具真实报错（含审批拒绝、Hook 拒绝、未注册工具，均 `is_error: true`）后用户停止，下一个工具未开始、不入 Trace，前者成为“最后一个工具”被判为中止，显示中性。
  - (b) `runtime.rs:1009` `after_tool` 期间取消且真实出参 `is_error: true` 时同样被判为中止；另外该路径实时流不发 `ToolCallFinished`，实时收口为“已中止”，历史投影却按 `is_error` 显示，前后不一致。
- [ADR-0011](../architecture/adr/0011-sqlite-persistence-and-trace-timeline-contract.md)“备选方案”已否定用文案反推 `cancelled`，步骤层已显式存 `status`；工具层按同一原则补齐。

## 范围
- 做：
  - **内核（`crates/agent-core/`）**：新增 `TraceToolStatus`（`#[serde(rename_all = "snake_case")]`，取值 `Completed | Error | Cancelled`），`TraceToolRecord` 增必填字段 `status: TraceToolStatus`（不加 `serde(default)`），从 `lib.rs` 导出。`runtime.rs:756`、`:888`、`:955`、`:1009` 四处取消记录写 `Cancelled`；其余记录点按出参 `is_error` 写 `Error`/`Completed`。
  - **存储（`crates/storage-sqlite/`）**：`redact_tool_record`（`redact.rs:117`）原样保留 `status`；`tool_calls_json` 随 `TraceToolRecord` 序列化带出 `status`，DDL 与 `CURRENT_SCHEMA_VERSION` 不变。
  - **宿主（`src-tauri/`）**：`ToolCallStatusDto` 增 `Cancelled`；`step_from_trace` 直接映射 `TraceToolRecord.status`，删除 `tool_status(is_error)` 在 Trace 路径上的使用；无 Trace 配对的兜底步骤（`fallback_step`）仍按 `ToolResult.is_error` 映射 `Completed`/`Error`，不产出 `Cancelled`。共享黄金夹具 `src/test/fixtures/session-ipc-golden.json` 增加一个 `cancelled` 工具样本。
  - **前端（`src/types/chat.ts`、`src/features/chat/`）**：`ToolCallStatus` 增 `"cancelled"`；`closeRunningSteps` 在 `outcome === "cancelled"` 时把 running 工具改为 `cancelled` 且不补出参；删除 `isAbortedTool`；`ToolRow` 按 `call.status` 渲染；`buildTimelineRows` 补异常行规则按步骤状态区分承接者（见行为规格）。
  - 同步修订 ADR-0011 第 1、4、6 节与“如何机械地守住”（本规划 PR 已完成，实现 PR 只需核对）。
- 不做：
  - 不改发给模型的 IR：`before_tool`、审批等待、`Tool::execute` 三处取消的 `cancelled_tool_output()` 与 `:1041` 收尾补齐的未开始工具，其 `ContentBlock::ToolResult.is_error` 仍为 `true`（provider 协议要求每个 `tool_use` 有配对结果）；`after_tool` 期间取消仍原样发送工具真实出参（含原始 `is_error`，`runtime.rs:1012`，由 `react_loop.rs:2908-2914` 锁定）；`TOOL_CANCELLED_TEXT` 文案不变。
  - 不把 `:1041` 收尾时未开始的剩余工具写入 Trace，实时流也不为它们补事件。
  - 不新增或改变 `AgentEvent` / `ChatStreamEvent` 事件及顺序（取消路径仍不发 `ToolCallFinished`、不补发 `StepFinished`，见 ADR-0011 第 4 节）。
  - 不改 `TraceStepStatus` 及步骤级逻辑；不改 `failed` 收口行为（running 工具仍改 `error` 并写运行错误出参）。
  - 按 AGENTS.md“发布前不做兼容”：不为缺 `status` 的旧 `tool_calls_json` 写默认值、迁移或兜底，也不从出参文案反推状态。

## 行为规格
### 内核 Trace
- 给定工具在 `before_tool` Hook、审批等待或 `Tool::execute` 期间被取消，当本步写入取消 Trace，那么该工具记录 `status: Cancelled`，出参为 `cancelled_tool_output()`，耗时口径不变（前两处 `0`，执行期间为已执行毫秒数）。
- 给定工具已执行完、`after_tool` Hook 期间被取消，那么该工具记录 `status: Cancelled`，出参保留工具真实输出（含其 `is_error`），耗时为执行耗时。
- 给定本步工具 A 返回 `is_error: true`（工具报错、审批拒绝、Hook 拒绝、未注册或未配置审批处理器），之后在工具间检查点（`runtime.rs:697`）取消，那么 A 记录 `status: Error`，未开始的工具 B 不出现在 `TraceEntry.tool_calls`，步骤 `status: Cancelled`。
- 给定正常执行完的工具，那么 `is_error: false` 记 `Completed`、`true` 记 `Error`；步骤因工具执行或 Hook 报错 `Failed` 时，该工具按出参 `is_error` 记录，不记 `Cancelled`。
- 给定 `before_tool`、审批等待或 `Tool::execute` 期间取消，那么同步落盘的 `Role::Tool` 消息中该工具与未开始工具的 `ToolResult.is_error` 仍为 `true`；给定 `after_tool` 期间取消，那么该工具的 `ToolResult` 为真实出参、`is_error` 保持工具原值（`false` 或 `true`），未开始工具仍为 `true`。`TraceToolRecord.status` 与消息中的 `is_error` 相互独立。

### 存储
- 给定含 `Cancelled` 工具的 `TraceEntry`，当 `append_traces` 后 `load_traces`，那么 `status` 原样往返，脱敏不改变 `status`。
- 给定 `tool_calls_json` 中工具记录缺 `status` 字段，当 `load_traces`，那么返回 `CoreError::Storage`（不默认补值）。

### 宿主投影
- 给定 Trace 工具记录 `status` 为 `Completed`/`Error`/`Cancelled`，当 `get_session_detail` 投影，那么 `TraceToolCallDto.status` 分别为 `"completed"`/`"error"`/`"cancelled"`，与出参 `isError` 无关。
- 给定无 Trace 配对的兜底步骤，那么工具状态仅取 `"completed"`/`"error"`，即使出参文本等于取消文案也不输出 `"cancelled"`。

### 前端
- 给定实时流中工具处于 `running` 时收到 `run_finished { outcome: "cancelled" }`，当 `closeRunningSteps`，那么该工具变 `cancelled`、`output` 保持原值（未收到出参时为 `undefined`），已结束的工具状态不变。
- 给定 `outcome: "failed"`，行为与现状相同：running 工具变 `error`，出参写运行错误文案。
- 给定步骤内工具 `status: "error"`（无论步骤是否 `cancelled`），那么工具行图标与说明为 danger，说明取出参首行。
- 给定工具 `status: "cancelled"`，那么工具行中性显示（不出现 `text-danger`），说明固定为“已中止”；展开区出参有值时显示出参，无值时显示“已中止”。
- 给定步骤 `failed` 且无 `error` 工具行，或步骤 `cancelled` 且无 `cancelled` 工具行，那么补 1 行异常/中止行；误判场景 (a) 由此显示为“A 行 danger + 中性‘已中止’行”。
- 给定历史投影与实时收口对同一场景（(a)、(b)、执行中取消），那么切回会话后各工具行状态与实时收口时一致。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 内核测试覆盖四处取消记录 `Cancelled`，其中 `after_tool` 路径分别用真实出参 `is_error: false` 与 `is_error: true`（误判场景 (b)）两个用例，均记 `Cancelled` 且保留真实出参与原始 `is_error`；误判场景 (a) 前一工具记 `Error` 且后续工具不入 Trace；`Failed` 步工具不记 `Cancelled`；前三处取消路径与未开始工具的 `ToolResult.is_error` 为 `true`；`approval-policy` 集成测试同步通过 | `cargo test -p agent-core && cargo test -p approval-policy` |
| A2 | 存储测试覆盖工具 `status` 往返、脱敏保留 `status`、缺 `status` 的 `tool_calls_json` 读取返回 `Storage` 错误 | `cargo test -p storage-sqlite` |
| A3 | 宿主测试覆盖三种工具状态投影、兜底步骤不产出 `cancelled`、黄金夹具含 `cancelled` 工具且双端序列化一致（`ipc_contract`），`chat_bridge` mock tool 取消全链路历史状态为 `cancelled` | `cargo test -p zach-agent` |
| A4 | 前端单测覆盖：`closeRunningSteps` 取消/失败收口；`buildTimelineRows` 按步骤状态补行；`ToolRow` 在已取消步骤中 `error` 工具为 danger；`status: "cancelled"` 且带 `isError: true` 出参时说明固定为“已中止”（不取出参首行）、无 `text-danger`、展开区显示真实出参；`status: "cancelled"` 且 `output` 为 `undefined` 时展开区显示“已中止”；`src/test/ipc-golden-contract.test.ts` 解析并断言黄金夹具中的 `cancelled` 工具样本；`isAbortedTool` 已删除 | `bun run test && ! grep -rn "isAbortedTool" src e2e` |
| A5 | E2E：保留现有“执行中停止”场景（工具行中性、“已中止”可见、时间轴无 `text-danger`），并展开该 `cancelled` 工具行断言展开区显示“已中止”；新增“工具 `isError` 结束后停止”场景（该工具行为 `text-danger`，另有中性“已中止”行） | `bun run test:e2e` |
| A6 | 全量门禁 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && bun run lint && bun run typecheck && bun run build && python harness/bin/hx.py check slop && python harness/bin/hx.py check tests && python harness/bin/hx.py check docs` |
| A7 | 内置浏览器亮/暗双模式截图核验时间轴两个场景（执行中停止、报错后停止），逐条核对 [anti-patterns.md](../design/anti-patterns.md) 第 2 节；样式只用 [tokens.md](../design/tokens.md) 语义类，`design-guard` 零未豁免报错 | 挂载 `e2e/tauri-mock.ts` 的 Playwright 用例输出 `t026-*-{light,dark}.png` 截图并人工核对 |

## 设计要点
- 契约变更见 [ADR-0011](../architecture/adr/0011-sqlite-persistence-and-trace-timeline-contract.md) 第 1 节“工具调用状态”、第 4 节 `TraceToolCallDto` 与第 6 节投影规则（2026-12-03 修订）。涉及 IPC 契约与持久化格式，实现 PR 须调用 `reviewer` 审查。
- 已定决策与理由：
  - `after_tool` 期间取消记 `Cancelled` 而非按 `is_error`：该路径实时流不发 `ToolCallFinished`，前端只能按取消收口；记 `Cancelled` 使实时与历史一致，且不需改事件序。真实出参保留在 `output`，副作用仍可在展开区审计。
  - 前端取消收口不再补“已中止”出参：状态已由 `status` 表达，出参只承载工具或内核真实返回；`ABORTED_TOOL_TEXT` 仅作说明与空出参占位文案。
  - 实时侧仍以“`run_finished` 为 `cancelled` 时仍在 running 的工具”识别被打断工具，这依赖 [T-009](T-009-react-loop.md) 规定的 M1 串行执行工具；引入并行工具执行时须改为事件携带状态。
  - `CURRENT_SCHEMA_VERSION` 保持 `2`：DDL 不变，`status` 只进入 `tool_calls_json`。生产运行时在 T-024 前不注册内置工具（`src-tauri/src/runtime.rs:601` 默认 `Vec::new()`），现有本地库的 `tool_calls_json` 只有 `[]`；若开发库含旧工具记录，读取报 `Storage` 错误，按红线删除本地库重建。
- 测试只能加强：以下既有断言随契约变更须等量替换，每条原断言须有对应的状态断言（`closeRunningSteps` 结果的 `status`、`buildTimelineRows` 行种类、`ToolRow` 配色或投影 `status`），断言总数不得净减：
  - `src/features/chat/trace-steps.test.ts:125-168`（`isAbortedTool` 相关）与 `:268-282`（已取消步骤中 `error` 工具不补 `abnormal` 行，改为补中性中止行）；
  - `src/features/chat/StepTimeline.test.tsx:204-235`（已取消步骤中 `error` 工具中性显示，改为 danger，中性断言移到 `cancelled` 工具用例）；
  - `src-tauri/tests/chat_bridge.rs:2659`（取消全链路历史工具状态由 `Error` 改为 `Cancelled`）。
  - `e2e/step-timeline.spec.ts:209-221` 的中止场景断言保留，只改取消后出参展开内容相关的断言（如有）。
- 涉及文件：`crates/agent-core/src/{ir.rs,lib.rs,runtime.rs}`、`crates/agent-core/tests/{react_loop.rs,ir_capability.rs}`、`crates/storage-sqlite/src/{redact.rs,lib.rs}` 与测试、`src-tauri/src/{dto.rs,session_projection.rs}`、`src-tauri/tests/{ipc_contract.rs,chat_bridge.rs}`、`src/test/fixtures/session-ipc-golden.json`、`src/test/ipc-golden-contract.test.ts`、`src/types/chat.ts`、`src/features/chat/{trace-steps.ts,StepTimeline.tsx}` 与测试、`e2e/step-timeline.spec.ts`。预计 diff 约 350 行。

## 待澄清
无。
