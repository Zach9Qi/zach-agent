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
  - `crates/agent-core/`：`CompactionDetails` 增 `#[serde(default, skip_serializing_if = "Vec::is_empty")] pub active_skill_ids: Vec<String>`（随既有 `details_json` 落盘，无需升 SQLite Schema 版本）；新增 `ActiveSkillReinjection { skill_id, display_name, content }` 供 `ContextInput` 与 `CompactionRequest` 传递当前活跃且仍获授权的技能正文。
  - `crates/context-manager/`：
    - Layer 1 微裁剪（`micro_prune`）跳过仍处于活跃列表中的 `load_skill` 工具输出，防止刚加载的技能指令被提前裁空；
    - `pipeline/waterline.rs` 与 `pipeline/summarize.rs`：Auto / Manual / OverflowRecovery 三类压缩完成后，在 `<conversation_summary>` 锚点消息后按确定性预算重注 `<active_skills>` 块（单技能上限 `4,000` tokens，总上限 `16,000` tokens，按最近使用 LRU 顺序保留，超长按 UTF-8 字符边界保留头部并附截断提示），且绝不修改 `SystemPrompt` 前缀；`CompactionDetails.active_skill_ids` 记录实际留存的活跃技能 ID 列表。
  - `crates/runtime-dto/`：`session.rs` 的 `SendMessageInput` 增 `#[serde(default, skip_serializing_if = "Vec::is_empty")] pub explicit_skills: Vec<String>`；`prompts.rs` 的 `EffectivePromptPreviewDto` 增补 L1 技能索引摘要与 token 分布；运行 `bun run ipc:sync` 同步 TS 契约。
  - `crates/agent-runtime/`：
    - 推导会话历史活跃技能（`latest_compaction.details.active_skill_ids` + 检查点之后历史消息中成功执行的 `load_skill` 调用 + 本轮运行态 `ActiveSkillsTracker`，按 LRU 排序并按当前快照重新校验信任与权限授权，撤销信任的空间技能自动剔除）；
    - `turn_runner/prep.rs` 与 `approval/assembly.rs`：仅当当前快照存在 `>= 1` 个可用技能时经 `extra_tools` 装配 `load_skill` / `read_skill_resource`（无论 `workspace_root` 是否为 `None`；零技能会话零 Schema Token 开销），并挂载 `SkillToolRestrictionHook`；将 `explicit_skills` 注入 `load_skill` 白名单与 L3 `dynamic_tail`；
    - `compact_ops.rs` 与 `context_support.rs`：传递当前已授权活跃技能载荷以保持水位估算、指纹与压缩重注同口径。
- **不做**：
  - 不修改 `crates/prompt-kit/`（与 `T-158` 在 Wave 6 双 worktree 并行零冲突）；不新增任何 Tauri IPC 命令（保持 47 命令，零新死导出）；不改前端时间轴 UI（归 `T-157`）。

## 行为规格

1. **无工作区与条件装配**：未绑定 `workspace_root` 但全局存在可用技能时，`load_skill` 与 `read_skill_resource` 正常注册并可执行；若全局与工作区均无可用技能，两工具不注入 `ModelRequest.tools`，零额外 Schema Token 消耗。
2. **重启与回退一致的活跃技能推导**：第 1 轮调用 `load_skill("pr-review")` 后重启应用，第 2 轮可直接调用 `read_skill_resource("pr-review", "references/checklist.md")`；若用户回退至第 1 轮之前，该技能不再处于活跃列表；若工作区内容信任被撤销，原工作区技能立即失效且不再参与 `read_skill_resource` 与压缩重注。
3. **压缩重注确定性预算**：触发 Auto / Manual / OverflowRecovery 压缩时，`CompactionDetails.active_skill_ids` 落盘保留活跃技能 ID；下一次 `Context::prepare` 在 `<conversation_summary>` 锚点消息后注入 `<active_skills>`，单技能超 `4,000` tokens 保留头部并附明确截断标注，总计超 `16,000` tokens 仅保留最近使用的技能，全程 `SystemPrompt` 前缀零变更。
4. **KV Cache 保护与审批底线**：调用 `load_skill` 后同轮后续步骤的 `ModelRequest.system` 与第 0 步字节一致；活跃技能的 `restrictedTools` 可阻断未授权工具但绝不能使需要审批的工具跳过 `ApprovalPolicyEngine`。

## 验收项

| 编号 | 行为与结果 | 归属层 | 验证命令 |
|---|---|---|---|
| A1 | `CompactionDetails.active_skill_ids` 与 `SendMessageInput.explicitSkills` 双端契约零漂移 | `agent-core` + `runtime-dto` + IPC 检查 | `cargo test -p agent-core; cargo test -p runtime-dto; bun run ipc:check` |
| A2 | Layer 1 微裁剪保留活跃技能、三类压缩 `<active_skills>` 重注 `4k/16k` LRU 截断预算与零 `system` 改写通过 | `crates/context-manager` 红区单测 | `cargo test -p context-manager` |
| A3 | 无工作区技能装配、零技能零工具、重启/回退/撤销信任活跃技能推导、`manual_only + explicitSkills` 放行与 `restrictedTools` 不跳审批通过 | `crates/agent-runtime` 集成测试 + 全量门禁 | `cargo test -p agent-runtime; python harness/bin/hx.py gate` |

## 设计要点

- **零新 IPC 命令**：本任务复用了现有 `send_message`（增量可选字段 `explicitSkills`）与 `get_effective_prompt_preview`，不碰 `src-tauri/src/commands/`、`acl.rs` 与 `tauri-mock` 路由表，降低契约改动面并与 `T-158` 完全解耦并行。
- **不改 `crates/prompt-kit` 实现 Wave 6 并行**：所需 `prompt-kit` 公开类型与构造函数已在 `T-155` 冻结，本任务只在 `agent-core`/`context-manager`/`agent-runtime`/`runtime-dto` 侧消费。

## 待澄清

- 无。
