---
status: done
updated: 2026-12-14
---

# 执行计划：统一提示词与技能（Prompt & Skill）体系（ADR-0032）

## 目标与完成标准

按 [ADR-0032](../../architecture/adr/0032-prompt-and-skill-system.md) 与 [设计方案](../../architecture/prompt-and-skill-system-design.md) 分 3 阶段（P1～P3，共 14 项正交任务 `T-149`～`T-162`）落地统一提示词与技能体系：
1. **P1 最小可运行垂直切片（Wave 1～4，`T-149`～`T-154`）**：落地三段 `SystemPrompt` IR、三协议缓存映射、SQLite Schema v14、`WorkspaceContentTrust` 一次性弹窗与安全页管理、纯 Rust `crates/prompt-kit`（L0 内核 + 内置「代码助手」预设 + `profile.md` + 作用域规则与预算诊断）、运行时单轮冻结接线、输入舱预设胶囊及上下文 Popover 生效提示词检视。**完成 Wave 4 后停机交人类实测，确认交互与缓存行为后再铺开 P2/P3。**
2. **P2 标准 Skill 渐进加载与压缩存活（Wave 5～7，`T-155`～`T-157`）**：支持 `agentskills.io`（`SKILL.md`）+ `zach.yaml` 发现解析、内置只读工具 `load_skill` / `read_skill_resource`、`SkillToolRestrictionHook`、`context-manager` `4k/16k` 压缩期活跃技能重注及时间轴技能行。
3. **P3 快捷模板、统一 `/` 三分组与设置管理中心（Wave 6～9，`T-158`～`T-162`）**：落地 `templates/*.md` 单遍变量展开、本地资产安全原子 CRUD 与技能目录导入、输入舱 `/` 三分组菜单、设置页第 5 分类「指令与技能」4 子视图及双模式 E2E 验收；全波次合入后将 ADR-0032 标为 `accepted` 并将本计划归档至 `docs/exec-plans/completed/`。
4. **P4（不建 `todo` 规格）**：Capability Pack 分发与条件规则联动延后至 M2 `ts-plugin-host` 与 M3 知识库实施时按 ADR-0032 第 6 节接口接入。

## 串并行执行波次图（9 波次 / 5 处双轨并行）

```text
[Wave 1 并行]  T-149 (IR/协议/v14)     ||  T-150 (信任配置/IPC/commands拆分)
                    |                              |
[Wave 2 并行]  T-151 (prompt-kit P1)   ||  T-152 (首次信任弹窗 + 安全页 UI)
                    \______________________        |
                                           v       |
[Wave 3 串行]                         T-153 (runtime P1 接线 + prompts 域 IPC)
                                           |       |
                                           v       v
[Wave 4 串行]                         T-154 (输入舱预设胶囊 + 上下文预览 UI)
==================== [人类实测门] P1 最小可运行垂直切片验收 ====================
                                           |
[Wave 5 串行]                         T-155 (prompt-kit P2: Skill/工具/Hook)
                                       /        \
[Wave 6 并行]  T-156 (runtime技能+压缩重注) ||  T-158 (prompt-kit P3: 模板+资产CRUD/导入)
                  |                    \        /
[Wave 7 并行]  T-157 (时间轴技能行 UI)  ||  T-159 (runtime P3 资产/模板 6 命令 IPC)
                                       /        \
[Wave 8 并行]  T-160 (`/` 三分组菜单 UI) ||  T-161 (设置页「指令与技能」前 2 子视图 UI)
                                                 |
[Wave 9 串行]                              T-162 (设置页后 2 子视图 + E2E + ADR 归档)
```

## 任务拆分与并行边界

| 波次 | 执行方式 | 任务 | 阶段 | 依赖 | 风险 | 状态 | 独占代码域（确保并行零冲突） |
|---|---|---|---|---|---|---|---|
| Wave 1 | 并行 A | [T-149](../../specs/T-149-system-prompt-ir-provider-cache-and-schema-v14.md) | P1 | - | high | done | `agent-core` / 3 `provider-*` / `context-manager` / `storage-sqlite` / `agent-runtime` 编译适配 |
| Wave 1 | 并行 B | [T-150](../../specs/T-150-workspace-content-trust-config-ipc-and-commands-split.md) | P1 | - | high | done | `runtime-dto/policy` / `runtime-config` / `agent-runtime/policy_ops` / `src-tauri/commands/` 拆分 / `tauri-mock` |
| Wave 2 | 并行 A | [T-151](../../specs/T-151-prompt-kit-core-presets-rules-and-compiler.md) | P1 | T-149 | high | done | 新增 `crates/prompt-kit/`、根 `Cargo.toml`、`harness/bin/lib/rust_deps.py` |
| Wave 2 | 并行 B | [T-152](../../specs/T-152-workspace-content-trust-dialog-and-security-ui.md) | P1 | T-150 | medium | done | `App`/`workbench-controller`、`WorkspacePicker*`、`Security*`、`use-runtime-settings`、`arch-baseline.json` |
| Wave 3 | 串行汇聚 | [T-153](../../specs/T-153-runtime-prompt-wiring-prompts-ipc-and-preview.md) | P1 | T-150, T-151 | high | done | `agent-runtime` P1 接线、`runtime-dto/prompts`、第 7 域 `sync-ipc-types`、`commands/prompts.rs`、`services/prompts.ts` |
| Wave 4 | P1 收官 | [T-154](../../specs/T-154-composer-preset-switcher-and-prompt-preview-ui.md) | P1 | T-152, T-153 | medium | done | `PresetSwitcher*`（预透传 `onOpenPromptSettings`）、`ContextStatusPopover.tsx`（完成后交人类实测） |
| Wave 5 | 串行起跑 | [T-155](../../specs/T-155-prompt-kit-skills-discovery-tools-and-restriction-hook.md) | P2 | T-151 | high | done | 仅 `crates/prompt-kit/`（P1 实测通过后启动） |
| Wave 6 | 并行 A | [T-156](../../specs/T-156-runtime-skills-assembly-and-compaction-reinjection.md) | P2 | T-153, T-155 | high | done | `agent-core/{compaction,runtime}`、`context-manager`、`agent-runtime`、`runtime-dto/{session,prompts}`（零新 IPC 命令） |
| Wave 6 | 并行 B | [T-158](../../specs/T-158-prompt-kit-templates-asset-store-and-skill-import.md) | P3 | T-155 | high | done | 仅 `crates/prompt-kit/`（模板、资产存储与安全导入，不碰 `agent-core`/`runtime`） |
| Wave 7 | 并行 A | [T-157](../../specs/T-157-timeline-skill-loading-and-resource-rows-ui.md) | P2 | T-156 | medium | done | 仅 `src/shared/builtin-tool*.ts`、`src/features/chat/timeline/` |
| Wave 7 | 并行 B | [T-159](../../specs/T-159-runtime-prompt-assets-crud-and-import-ipc.md) | P3 | T-156, T-158 | high | done | `agent-runtime/prompt_ops`、`runtime-dto/prompts`、`commands/prompts.rs`、`services/prompts.ts`、`tauri-mock` |
| Wave 8 | 并行 A | [T-160](../../specs/T-160-composer-slash-three-group-menu-and-templates-ui.md) | P3 | T-159 | medium | done | `src/features/chat/{composer/*,state/use-chat-stream-runner.ts,ChatWorkspace.tsx}` |
| Wave 8 | 并行 B | [T-161](../../specs/T-161-settings-prompts-category-presets-and-rules-ui.md) | P3 | T-154, T-159 | medium | done | `src/types/ui-navigation.ts`、`src/features/settings/`、`App.tsx`（消费 `T-154` 预透传回调）、`patterns.md` |
| Wave 9 | 串行收尾 | [T-162](../../specs/T-162-settings-skills-templates-e2e-and-adr0032-closure.md) | P3 | T-157, T-160, T-161 | medium | done | `src/features/settings/prompts/{SkillsView,TemplatesView}`、`e2e/settings-providers-policy.spec.ts`、ADR 归档 |

## 并行协作与预算约束操作规则

1. **Worktree 隔离**：同一波次的并行 A/B 任务各自从最新 `origin/main` 拉独立 `git worktree` 与独立分支（`task/T-xxx-短名`），绝不在同一工作区并发写码；每会话最多交付 1 个中/大型功能 PR。
2. **契约与死导出接力**：
   - `T-150` 暂记 `settings.ts#setWorkspaceContentTrust` 进 `harness/arch-baseline.json#dead_exports`，由 `T-152` 清零；
   - `T-153` 暂记 `prompts.ts` 3 个导出进 `dead_exports`，由 `T-154` 清零；
   - `T-156` 零新增 IPC 命令、零死导出；
   - `T-159` 暂记 `prompts.ts` 6 个管理导出进 `dead_exports`：`T-160` 消费 `getPromptAssetsSnapshot`，`T-161` 消费 `getPromptAssetsSnapshot` 与读写/开目录 4 项（Wave 8 若并行合入，后合入方对 `arch-baseline.json` 做 1 行 rebase 移除已消条目），余下 `importSkillDirectory` 由 `T-162` 清零。
3. **测试与 Mock 行数硬预算（按 `test_guards.py` 口径实测 `origin/main`，绝不放宽 `harness/policy.json`）**：
   - `src-tauri/tests/` 当前 `2927 / 2953` 行（仅余 26 行）、`src/test/tauri-mock/` 当前 `1965 / 2000` 行（仅余 35 行）：`T-150` 须前置将 `acl.rs`（966 行）与 `tauri-mock` 重复夹具重构为紧凑表驱动（各腾出 `>= 100` 行净余量，零缩减红区断言覆盖），确保 `T-150`/`T-153`/`T-159` 新增 10 个命令后持续低于硬上限；
   - `e2e/*.spec.ts` 当前 `2918 / 2950` 行（6/6 文件，仅余 32 行；`settings-providers-policy.spec.ts` 为 `594 / 720` 行）：常规 UI 任务（`T-152`/`T-154`/`T-157`/`T-160`）走 `design-guard` + 主会话内置浏览器双模式验收，不改 E2E；`T-162` 须先按白区瘦身规则收敛 `settings-providers-policy.spec.ts` 内已被 Vitest 覆盖的冗余纯 Mock 用例（腾出 `>= 40` 行余量）或合并进既有设置布局不变量用例，再增量补齐第 5 分类与 `assertSettingsControlWidths` 验证，保持总计 `<= 2950` 行且单文件 `<= 720` 行。

## 决策日志

- 2026-12-14：基于已合入的 `docs/architecture/prompt-and-skill-system-design.md`（PR #275）起草 ADR-0032 并拆立 `T-149`～`T-162`（14 任务 / 9 波次 / 5 处双轨并行）：将 `crates/prompt-kit` 与 `agent-runtime`/IPC 拆成独立 PR 以确保每批生产代码 `<= 800` 行；将 `src-tauri/src/commands.rs` 在 `T-150` 前置拆分为 `commands/` 子模块防越 650 行上限；将 P3 管理端收口为 6 个强类型粗粒度命令并把设置页 4 子视图拆为 `T-161` + `T-162` 两批防超行；在 Wave 4 后设置 P1 最小可运行垂直切片人类实测门。
- 2026-12-14：Wave 8～9 落地后将公共模板展开纯函数从 `features/chat/composer/template-expansion.ts` 下沉至 `src/shared/prompt-template.ts`，确保设置页快捷模板预览与输入舱展开复用单一真相源且遵守前端分层禁跨 feature 规则；在 `T-162` 对 `e2e/settings-providers-policy.spec.ts` 执行白区瘦身，接入设置页第 5 分类 4 子视图亮/暗双模式视觉与控件宽度断言并保持单文件 `565 / 720` 行、全 `e2e/` `2889 / 2950` 行（`test_guards.py` `splitlines()` 口径）。

## 进展

- 2026-12-14：ADR-0032、`T-149`～`T-162` 规格与串并行执行计划已冻结启动。
- 2026-12-14：全部 14 项任务（`T-149`～`T-162`，PR #282～#294 及本收尾 PR）已实现并合入/就绪：`T-149` (#282)、`T-150` (#283)、`T-151` (#284)、`T-152` (#285)、`T-153` (#286)、`T-154` (#288)、`T-155` (#287)、`T-156` (#290)、`T-157` (#291)、`T-158` (#289)、`T-159` (#292)、`T-160` (#293)、`T-161` (#294)、`T-162`（本 PR）。`arch-baseline.json#dead_exports` 中 ADR-0032 相关导出已全部清零，`settings-providers-policy.spec.ts` 与 `smoke.spec.ts`（12/12）在亮/暗双模式截图验收全绿，ADR-0032 状态已更新为 `accepted` 并归档本执行计划至 `docs/exec-plans/completed/`。
