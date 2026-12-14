---
status: done
updated: 2026-12-14
task: T-162
---

# T-162：设置页「技能」「快捷模板」后两子视图、双模式 E2E 验收与 ADR-0032 归档收尾

## 目标

在设置页「指令与技能」补齐「技能」（含目录打开、文件夹选择与拖拽导入标准 Skill 目录）与「快捷模板」后两子视图，完成全量控件宽度与亮/暗双模式 E2E 回归验收，并将 ADR-0032 定稿为 `accepted`、将执行计划归档至 `completed/`（契约见 [ADR-0032](../architecture/adr/0032-prompt-and-skill-system.md) 第 5 节与 [patterns.md](../design/patterns.md) 第 7 节）。

## 范围

- **做**：
  - `src/features/settings/prompts/`：
    - `PromptAssetsSection.tsx`：顶部 `SegmentedControl` 扩齐 4 个子视图（`预设与画像` / `规则` / `技能` / `快捷模板`）；
    - `SkillsView.tsx`：展示全局与已信任空间技能清单（来源作用域、触发方式 `自动 / 仅手动`、缺失工具依赖提示、诊断警告）、分组头提供「导入技能」文件夹选择按钮与「打开目录」入口、支持拖放本地目录触发 `importSkillDirectory`（冲突时弹出确认 `Dialog` 决定是否覆盖）、支持删除全局技能（空间只读技能不可删除）；
    - `TemplatesView.tsx`：展示全局与已信任空间快捷模板清单（`/name`、参数列表、描述），支持新建/编辑 `Dialog`（含单遍展开即时预览）与删除确认 `Dialog`；
    - `settings-index.ts`：补齐「技能」「快捷模板」「导入技能」等静态搜索词及动态技能/模板名检索。
  - `harness/arch-baseline.json`：清零最后 1 项死导出 `src/services/prompts.ts#importSkillDirectory`。
  - `e2e/settings-providers-policy.spec.ts`：先按 [测试策略](../quality/testing-strategy.md) 白区瘦身规则清理本文件内已被 Vitest 覆盖的冗余纯 Mock 表单步骤（腾出 `>= 40` 行余量）或合并复用既有设置巡检用例，再接入第 5 分类「指令与技能」4 子视图切换、`assertSettingsControlWidths` 对齐不变量及亮/暗双模式截图（严格控制单文件 `<= 720` 行、全 `e2e/*.spec.ts` 总计 `<= 2950` 行，绝不新增第 7 个 E2E 文件、不放宽 `policy.json`）。
  - 文档归档：待 `T-157`、`T-160`、`T-161` 与本任务验收全部通过后，将 [ADR-0032](../architecture/adr/0032-prompt-and-skill-system.md) 状态改为 `accepted`（同步更新 `docs/architecture/adr/README.md`），将执行计划移至 `docs/exec-plans/completed/prompt-and-skill-system.md` 并更新 `docs/exec-plans/README.md` 与 `docs/design/patterns.md`。
- **不做**：
  - 不修改 Rust 后端、IPC 契约或 `harness/policy.json` 预算阈值；不实施 P4（M2 Capability Pack 与 M3 知识库条件规则）。

## 行为规格

1. **技能导入与冲突保护**：点击「导入技能」或拖入本地 Skill 目录调用 `importSkillDirectory({ sourceDir, overwrite: false })`；若源目录缺失合法 `SKILL.md`、含符号链接或超限，在触发区附近内联 `role="alert"` 明确报出后端原因；若返回同名冲突，弹出标准确认 `Dialog`（默焦「取消」）经用户确认后才传 `overwrite: true`。
2. **快捷模板 CRUD 与只读区分**：用户可新建、编辑、删除全局快捷模板，空间级模板明确标注只读不显示删除按钮；编辑表单校验必填标题/正文与非法 ID，失败统一在弹窗底栏报错。
3. **E2E 与预算严守**：`e2e/settings-providers-policy.spec.ts` 覆盖第 5 分类「指令与技能」4 子视图与 `assertSettingsControlWidths`，单文件 `<= 720` 行且全 `e2e/` 总计 `<= 2950` 行；`dead_exports` 中 ADR-0032 相关条目全部归零。
4. **文档闭环**：ADR-0032 状态更新为 `accepted`，执行计划移入 `completed/` 并记录最终实测与收尾结论，全仓 `hx check docs` 零孤立文档与失效链接。

## 验收项

| 编号 | 行为与结果 | 归属层 | 验证命令 |
|---|---|---|---|
| A1 | `SkillsView` 导入/冲突覆盖/错误态、`TemplatesView` CRUD 与 `settings-index` 技能/模板搜索单测通过 | 前端设置页单测 | `bun run test -- src/features/settings` |
| A2 | `e2e/settings-providers-policy.spec.ts` 覆盖设置页第 5 分类控件宽度与亮/暗双模式且不超 E2E 行数上限 | 浏览器 E2E（扩充既有 spec） | `$env:E2E_SCREENSHOTS="1"; bun run test:e2e -- e2e/settings-providers-policy.spec.ts` |
| A3 | `dead_exports` 清零、`design-guard` 零违规、文档归档无断链及仓库全量门禁全绿，亮/暗双模式截图核查符合 [anti-patterns.md](../design/anti-patterns.md) 第 2 节 | 静态守卫 + 双模式视觉核查 + 全量门禁 | `bun run lint; bun run test -- src/test/frontend-hygiene.test.ts; python harness/bin/hx.py gate` |

## 设计要点

- **E2E 预算精控**：按 `test_guards.py` 实测 `origin/main` 基线，全 `e2e/*.spec.ts` 合计 `2918 / 2950` 行（仅余 32 行；`settings-providers-policy.spec.ts` 为 `594 / 720` 行）。因此本任务绝不直接追加 60+ 行新用例，而是先瘦身既有纯 Mock CRUD 重复段（白区可直删，零 waiver）腾出空间，并将第 5 分类「指令与技能」与 `assertSettingsControlWidths` 验证并入既有设置布局巡检流，确保净增严格受控在 `<= 2950` 总行上限内；详细业务 CRUD 交互覆盖放在 Vitest 组件单测。
- **原生拖放复用**：技能目录拖放遵循 ADR-0031 路径，通过 `src/services/` 封装 `getCurrentWebview().onDragDropEvent`（`services` 层唯一允许导入 `@tauri-apps/*`），不绕过前端分层 lint。

## 待澄清

- 无。
