---
status: done
updated: 2026-12-14
task: T-155
---

# T-155：`crates/prompt-kit` 标准 `SKILL.md`/`zach.yaml` 发现解析、受控只读工具与 `SkillToolRestrictionHook`

## 目标

在纯 Rust crate `crates/prompt-kit` 中实现兼容 `agentskills.io` 的标准 Skill 发现、L1 索引编译、两个无工作区依赖的内置只读工具（`load_skill`、`read_skill_resource`）以及仅作收窄的 `SkillToolRestrictionHook`（契约见 [ADR-0032](../architecture/adr/0032-prompt-and-skill-system.md) 第 4 节）。

## 范围

- **做**：
  - `crates/prompt-kit/`（仅改本 crate，P1 实测门通过后启动）：
    - Skill 发现与解析：扫描全局 `<app_config_dir>/skills/<id>/SKILL.md` 及已信任工作区（`workspace_trusted == true`）下 `.zach/skills/`、`.agents/skills/`、`.claude/skills/`；解析标准 `agentskills.io` frontmatter（`name`、`description`、`compatibility`、`metadata`）与旁路 `zach.yaml`（`displayName`、`icon`、`domains`、`invocation: auto | manual_only`、`requiredTools`、`restrictedTools`、`contextMode`），并存时 `zach.yaml` 优先，向下兼容 `SKILL.md` `metadata`；优先级 `已信任空间级 > 用户全局 > 内置`（空间内同级按 `.zach/skills > .agents/skills > .claude/skills` 确定性覆盖）。
    - L1 索引编译与工具依赖过滤：仅将满足 `requiredTools` 且落在当前预设 `allowedSkills` 内的技能 L1 摘要（`id`、`displayName`、`description`）编入 `SystemPrompt.session_blocks`，缺失 `requiredTools` 时隐藏并产出 `skill_missing_tools` 诊断；L2 正文绝不写入 `SystemPrompt`。
    - `load_skill` 工具（实现 `agent_core::spi::Tool`，`ToolCapability::ReadOnly`；`extract_paths()` 返回空切片以防全局 `<app_config_dir>/skills/` 触发 `ApprovalPolicyEngine` 误判工作区外访问）：按索引 ID 读取已授权技能 `SKILL.md` 正文（单文件读上限 `256 KiB`），登记至共享 `ActiveSkillsTracker`（LRU 顺序）；对 `invocation == manual_only` 且未列入本轮 `explicit_skills` 的技能拒绝加载并返回明确错误；正文作为标准 `ToolResult` 返回。
    - `read_skill_resource` 工具（实现 `agent_core::spi::Tool`，`ToolCapability::ReadOnly`；`extract_paths()` 返回空切片，沙箱完全由工具内部担保）：仅允许读取**已激活且当前仍获授权**技能目录下 `references/` 或 `assets/` 子目录的相对路径 UTF-8 文本（单文件读上限 `256 KiB`）；先构造 `WorkspacePathValidator::new(canonical_skill_dir, &[])` 校验原始相对路径并确认规范化相对路径以 `references/` 或 `assets/` 开头（禁止直接把相对路径传给只接绝对路径的 `is_path_within_directory`），阻断 `..`、绝对路径、符号链接逃逸、非文本大文件及 `scripts/`/`SKILL.md` 越界访问。
    - `SkillToolRestrictionHook`（实现 `agent_core::spi::Hook::before_tool`）：仅对声明非空 `restrictedTools` 的已激活技能取允许交集，对不在交集内的工具返回 `ToolHookDecision::Deny`，其余返回 `Allow`（未声明 `restrictedTools` 的技能既不收缩他人亦不放宽他人，绝不跳过审批引擎；`load_skill` / `read_skill_resource` 不受误锁）。
- **不做**：
  - 不修改 `agent-core`、`context-manager`、`agent-runtime`、`approval-policy`、`src-tauri/` 与前端（运行时装配与压缩重注归 `T-156`；模板与资产写删归 `T-158`）。

## 行为规格

1. **兼容解析与优先级**：给定全局与已信任工作区存在同名技能 ID，已信任工作区版本覆盖全局版本；当技能目录同时包含 `SKILL.md`（`metadata` 含字段）与 `zach.yaml` 时，同名扩展字段以 `zach.yaml` 为准；未信任工作区（`workspace_trusted == false`）的局部技能完全不被发现或加载。
2. **L1 渐进披露与 `manual_only` 护栏**：L1 索引仅含名称与简述，不含 `SKILL.md` 正文；调用 `load_skill({ name })` 加载 `manual_only` 技能时，若本轮 `explicit_skills` 未包含该 ID 则返回错误且不写入 `ActiveSkillsTracker`，包含时成功返回正文并登记活跃。
3. **`read_skill_resource` 沙箱、白名单与零误审批**：`load_skill` 与 `read_skill_resource` 的 `extract_paths()` 均返回空切片；未激活的技能直接拒绝读取资源；经 `WorkspacePathValidator::new(canonical_skill_dir, &[])` 校验并断言规范化相对路径位于 `references/` 或 `assets/` 下，传入 `../secret.txt`、`/etc/passwd`、`scripts/run.sh`、`SKILL.md` 或指向技能目录外的符号链接 `references/link.md` 均被拒绝且零文件内容泄露；合法相对路径 `references/guide.md` 与 `assets/template.txt` 正常返回文本。
4. **`SkillToolRestrictionHook` 只紧不松与多技能交集**：单个已激活技能声明 `restrictedTools: ["read", "grep"]` 时，`before_tool` 对 `write`/`exec` 返回 `Deny`（附触发收窄的技能名），对 `read`/`grep` 返回 `Allow`（仍受 `ApprovalPolicyEngine` 裁决）；当技能 A 声明 `["read", "grep"]`、技能 B 未声明 `restrictedTools` 时，有效集合仍为 `["read", "grep"]`（未声明既不收窄也不放宽）；当技能 A 声明 `["read", "grep"]`、技能 C 声明 `["read", "find"]` 时，有效集合收窄为交集 `["read"]`；`load_skill` / `read_skill_resource` 始终不受 `restrictedTools` 误锁。

## 验收项

| 编号 | 行为与结果 | 归属层 | 验证命令 |
|---|---|---|---|
| A1 | `SKILL.md`/`zach.yaml` 解析优先级、未信任隔离、`requiredTools` 过滤、`manual_only` 拦截、`read_skill_resource` 防穿越/软链/禁读 `scripts/` 与 `SkillToolRestrictionHook` 收窄测试全部通过 | `crates/prompt-kit` 单测 | `cargo test -p prompt-kit` |
| A2 | `crates/prompt-kit` 仍严守零异步/网络/DB/Tauri 闭包、`#![forbid(unsafe_code)]` 与单文件 `<= 650` 行上限 | 静态架构守卫 + 全量门禁 | `python harness/bin/hx.py gate` |

## 设计要点

- **零 `G-11` 冲突**：`SkillToolRestrictionHook` 位于 `crates/prompt-kit` 而非 `crates/approval-policy` 或 `crates/agent-runtime/src/approval/`，不触碰审批硬编码工具名红线，同时依托 `tool_approval.rs` 的 `Deny > RequireApproval > Allow` 合成顺序确保安全底线只紧不松。
- **模块组织**：建议在 `crates/prompt-kit/src/` 新增 `skills.rs`（发现解析与 L1 索引）、`skill_tools.rs`（`load_skill` / `read_skill_resource` 与 `ActiveSkillsTracker`）与 `skill_hook.rs`（`SkillToolRestrictionHook`），保持每个文件 `< 350` 行。

## 待澄清

- 无。
