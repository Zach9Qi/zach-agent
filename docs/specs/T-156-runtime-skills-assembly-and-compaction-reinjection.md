---
status: todo
updated: 2026-12-14
task: T-156
---

# T-156：`agent-runtime` 技能工具装配、`explicitSkills` 契约与 `context-manager` 压缩期活跃技能重注

## 目标

将 `load_skill` / `read_skill_resource` 与 `SkillToolRestrictionHook` 接入 `agent-runtime` 执行主链（无论是否绑定工作区均可用），并打通 `CompactionDetails.active_skill_ids` 与 `context-manager` 压缩后 `<active_skills>` 确定性重注（契约见 [ADR-0032](../architecture/adr/0032-prompt-and-skill-system.md) 第 4 节）。

## 范围

- **做**：
  - `crates/agent-core/`：
    - `compaction.rs`：`CompactionDetails` 增 `#[serde(default, skip_serializing_if = "Vec::is_empty")] pub active_skill_ids: Vec<String>`（随既有 `details_json` 落盘，无需升 SQLite Schema 版本）；新增纯数据结构体 `ActiveSkillReinjection { skill_id, display_name, content }`，补入 `ContextInput`、`PostModelContextInput` 与 `CompactionRequest`；
    - `runtime/{mod.rs, step.rs, compaction.rs}`：`TurnRequest` 增 `initial_active_skill_ids: Vec<String>` 与 `authorized_skill_contents: BTreeMap<String, ActiveSkillReinjection>`（由上层按信任快照预注入，保持 `agent-core` 零外部 IO/YAML 依赖）；在 `step.rs`（构造 `ContextInput`/`PostModelContextInput` 前）与 `compaction.rs`（`build_compaction_request`，覆盖 Auto 与 OverflowRecovery 压缩）依据 `initial_active_skill_ids` + `TurnState.history` 中最新成功 `load_skill` `ToolUse`/`ToolResult` 实时同步当前活跃技能列表（覆盖单轮内先加载技能后同轮溢出的场景），透传给 `Context::prepare`、`Context::observe_step_usage` 与 `Context::compact`。
  - `crates/context-manager/`：
    - `pipeline/micro_prune.rs`：扩展 `apply_micro_prune` 先扫描 `Role::Assistant` 的 `ContentBlock::ToolUse { id, name, input }` 建立 `tool_use_id -> (tool_name, skill_name)` 映射，再按 `tool_use_id` 准确识别并豁免属于当前活跃技能的 `load_skill` `ToolResult` 输出，防止刚加载的技能指令被第 1 层微裁剪提前裁空；
    - `pipeline/waterline.rs` 与 `pipeline/summarize.rs`：Auto / Manual / OverflowRecovery 三类压缩完成后，在 `<conversation_summary>` 锚点消息后按确定性预算重注 `<active_skills>` 块（单技能上限 `4,000` tokens，总上限 `16,000` tokens，按最近使用 LRU 顺序保留，超长按 UTF-8 字符边界保留头部并附截断提示），且绝不修改 `SystemPrompt` 前缀；`CompactionDetails.active_skill_ids` 记录实际留存的活跃技能 ID 列表。
  - `crates/runtime-dto/`：`session.rs` 的 `SendMessageInput` 增 `#[serde(default, skip_serializing_if = "Vec::is_empty")] pub explicit_skills: Vec<String>`；`prompts.rs` 的 `EffectivePromptPreviewDto` 增补 L1 技能索引摘要与 token 分布；运行 `bun run ipc:sync` 同步 TS 契约。
  - `crates/agent-runtime/`：
    - 推导会话历史活跃技能（`latest_compaction.details.active_skill_ids` + 检查点之后历史消息中成功执行的 `load_skill` 调用，按 LRU 排序并按当前快照重新校验信任与权限授权，撤销信任的空间技能自动剔除），并填充 `TurnRequest.initial_active_skill_ids` 与 `TurnRequest.authorized_skill_contents`；
    - 扩展 `T-153` 共享工具集解析辅助函数（同时供 `turn_runner/prep.rs`、`context_support.rs::compute_context_status_for_session` 与 `compact_ops.rs` 共用）：仅当当前快照存在 `>= 1` 个可用技能时经 `extra_tools` 装配 `load_skill` / `read_skill_resource`（无论 `workspace_root` 是否为 `None`；零技能会话零 Schema Token 开销），确保三处 `compute_context_fingerprint` 100% 一致；在 `turn_runner/prep.rs` 挂载 `SkillToolRestrictionHook` 并将 `explicit_skills` 注入 `load_skill` 白名单与 L3 `dynamic_tail`；
    - `compact_ops.rs` 与 `context_support.rs`：传递当前已授权活跃技能载荷以保持水位估算、指纹与 Manual 压缩重注同口径。
- **不做**：
  - 不修改 `crates/prompt-kit/`（与 `T-158` 在 Wave 6 双 worktree 并行零冲突）；不新增任何 Tauri IPC 命令（保持 47 命令，零新死导出）；不改前端时间轴 UI（归 `T-157`）。

## 行为规格

1. **无工作区与条件装配**：未绑定 `workspace_root` 但全局存在可用技能时，`load_skill` 与 `read_skill_resource` 正常注册并可执行；若全局与工作区均无可用技能，两工具不注入 `ModelRequest.tools`，零额外 Schema Token 消耗。
2. **重启与回退一致的活跃技能推导**：第 1 轮调用 `load_skill("pr-review")` 后重启应用，第 2 轮可直接调用 `read_skill_resource("pr-review", "references/checklist.md")`；若用户回退至第 1 轮之前，该技能不再处于活跃列表；若工作区内容信任被撤销，原工作区技能立即失效且不再参与 `read_skill_resource` 与压缩重注。
3. **三类压缩（含同轮溢出）与 `micro_prune` 保活**：① 跨轮或**同轮内先调 `load_skill` 后触发 Auto / OverflowRecovery 压缩**时，`agent-core` 从 `TurnState.history` 增量提取已成功加载的活跃技能经 `CompactionRequest` 写入 `CompactionDetails.active_skill_ids`，且下一次 `Context::prepare` 在 `<conversation_summary>` 后按 `4,000` tokens/技能、`16,000` tokens 总上限（LRU 保留、超长保头并标截断）重注 `<active_skills>`，全程 `SystemPrompt` 前缀零变更；② `apply_micro_prune` 通过 `ToolUse`/`ToolResult` 的 `tool_use_id` 关联准确豁免活跃 `load_skill` 输出（而不影响普通大文件 `read` 裁剪）。
4. **KV Cache 保护、指纹一致与审批底线**：调用 `load_skill` 后同轮后续步骤的 `ModelRequest.system` 与第 0 步字节一致；`context_support.rs`、`compact_ops.rs` 与 `turn_runner/prep.rs` 产出完全相同的工具定义与 `context_fingerprint`；活跃技能的 `restrictedTools` 可阻断未授权工具但绝不能使需要审批的工具跳过 `ApprovalPolicyEngine`。

## 验收项

| 编号 | 行为与结果 | 归属层 | 验证命令 |
|---|---|---|---|
| A1 | `TurnRequest` 与 `agent-core` 轮内活跃技能提取（含同轮加载后触发 Auto/OverflowRecovery 压缩传递 `CompactionRequest`）及 `runtime-dto` 契约零漂移 | `agent-core` 轮内循环红区测试 + `runtime-dto` + IPC 检查 | `cargo test -p agent-core; cargo test -p runtime-dto; bun run ipc:check` |
| A2 | `apply_micro_prune` 按 `ToolUse`/`ToolResult` 关联豁免活跃 `load_skill` 输出、三类压缩 `<active_skills>` 重注 `4k/16k` LRU 截断预算与零 `system` 改写通过 | `crates/context-manager` 红区单测 | `cargo test -p context-manager` |
| A3 | 无工作区技能装配、零技能零工具、三处指纹一致、重启/回退/撤销信任活跃技能推导、`manual_only + explicitSkills` 放行与 `restrictedTools` 不跳审批通过 | `crates/agent-runtime` 集成测试 + 全量门禁 | `cargo test -p agent-runtime; python harness/bin/hx.py gate` |

## 设计要点

- **零新 IPC 命令**：本任务复用了现有 `send_message`（增量可选字段 `explicitSkills`）与 `get_effective_prompt_preview`，不碰 `src-tauri/src/commands/`、`acl.rs` 与 `tauri-mock` 路由表，降低契约改动面并与 `T-158` 完全解耦并行。
- **不改 `crates/prompt-kit` 实现 Wave 6 并行**：所需 `prompt-kit` 公开类型与构造函数已在 `T-155` 冻结，本任务只在 `agent-core`/`context-manager`/`agent-runtime`/`runtime-dto` 侧消费。

## 待澄清

- 无。
