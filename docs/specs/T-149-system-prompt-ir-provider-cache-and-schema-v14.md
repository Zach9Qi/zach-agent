---
status: todo
updated: 2026-12-14
task: T-149
---

# T-149：三段 `SystemPrompt` IR、三协议缓存适配与 SQLite Schema v14 会话预设底座

## 目标

将微内核系统提示词由单字符串演进为三段式 `SystemPrompt` 并落地三大模型协议前缀缓存映射，同时将 SQLite 升至 Schema v14 持久化 `sessions.preset_id`，为 `crates/prompt-kit` 提供协议与存储底座（契约见 [ADR-0032](../architecture/adr/0032-prompt-and-skill-system.md) 第 1、3 节）。

## 范围

- **做**：
  - `crates/agent-core/`：新增 `SystemPrompt { static_blocks, session_blocks, dynamic_tail, cache_key }`（含 `is_empty`、`flatten_text`、`from_plain`）；演进 `ModelRequest`、`TurnRequest`、`ContextInput`、`PreparedContext`、`PostModelContextInput`、`CompactionRequest` 的 `system` 字段为 `Option<SystemPrompt>`；更新 `compute_context_fingerprint` 纳入三段文本及段边界分隔；`SessionRecord` 增 `preset_id: Option<String>`，`Storage` trait 增 `update_session_preset`。
  - `crates/provider-anthropic/`：`WireSystemBlock.cache_control` 改为 `Option<WireCacheControl>`，`system` 改为多块数组（`static_blocks` block 0 与 `session_blocks` block 1 打 `ephemeral`，`dynamic_tail` block 2 不打断点；总断点 `<= 3`；无系统缓存断点时回退在 `tools[last]` 打断点）。
  - `crates/provider-openai-responses/`：`system.flatten_text()` 写入 `instructions`，非空 `cache_key` 写入顶层 `prompt_cache_key`。
  - `crates/provider-openai-chat/`：`system.flatten_text()` 写入 `messages[0]`（保持 `OpenAiChatConfig.system_role`），不发 `prompt_cache_key`。
  - `crates/context-manager/`：适配 `Option<SystemPrompt>` 估算与 `SUMMARY_SYSTEM_PROMPT`（`SystemPrompt::from_plain`）。
  - `crates/storage-sqlite/`：`CURRENT_SCHEMA_VERSION = 14`（无迁移重建），`sessions` 表增 `preset_id TEXT`，实现 `update_session_preset` 并同步 `schema.rs` 红区测试。
  - `crates/agent-runtime/` 与其余工作区编译适配：`InMemoryStorage` 与 8 个测试包装 `Storage` 实现补齐 `update_session_preset`、`memory_storage_parity.rs` 对拍、`agent-core`/`context-manager`/`agent-runtime` 测试替身（含 `providers_and_policy/support.rs` 的 `SystemPromptContext`）与 `src-tauri/tests/context_budget.rs`（`SessionRecord` 字面量补 `preset_id: None`）最小编译同步；`cargo test --workspace` 全绿。
- **不做**：
  - 不新增 `crates/prompt-kit`（归 `T-151`），不修改 `crates/runtime-config`、`crates/runtime-dto`、`src-tauri/src/`、`src-tauri/tests/{config_contract,ipc_contract/acl}.rs` 与前端文件（与 `T-150` 保持零文件重叠以支持 Wave 1 并行）。
  - 首个正式版本前不做 SQLite v13 到 v14 的兼容迁移层。

## 行为规格

1. **三段 `SystemPrompt` 规范化与指纹**：给定任意三段非空/含空白块，`flatten_text()` 过滤空白块后严格按 `static_blocks -> session_blocks -> dynamic_tail` 以 `\n\n` 确定性拼接；全空时 `is_empty() == true`。`compute_context_fingerprint` 对三段分别写入段边界长度前缀，不同分段切分（如 `(["a"], ["b"], [])` 与 `(["a\n\nb"], [], [])`）必产生不同指纹，仅变更 `cache_key` 不改变指纹。
2. **Anthropic 缓存断点不变量**：当三段均非空时输出 3 个 `WireSystemBlock`，仅前 2 块含 `cache_control: {"type":"ephemeral"}`，第 3 块省略 `cache_control`，且全部工具均不重复打断点；当仅 `dynamic_tail` 非空（无系统缓存断点）且存在工具时，最后一个工具打 `ephemeral` 断点；全空时 `system` 字段省略。
3. **OpenAI 双协议编码**：Responses 在 `system` 非空时输出确定性拼接的 `instructions`，`cache_key` 非空白时输出顶层 `prompt_cache_key`（空白/空时省略）；Chat Completions 仅在 `messages[0]` 注入系统消息并遵守 `system_role`。
4. **Schema v14 与 `update_session_preset`**：给定已存在会话，调用 `update_session_preset(id, Some("code-assistant"))` 或 `None` 仅更新 `sessions.preset_id` 且保持 `updated_at_ms` 不变；会话不存在返回 `Ok(None)`；传入空字符串/纯空白或含控制字符/`\0` 返回 `CoreError::InvalidInput`；SQLite 与 `InMemoryStorage` 行为完全一致。

## 验收项

| 编号 | 行为与结果 | 归属层 | 验证命令 |
|---|---|---|---|
| A1 | `SystemPrompt` 拼接/空态/分段指纹不变量、零外部依赖与工作区清单守卫全绿 | `crates/agent-core` 红区单测与分层测试 | `cargo test -p agent-core` |
| A2 | Anthropic 多块断点与 4 断点预算、OpenAI Responses `prompt_cache_key`、OpenAI Chat 确定性拼接全部通过 | 三协议适配器单测 | `cargo test -p provider-anthropic -p provider-openai-responses -p provider-openai-chat` |
| A3 | `context-manager` 三段 `SystemPrompt` 估算与压缩摘要请求构造通过 | `crates/context-manager` 红区单测 | `cargo test -p context-manager` |
| A4 | SQLite Schema v14 建表、`update_session_preset` 边界与 `InMemoryStorage` 对拍全绿 | `storage-sqlite` + `agent-runtime` 集成测试 | `cargo test -p storage-sqlite; cargo test -p agent-runtime --test "*" memory_storage_parity; python harness/bin/hx.py gate` |

## 设计要点

- **零 `runtime-dto` 耦合实现 Wave 1 并行**：本任务刻意不改 `crates/runtime-dto/src/session.rs` 的 `SessionSummaryDto`（由 `T-153` 统一透出 `presetId`），也不碰 `crates/runtime-config`、`src-tauri/src/` 与 `src-tauri/tests/{config_contract,ipc_contract/acl}.rs`（仅 1 行补 `src-tauri/tests/context_budget.rs` 的 `SessionRecord` 字面量），确保与 `T-150` 在 Wave 1 双 worktree 并行零冲突。
- **全仓 `Storage` trait 穷举清单**：`Storage::update_session_preset` 须同步落位于全部 14 处 `impl Storage`（`agent-core` 3 处、`context-manager` 1 处、`storage-sqlite` 1 处、`agent-runtime` 9 处）。
- **`agent-core` 零依赖红线**：`SystemPrompt` 与辅助方法保持纯 `std` + `serde`，绝不引入 YAML/IO/哈希第三方库；文件拆分维持每个生产文件 `<= 650` 行。

## 待澄清

- 无。
