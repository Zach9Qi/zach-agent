---
status: done
updated: 2026-12-12
task: T-103
---

# T-103 Rust 兼容双轨清理、InMemoryStorage 契约对齐与核心代码收口

## 目标
删除首个正式版本前的 Rust 兼容双轨残留，修复 `InMemoryStorage` 与 `storage-sqlite` 之间的 4 处存储契约分叉，统一跨协议 SSE 错误解析并收口核心运行期重复代码，确保高风险存储、审批、ReAct 与协议边界单一真相源、零历史兼容负担。

## 范围
- 做：
  1. `crates/approval-policy`（及全仓相关测试）：
     - 彻底移除旧式 `PathToolSpec`、`CommandToolSpec`、`PolicyConfig::{path_tools, command_tools}`、`with_path_tool`、`with_command_tool` 及 `engine.rs` 中的旧式双轨兼容分支，唯一保留 `ToolPolicyMetadata`（`with_tool_metadata` / `with_tool`）；
     - 将 `crates/approval-policy/src/tests/engine.rs`、`crates/approval-policy/tests/{runtime_integration,workspace_filesystem}.rs` 与 `crates/tool-fs/tests/runtime_integration.rs` 中引用旧接口的用例迁移至 `ToolPolicyMetadata`，保持断言语义不弱化。
  2. `crates/agent-core`：
     - 移除 `TraceStepStatus` 上的 `Default` 派生与旧版兼容注释，移除 `TraceEntry::{run_id, turn_seq, status}` 上的 `#[serde(default)]`，并更新 `ir_capability.rs` 强断言缺字段 JSON 被拒绝；
     - 重构 `finalize_terminal_step`、`finish_completed`、`finish_max_steps` 统一按 `&mut TurnState`（内部 `std::mem::take`）收口，删除 `runtime/mod.rs` 构造空哑壳 `TurnState` 做 `std::mem::replace` 的临时绕法；
     - 删除 `recover_pre_output_overflow` 与 `handle_path2_overflow` 中在终止销毁 `TurnState` 前递增 `consecutive_compaction_failures` 的死代码，并将 3 处重复的 `self.compact(...)` 结果分发收口为共享辅助方法。
  3. `crates/agent-runtime/src/runtime/memory_storage/`：
     - 修复与 `storage-sqlite` 的 4 处契约分叉：
       (a) `records.rs` 中 `ToolOutput` 脱敏改用 `map_text_and_url_with_display(redact_text, redact_url, redact_display_text)`（同步核验 `messages` 写入与 `storage-sqlite` 一致，不做正文脱敏以保真 IR）；
       (b) `append_traces_sync` 同步推进 `sessions.updated_at_ms = max(existing, batch_max_created_at_ms)`；
       (c) `append_messages_sync` 与 `append_traces_sync` 在落盘前原子校验 `id` 非空、`entry.session_id == session_id`、全局主键 `id` 唯一及消息 `(session_id, seq)` 唯一；
       (d) `load_traces_sync` 按 `(turn_seq, step_index, created_at_ms, id)` 严格升序返回；
     - 在 `crates/agent-runtime/src/runtime/tests/memory_storage_parity.rs` 先写失败回归测试验证上述 4 处分叉再修复转绿。
  4. `crates/provider-common` 与 `crates/provider-anthropic`（及 OpenAI 协议调用方与层级守卫）：
     - 将 `provider-common/src/wire.rs` 的 `parse_openai_sse_error` 泛化为共享 `parse_sse_error`（支持嵌套 `{error: {...}}` 与平铺错误对象、提取内/外层 `status` 并覆盖完整瞬态错误码）；
     - 删除 `provider-anthropic/src/sse.rs` 私有缩水版 `handle_error_event` / `is_retryable_error_type`，统一复用 `parse_sse_error`，并在 `provider-anthropic` 单测补充兼容网关返回 `rate_limit_exceeded` / `server_error` / `overloaded` 及带 HTTP `status: 429/529` 的流内错误重试判定测试；
     - 同步更新 `provider-openai-chat`、`provider-openai-responses` 与 `src-tauri/tests/workspace_layering/support.rs` 引用。
  5. 低风险高收益收口：
     - `crates/agent-runtime/src/model_catalog.rs`：`embedded_catalog()` 改用 `.expect("内嵌模型目录 JSON 解析失败")` 替代 `.unwrap_or_default()` 静默退化；
     - `crates/tool-terminal/src/shell.rs` 移除生产路径对 `terminal_pty::shell::*` 的冗余重导出（仅留测试模块与 `TerminalConfig`/未触碰集成测试所需最小符号）；`crates/agent-runtime` 统一直接从 `terminal_pty` 导入 `ShellKind`/`ShellProbe`/`ResolvedShell` 等；清理 `policy_config.rs`、`dto/policy.rs`、`tool-terminal/src/{lib.rs,pty_exec.rs}` 中过期“5 工具”与 `terminal_exec`/`terminal_list`/`terminal_read` 注释；
     - `crates/agent-runtime/src/runtime/profile_ops.rs` 将 `set_reasoning_effort` / `set_max_steps` / `set_compaction_settings` 三处重复写盘样板收口为共享辅助方法；
     - 收敛 `crates/agent-runtime/src/approval/assembly.rs` 中零调用的 `build_workspace_tools_and_engine_with_snapshot_recorder` 与仅 1 处内部测试调用的 `build_workspace_tools_and_engine_with_policy_and_tools` 中间包装层。
- 不做：
  - 不触碰 `crates/terminal-pty/` 与 `crates/tool-terminal/tests/`（与并行 `T-101` 隔离）。
  - 不变更对外 IPC Schema、SQLite Schema 版本或前端代码。
  - 不删除整个测试文件（不引入 `harness/test-waivers.json` 豁免）。

## 行为规格
1. **审批策略单一元数据轨道**：
   - 给定 `PolicyConfig`，仅支持通过 `with_tool_metadata` / `with_tool` 注册声明式 `ToolPolicyMetadata`；未声明工具（`declared == false`）继续 fail-closed 回退默认路径/命令键校验。
   - 给定所有既有审批策略测试（含复合命令、越界 cwd、禁用路径模式、PowerShell 保守判定、文件系统软链接与 `tool-fs` 集成），迁移到 `ToolPolicyMetadata` 后全部裁决语义不变。
2. **`agent-core` Trace 严格反序列化与运行时收口**：
   - 给定缺少 `run_id`、`turn_seq` 或 `status` 任一字段的 `TraceEntry` JSON，当反序列化时，那么必须返回 `Err`。
   - 给定终步收口、步数超限、步前自动压缩、Path-1 流前超窗恢复与 Path-2 响应超窗恢复，当执行单轮 ReAct 时，那么事件序列、`RunResult`、`TurnOutcomeRecord` 与连续压缩失败熔断计数与既有契约完全一致，且不再构造哑壳 `TurnState` 或在终态前无意义递增失败计数。
3. **`InMemoryStorage` 与 `storage-sqlite` 契约对等**：
   - 给定含 ANSI SGR 拆分密钥与安全色彩行的 `ToolOutput.display_text`，当写入 `InMemoryStorage::append_traces` 时，那么敏感凭据行被完整脱敏而安全行保留 SGR 色彩。
   - 给定时间戳大于当前 `session.updated_at_ms` 的 `TraceEntry` 批次，当写入 `InMemoryStorage::append_traces` 时，那么 `session.updated_at_ms` 推进为 `max(existing, batch_max_ts)`。
   - 给定空/纯空白 `id` 或 `entry.session_id != session_id` 的消息/Trace 批次，当调用 `append_messages` / `append_traces` 时，那么返回 `CoreError::InvalidInput` 且不产生部分写入；给定跨会话或批内重复主键 `id`、或同会话重复 `(session_id, seq)` 消息时，返回 `CoreError::Storage` 且整批回滚不污染内存状态。
   - 给定乱序写入的多条 `TraceEntry`，当调用 `InMemoryStorage::load_traces` 时，那么严格按 `(turn_seq, step_index, created_at_ms, id)` 升序返回。
4. **共享 SSE 错误解析**：
   - 给定 Anthropic SSE 帧（嵌套 `{type:"error", error:{...}}` 或平铺错误对象），当返回 `rate_limit_exceeded`、`server_error`、`overloaded` 或在内外层携带 HTTP `status: 429/529` 时，那么解析出的 `CoreError::Provider` 必须标记 `retryable: true`（携带 `status` 时同步填充 `status_code`），非瞬态错误保持 `retryable: false`，超窗错误继续归一化为 `context_length_exceeded` 且 `retryable: false`。
5. **低风险收口**：
   - 给定编译期内嵌模型目录，`embedded_catalog()` 解析失败时立即 panic 暴露构建缺陷而非静默退化为空索引；`set_reasoning_effort` / `set_max_steps` / `set_compaction_settings` 的预锁参数校验、写盘原子性与锁外状态构造语义保持不变。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `approval-policy` 与 `tool-fs` 移除旧式双轨并迁移测试后全绿 | `cargo test -p approval-policy -p tool-fs` |
| A2 | `agent-core` Trace 严格反序列化、状态收口与压缩分发单测/集成测试全绿 | `cargo test -p agent-core` |
| A3 | `provider-common`、`provider-anthropic`、`provider-openai-chat`、`provider-openai-responses` SSE 错误解析与重试判定单测全绿 | `cargo test -p provider-common -p provider-anthropic -p provider-openai-chat -p provider-openai-responses` |
| A4 | `agent-runtime`（含 `memory_storage_parity` 4 项分叉回归测试）与 `tool-terminal`、`workspace_layering` 测试全绿 | `cargo test -p agent-runtime -p tool-terminal` 与 `cargo test -p zach-agent --test integration workspace_layering` |
| A5 | 完整本地门禁全绿（含 Clippy、层级边界、体量棘轮与文档检查） | `python harness/bin/hx.py gate` |

## 设计要点
- `approval-policy`：删去 `PathToolSpec`/`CommandToolSpec` 与 `PolicyConfig::{path_tools, command_tools}` 后，`engine.rs` 路径与命令检查收敛为“声明式 `tool_metadata` -> 未声明工具默认键兜底”两步。
- `agent-core`：`TurnState::finish_ok` 统一承担 `Completed`/`Cancelled`/`MaxStepsExceeded` 的 `&mut self` 收口（内部 `mem::take(&mut self.turn_messages)`）；`AgentRuntime::run_turn_compaction` 统一封装压缩请求构造、`self.compact` 调用、`apply_compacted_record` 与取消判定，调用方仅按触发语义分发。
- `agent-runtime/memory_storage`：先完成全批校验与唯一性预检再落盘，确保内存批次原子性与 SQLite `BEGIN IMMEDIATE` 事务语义一致。
- `provider-common`：`parse_sse_error` 统一解包可选嵌套 `error` 子对象并回退外层 `status`，供三协议 SSE 解码器共享。
- `tool-terminal`：`shell.rs` 退回 `#[cfg(test)]` 夹具模块，`lib.rs` 仅直通最小必需符号，避免触碰 `crates/tool-terminal/tests/`。

## 待澄清
无。
