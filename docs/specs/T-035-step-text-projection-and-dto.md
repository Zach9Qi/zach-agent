---
status: todo
updated: 2026-12-06
task: T-035
---

# T-035 按步聚合的步骤正文 DTO 与历史投影契约

## 目标
在零改动 `agent-core` 与 SQLite Schema 的前提下，让 `TraceStepDto` 携带每一步对应的助手文本 `text`，使历史会话详情投影准确还原多步回合中每一步的中间正文、多文本块拼接与重试归属，并通过双端黄金夹具锁定契约。

## 背景与现状
- `src-tauri/src/dto.rs:840-859` 的 `TraceStepDto` 目前只有 `thinking_text`、`has_redacted_thinking`、`tool_calls`、`error` 等字段，缺少单步正文。
- `src-tauri/src/session_projection.rs:152-197` 的 `project_assistant_turn` 把回合内所有 `Role::Assistant` 消息的非空 `ContentBlock::Text` 以 `"\n\n"` 拼入 `ChatMessageDto.content`，前端无法区分哪段文字属于哪一步。
- 契约见 [ADR-0017](../architecture/adr/0017-step-aggregated-turn-timeline.md) 第 1 节（`proposed`，随 [T-036](T-036-step-aggregated-timeline-ui.md) 整套合入转为 `accepted`）。

## 范围
- 做：
  - **`src-tauri/src/dto.rs` 与 `src/types/chat.ts`**：`TraceStepDto` 新增可选字段 `text?: string`（Rust：`#[serde(default, skip_serializing_if = "Option::is_none")] pub text: Option<String>`）；空文本或无文本时省略该字段，绝不序列化 `""`。
  - **`src-tauri/src/session_projection.rs`**：
    - `step_from_trace` 从已配对的 `Assistant` 消息提取非空 `ContentBlock::Text` 块，按块序以 `"\n\n"` 连接写入 `TraceStepDto.text`（全空或未配对时为 `None`）；
    - `fallback_step` 同步提取 `text`；当 `steps` 已非空且未配对尾部 `Assistant` 消息含非空正文时，即便无推理与工具也合成 `fallback_step` 承载 `text`（单条纯文本且无 `TraceEntry` 的回合仍不合成步骤，保持 `steps: []`）；
    - 保持脱敏边界统一：`TraceStepDto.text` 与 `ChatMessageDto.content` 均不经过 `storage_sqlite::redact_text`，同时 `thinkingText`、`toolCalls`（`arguments`/`output`）与 `error` 维持既有 `redact_*` 脱敏防线。
  - **共享黄金夹具与双端契约测试**：更新 `src/test/fixtures/session-ipc-golden.json`、`src-tauri/tests/ipc_contract.rs`、`src-tauri/tests/chat_bridge.rs` 与 `src/test/ipc-golden-contract.test.ts`。因 `fallback_step` 行为演进，`ipc_contract.rs:1680-1685` 原先断言“纯文本 `m-a2` 不合成兜底步骤”需等量升级为断言 `fallback.len() == 2` 且 `fallback[1].text == Some("已核验完成，未发现异常。")`（断言数只增不减）。
- 不做：
  - 修改 `crates/agent-core/`、`crates/storage-sqlite/` 或 SQLite Schema。
  - 前端 UI 渲染、流式 `text_delta` 按步归并与审批卡归位（属于 [T-036](T-036-step-aggregated-timeline-ui.md)）。
  - 旧版双字段兼容层（发布前不做兼容，直接演进 `TraceStepDto` 与黄金夹具）。

## 行为规格
- 给定回合含 2 步且均有配对 `TraceEntry`：Step 0 为 `Thinking("先看")` + `Text("正在检查。")` + `ToolUse(tu-1)`，Step 1 为 `Text("检查完成。")`，那么 `project_session_detail` 输出 `steps[0].text === "正在检查。"`、`steps[1].text === "检查完成。"` 且 `message.content === "正在检查。\n\n检查完成。"`。
- 给定单步 `Assistant` 消息含 `[Text(""), Text("第一段"), ToolUse(...), Text("第二段")]`，那么该步 `text === "第一段\n\n第二段"`（跳过空块，非空块按序用 `"\n\n"` 连接）。
- 给定同回合首次运行 Step 0 在模型阶段或首个工具阶段失败（`stop_reason == None` 或首工具未落盘、`text` 未生成），同回合重试运行成功，那么失败的 `TraceEntry` 的 `text` 为 `None`（不偷取重试消息的正文），重试成功步正常携带 `text`。
- 给定单步纯文本问答（1 条 `TraceEntry`、`tool_calls` 为空、`Text("答案")`），那么 `steps` 长度为 1，`steps[0].text === "答案"` 且 `steps[0].toolCalls` 为空。
- 给定助手 `ContentBlock::Text` 含示例代码 `"Authorization: Bearer example_token"` 与 `"{\"api_key\": \"demo\"}"`，而同回合 `Thinking.text`、`ToolUse.arguments`、`ToolResult` 与 `TraceEntry.error` 含真实格式密钥（`sk-ant-...`、`ghp_...`），那么投影输出中 `TraceStepDto.text` 完整保留示例代码，而 `thinkingText`、`toolCalls` 与 `error` 全部替换为 `[REDACTED]`。
- 给定无 `TraceEntry` 的回合仅含 1 条纯文本 `Assistant` 消息，那么 `steps` 为空且 JSON 省略 `"steps"`；给定无 `TraceEntry` 的多消息回合含 `m-a1`（工具+文本）与 `m-a2`（纯文本），那么 `steps` 含 2 步且 `steps[1].text` 为 `m-a2` 的正文。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `ipc_contract.rs` 与 `chat_bridge.rs` 覆盖多步步内正文、单步多 `Text` 块 `"\n\n"` 拼接与空块过滤、失败重试 `text: None`、单步纯文本步、`fallback_step` 尾步正文及 `TraceStepDto.text` 不误伤代码例子的同时全链路秘密零泄露 | `cargo test -p zach-agent` |
| A2 | 黄金夹具 `sessionDetailWithSteps` 更新并新增含中间正文与多块正文的样本；`ipc_contract.rs` 与 `ipc-golden-contract.test.ts` 双端严格相等校验通过 | `cargo test -p zach-agent --test ipc_contract && bun run test -- src/test/ipc-golden-contract.test.ts` |
| A3 | 全量工作区门禁通过（含 `cargo clippy`、`cargo test --workspace`、`bun run test`、`bun run typecheck`、`hx.py` 检查） | `python harness/bin/hx.py gate` |

## 设计要点
- 完整契约见 [ADR-0017](../architecture/adr/0017-step-aggregated-turn-timeline.md) 第 1 节。涉及 IPC DTO 与黄金夹具，风险等级为 `high`，实现 PR 须调用 `reviewer` 审查。
- 涉及文件：`src-tauri/src/{dto.rs,session_projection.rs}`、`src-tauri/tests/{ipc_contract.rs,chat_bridge.rs}`、`src/types/chat.ts`、`src/test/fixtures/session-ipc-golden.json`、`src/test/ipc-golden-contract.test.ts`。预计总 diff 约 250–350 行（生产代码 ≤ 80 行）。

## 待澄清
（无；人类已于 2026-12-06 确认所有产品与边界取舍。）
