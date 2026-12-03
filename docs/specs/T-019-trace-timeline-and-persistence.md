---
status: done
updated: 2026-12-02
task: T-019
---

# T-019 汇总胶囊与步骤时间轴（含 Trace 全链路落盘与读取）

## 目标
在 `agent-core` 实现单步/工具耗时与显式状态 Trace 落盘、完成 SQLite Schema v2 无损迁移与流/历史统一脱敏投影，并在主画布提供运行态汇总胶囊与按子行展开的结构化步骤时间轴。

## 范围
- **做**：
  - **微内核 Trace 产生、计时与边界规则（`crates/agent-core/`）**：
    - 按 [ADR-0011](../architecture/adr/0011-sqlite-persistence-and-trace-timeline-contract.md) 第 1–2 节与第 4 节扩展 `ir.rs` / `runtime.rs`：新增 `TraceStepStatus`（`completed | cancelled | failed`）；`TurnRequest` 增 `run_id: Option<String>`；`TraceEntry` 增 `run_id: String`、`turn_seq: u64`、`status: TraceStepStatus`、`error: Option<String>`（`id = "{run_id}:step:{step_index}"`，缺省 `run_id` 由进程前缀 `nonce` 与 `AtomicU64` 计数生成跨进程唯一值）；`AgentEvent::ToolCallFinished` 增 `duration_ms`；`StepFinished` 增 `duration_ms`、`usage`、`stop_reason`、`model`（**`StepFinished` 仅在正常完成一步时发射，取消/报错路径不补发，保持 `approval-policy/tests/runtime_integration.rs:773` 与 `react_loop.rs` 顺序测试兼容**）。
    - 在 `AgentRuntime` 用 `std::time::Instant` 测单步及 `Tool::execute` 耗时（均扣除 `ApprovalHandler` 人工等待耗时）；实现多 `User`/空入参 `turn_seq` 规则与防孤儿/防重入写盘（`append_messages` 返回 `Err(CoreError::Cancelled)` 时跳过 `append_traces`，`append_traces` 自身失败不重入写）。同步更新 `tests/ir_capability.rs` 与 `tests/react_loop.rs`。
  - **SQLite Schema v1 → v2 迁移与公共脱敏导出（`crates/storage-sqlite/`）**：
    - 按 [ADR-0011](../architecture/adr/0011-sqlite-persistence-and-trace-timeline-contract.md) 第 2 节升至 `CURRENT_SCHEMA_VERSION = 2`（含 `turn_seq`、`run_id`、`status` 默认 `'completed'`、`error` 及新索引 `idx_traces_session_turn_step`），拒绝 `< 0 || > 2`；`load_traces` 按 `(turn_seq ASC, step_index ASC, created_at_ms ASC, id ASC)` 排序；对 `TraceEntry.error` 执行内联凭据脱敏并公开 `redact_tool_arguments`、`redact_tool_output`、`redact_text` 供 `src-tauri` 复用。
  - **流式扩展事件、行为演进与历史对齐投影（`src-tauri/`）**：
    - `spawn_message_run` 透传 `run_id` 至 `TurnRequest.run_id`；保留测试用 `ChatRuntime::with_tools(Vec<Arc<dyn Tool>>)`（生产默认仍无内置工具）。
    - **行为与契约演进说明（对应 `checks.py` 测试变更核验）**：扩展 `dto.rs` 中 `ChatStreamEvent`（升级 `step_finished`，新增 `tool_call_started`、`tool_call_finished`、`redacted_thinking`；工具入出参与错误经 `storage_sqlite::redact_*` 脱敏），同步更新 `src-tauri/src/dto.rs:294` 注释并演进 `ipc_contract.rs:430`、`chat_bridge.rs:710` 与 `chat_bridge.rs:734`（保留 `sig_opaque_must_not_leak_001`/`signature`/`model_completed` 禁止外，将 `"redacted_thinking"` 标签字面量替换为强校验绝不含 `"opaque"`、`"payload"`、`"item_id"`、`"data"` 与 `"redacted_opaque_must_not_leak_002"` 等结构化密文字段）。
    - 升级 `project_session_detail` 按 [ADR-0011](../architecture/adr/0011-sqlite-persistence-and-trace-timeline-contract.md) 第 4、6 节为 `ChatMessageDto` 填充可选 `usage` 与 `steps: TraceStepDto[]`（按 `run_id` 与 `step_index` 对齐 `Thinking.text`、`hasRedactedThinking` 与 `turn_traces`，处理不等长、部分错误无 `Assistant` 及旧会话兜底，严禁透传 `opaque`）。
  - **折叠原语与按子行展开的步骤时间轴 UI（`src/lib/ui/collapse.tsx`、`src/types/chat.ts`、`src/features/chat/`、`src/app/App.tsx`）**：
    - 新建 `src/lib/ui/collapse.tsx` 与 `src/features/chat/StepTimeline.tsx`（严守 [patterns.md](../design/patterns.md) 第 4 节、[tokens.md](../design/tokens.md) 与 [anti-patterns.md](../design/anti-patterns.md)，不跨 feature import `design-specimen`）。
    - **折叠态胶囊**：`h-8`、`hover:bg-fill-hover rounded-sm`、`tabular-nums`；运行态展示 `6px` `animate-breathe` 点与实时动作；完成态用中性灰 `14px` `ListChecks`（禁绿色徽章）+ `已完成 N 步 · X.Xs · Y tokens` + 旋转 `ChevronRight`。
    - **展开态子行投影规则**：左侧 `border-l border-hairline` 无套框无阴影；1 个 `TraceStepDto` 按需投影为子行（`h-7`）：① 若有 `thinkingText` 或 `hasRedactedThinking` 渲染 1 行推理项（`Lightbulb`，纯密文显示加密占位，展开见推理/Token 详情），若纯文本步无工具亦渲染 1 行模型步；② 每个 `toolCall` 独立占 1 行（`FileText`/`Terminal`/`Search` + 动作目标 + 耗时/呼吸点），点击各自原位展开 `bg-surface-subtle rounded-sm font-mono text-meta max-h-48 overflow-auto` 入出参（脱敏处显示 `"[REDACTED]"`），错误仅该行图标与报错文字切 `text-danger`；③ 若步为 `failed`/`cancelled` 且无错误工具行承接时渲染对应异常/中止状态行。
    - `App.tsx` 实时归并流事件并在收到 `run_finished` 后统一闭合仍处于 `"running"` 的步与工具状态（含中途取消/报错收口）。
- **不做**：
  - 不接入真实沙箱/终端工具（`T-021`/`T-022`）或流内审批卡（`T-023`）；不修改左栏会话 CRUD 契约（`T-018`）。

## 行为规格
- 给定 Schema v1 存量库，当打开 `SqliteStorage` 时在 `BEGIN IMMEDIATE` 中无损迁移至 v2（旧 Trace `status = 'completed'`）且拒绝未来高版本；给定同回合空入参 Step 0 失败后重试以及多轮 `step_index = 0, 1` 工具会话，那么每次重试 `TraceEntry.id` 均不主键冲突且重启恢复后按轮归并绝不跨轮混排。
- 给定运行挂接含 `sk-ant-...`、`ghp_...`、URL 凭据的 mock tool 与 `RedactedThinking` 的模型流（含正常、审批/工具取消、步中途失败场景），那么实时推送含脱敏 `tool_call_*` 与无密文 `redacted_thinking` 占位，取消或报错时均立即收口胶囊与子行动画，不发额外 `StepFinished` 破坏事件序，且 `append_messages` 取消时不产生孤儿 Trace；展开多工具步时每个工具独立一行可分别展开入参/出参，仅错误行切 `text-danger`。
- 给定前后端共享脱敏与 DTO 契约样本，当校验序列化 JSON 时，双端枚举、`isError`/`stopReason`/`status` 字段名精确对齐且无任意 `opaque` 或测试密钥残留。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core` 计时、三路径 Trace、唯一 `TraceEntry.id`、`turn_seq`、防孤儿/防重入与 `storage-sqlite` v1→v2 迁移及 `error` 脱敏测试通过 | `cargo test -p agent-core && cargo test -p storage-sqlite && cargo test -p approval-policy` |
| A2 | `src-tauri` 扩展流事件投影、mock tool 全链路、`chat_bridge` 密文字段黑名单校验、`project_session_detail` 降级与双端黄金 DTO 契约对齐测试通过 | `cargo test -p zach-agent` |
| A3 | 全工作区 Rust 门禁与前端单测（`Collapse`、`StepTimeline` 单步多工具/纯 `RedactedThinking`/错误行/脱敏展示、实时聚合与 `run_finished` 收口及黄金 DTO 解析）、lint、类型检查、无样板构建、E2E 与机械检查通过 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && bun run lint && bun run typecheck && bun run test && bun run build && ! grep -rl "data-design-specimen" dist && bun run test:e2e && python harness/bin/hx.py check slop && python harness/bin/hx.py check tests && python harness/bin/hx.py check docs` |
| A4 | 内置浏览器亮/暗双模式截图核验汇总胶囊（运行与完成态）、时间轴展开（1px 导轨无套框）、多工具/纯加密推理/报错子行与等宽块（含 `[REDACTED]`），逐条核对 [anti-patterns.md](../design/anti-patterns.md) 第 2 节；样式只用 [tokens.md](../design/tokens.md) 语义类，`design-guard` 零未豁免报错 | 1. 浏览器无运行时检查：起 `bun run dev` 访问 `http://127.0.0.1:1420/`；2. 亮/暗双模式时间轴各态：使用 `bun run tauri dev` 或挂载 `e2e/tauri-mock.ts` 的 Playwright 脚本采集截图核验 |

## 设计要点
- 完整契约见 [ADR-0011](../architecture/adr/0011-sqlite-persistence-and-trace-timeline-contract.md)，验收通过后将其状态升为 `accepted`；须先合并 [T-018](T-018-session-list-and-sqlite-persistence.md) 再实施本任务。

## 待澄清
（无）
