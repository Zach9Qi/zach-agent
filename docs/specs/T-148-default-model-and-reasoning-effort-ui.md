---
status: done
updated: 2026-12-14
task: T-148
---

# T-148：模型广场「默认模型与思考」设置 UI、弹窗解耦与对话重置连线

## 目标

在「模型广场」落地「默认模型与思考」设置分组与可检索模型选择器，清理服务商编辑/删除弹窗残留的「全局使用中/首选模型」语义，并将新建对话重置、空草稿态自动重套用、输入舱重开恢复 `defaultReasoningEffort ?? "high"` 与失效提示完整接入工作台（产品意图见 [vision.md](../product/vision.md)）。

## 范围

### 涉及边界

- `src/features/settings/`：`ProviderProfilesSection.tsx`、新增 `DefaultModelAndReasoningGroup.tsx`（含可检索指定模型选择器）、共享名称消歧辅助（复用自 `model-test-helpers.ts`）、`settings-index.ts`、`ProviderModelsGroup.tsx`、`ProviderProfileDialog.tsx`、`provider-profile-draft.ts`、`ProviderDeleteDialog.tsx`、`state/use-runtime-settings.ts` 及相关单测。
- `src/app/hooks/use-workbench-controller.ts`：新建对话与空草稿态设置保存后调用 `apply_chat_defaults`。
- `src/features/chat/`：`model-switcher/use-model-switcher.ts`、`model-switcher/ModelSwitcher.tsx`、`composer/ChatEmptyState.tsx` 及单测。
- `src/test/tauri-mock/defaults.ts` 与 `harness/arch-baseline.json`：对齐 `makeDefaultStatus.reasoningEffort` 默认 `"high"`，清空 `T-147` 临时登记的 `dead_exports`。
- `docs/design/patterns.md` 与 `e2e/settings-providers-policy.spec.ts`：更新模型广场结构与宽度规范，扩充 E2E 与亮/暗双模式截图核查。

### 不做

- 不修改 Rust 后端契约与持久化逻辑（由 `T-147` 完成）；不重新引入 `ProviderPlazaCard` 的「使用中」徽章或单模型详情（已在 PR #271 移除）。
- 不新建第 7 个 E2E 文件（受 `harness/policy.json` 的 `e2e_max_files: 6` 限制）。

## 行为规格

1. **模型广场分组顺序与显隐**：`ProviderProfilesSection.tsx` 按「已添加服务商」→「快速添加」→「默认模型与思考」→「模型测试」顺序编排；无论 `profiles` 是否为空，「默认模型与思考」均常驻显示。
2. **「默认模型与思考」分组控件（遵循 [tokens.md](../design/tokens.md) 与 [patterns.md](../design/patterns.md)）**：
   - **第 1 行「默认模型」**：`SegmentedControl`（`size="md"`，32px）提供「最近使用」（`recent`）/「指定模型」（`manual`）。从 `recent` 切至 `manual` 时仅先切入本地未提交草稿并展开第 2 行（占位「请选择默认模型」），**不向后端发送非法 `{ mode: "manual", defaultModel: null }`**；在选定模型前切回 `recent` 直接退出草稿，否则立即调用 `setDefaultModelPolicy({ mode: "recent", defaultModel: null })`。
   - **第 2 行「指定模型」**（仅有效策略为 `manual` 时显示）：受 `CONTROL_WIDTH_CLASS.field`（`data-control-width="field"`，240px × 32px）约束的组合框触发器（`role="combobox"`），弹出 `Portal` + `shadow-popover`（`z-50`，`useDismissibleLayer`）内含 `SearchField`（`size="sm"`）与服务商分组列表；复用 `resolveProviderDisplayLabels` 与 `findDuplicateModelNames` 区分同名模型与同主机名服务商。选择即调用 `setDefaultModelPolicy`。当 `defaultModelMode === "manual" && defaultModel === null` 时，显示内联提示「原指定的默认模型已失效，请重新指定」。无任何可选模型时呈现空/禁用引导。
   - **第 3 行「默认思考等级」**：`Select`（`size="md"`，`field` 宽度 240px × 32px）列出「关闭」（映射 `null`）与「低」「中」「高」「极高」「最大」（`low`/`medium`/`high`/`xhigh`/`max`），即时调用 `setDefaultReasoningEffort`；失败时回滚乐观值并显示内联 `role="alert"`。
3. **设置搜索索引**：`settings-index.ts` 收录「默认模型」「最近使用」「指定模型」「默认思考等级」「思考等级」「推理强度」等关键词命中 `providers`（模型广场），搜索命中时 `ProviderProfilesSection` 保持展示。
4. **服务商弹窗与删除确认去耦合**：
   - `ProviderModelsGroup.tsx`、`ProviderProfileDialog.tsx`、`ProviderProfilesSection.tsx` 与 `provider-profile-draft.ts` 移除 `preferredModel`、`onSelectPreferredModel` 及模型行内 `✓ 首选模型` 整行点击/勾选 UI。
   - `ProviderDeleteDialog.tsx` 移除 `isActiveProfile` 参数与「当前正在使用此服务商」类文案，不再暗示全局“使用中服务商”。
5. **新建对话、空草稿态同步与输入舱恢复**：
   - `use-runtime-settings.ts` 暴露带序号防竞态（`statusSeqRef`）的 `setDefaultModelPolicy`、`setDefaultReasoningEffort`、`applyChatDefaults`。
   - `use-workbench-controller.ts`：点击「新建对话」时调用 `applyChatDefaults()` 重套用默认模型与默认思考等级；在设置页保存默认模型策略或默认思考等级后，若当前处于空草稿态（`activeSessionId === null && !isStreaming`），自动调用 `applyChatDefaults()` 同步刷新空输入舱。
   - `use-model-switcher.ts`：聊天输入舱关闭思考后再次开启时，优先恢复为 `runtimeStatus?.defaultReasoningEffort ?? "high"`（若当前模型支持档位不含该值，按模型支持列表兜底），不再硬编码回退 `"medium"`。
   - `ChatEmptyState.tsx` 与 `ModelSwitcher.tsx`：当存在已配置服务商且 `defaultModelMode === "manual" && defaultModel === null`（且未临时切出可用模型）时，展示明确的重指定引导或快速临时选型提示，区分于“完全未配置服务商”。
6. **基线清理与文档更新**：`src/test/tauri-mock/defaults.ts` 对齐 `reasoningEffort: "high"`；从 `harness/arch-baseline.json#dead_exports` 移除 `T-147` 临时登记的 3 个 `settings.ts` 导出；同步更新 `docs/design/patterns.md` 模型广场分区结构说明。

## 验收项

| 编号 | 行为与结果 | 归属层 | 验证命令 |
|---|---|---|---|
| A1 | 「默认模型与思考」分组顺序/草稿拦截/搜索筛选/失效提示/即时保存与回滚、搜索索引、弹窗移除 `✓ 首选模型`、删除弹窗文案、空草稿重套用与关闭重开思考恢复逻辑通过 | 前端组件与 hook 单测 | `bun run test -- src/features/settings src/features/chat` |
| A2 | `e2e/settings-providers-policy.spec.ts` 验证模型广场控件宽度不变量（`assertSettingsControlWidths`）、默认模型与思考等级持久化、新建对话重置生效 | 浏览器 E2E（扩充既有 spec） | `$env:E2E_SCREENSHOTS="1"; bun run test:e2e -- e2e/settings-providers-policy.spec.ts` |
| A3 | `design-guard` 零违规（不含原生 `<select>` 或无宽档位 `<input>`），且基于主会话内置浏览器或 `E2E_SCREENSHOTS=1` 亮/暗双模式截图核查符合 [anti-patterns.md](../design/anti-patterns.md) 第 2 节 | 静态守卫 + 双模式视觉核查 | `bun run lint; python harness/bin/hx.py gate` |

## 设计要点

- **受控宽度与 `design-guard` 合规**：`SettingsRow` 内只使用标准 `SegmentedControl`、`Select` 与带 `CONTROL_WIDTH_CLASS.field` / `data-control-width="field"` 的 `DefaultModelPicker` 触发器；禁止在 `SettingsRow` 内直接放置未分层宽度输入框，搜索输入放在 Portal 浮层 `SearchField` 中，确保 `e2e/layout-invariants.ts` 与 `eslint` 双重通过。
- **跨层名称消歧不重复**：将 `resolveProviderDisplayLabels` 与 `findDuplicateModelNames` 从 `model-test-helpers.ts` 提炼为 `src/features/settings/` 下共享辅助函数，同时服务「默认模型选择器」与「模型测试」选择器。
- **E2E 文件与行数预算**：`e2e/settings-providers-policy.spec.ts` 当前约 594 行，受 `harness/policy.json` `e2e_spec_max_lines: 720` 与 `e2e_total_max_lines: 2950` 约束，扩充用例须复用既有辅助方法并控制净增在 ~120 行以内。

## 待澄清

- 无。
