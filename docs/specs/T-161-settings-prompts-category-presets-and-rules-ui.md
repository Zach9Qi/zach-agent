---
status: todo
updated: 2026-12-14
task: T-161
---

# T-161：设置页第 5 分类「指令与技能」壳层、全站搜索与「预设与画像」「规则」前两子视图 UI

## 目标

在设置页左侧新增第 5 独立分类「指令与技能」并接入全站跨分类搜索，落地 `use-prompt-assets` 状态层与 `SegmentedControl` 顶部切换壳层及前两子视图（「预设与画像」「规则」），同时打通输入舱预设胶囊右上齿轮直达本分类的联动（契约见 [ADR-0032](../architecture/adr/0032-prompt-and-skill-system.md) 第 5 节与 [patterns.md](../design/patterns.md) 第 7 节）。

## 范围

- **做**：
  - `src/types/ui-navigation.ts`：`SettingsTabId` 联合类型增补 `"prompts"`。
  - `src/features/settings/`：
    - `settings-index.ts`（含同步更新 `settings-index.test.ts`）、`SettingsSidebar.tsx`（`tabRefs` 扩展承接第 5 项焦点与键盘导航）、`SettingsView.tsx`：设置分类由 4 项扩为 5 项（`通用` / `模型广场` / **`指令与技能`** / `安全与权限` / `关于`），延续按需懒挂与 `hidden` 保活草稿，接入全站 `SearchField` 静态关键词与动态资产名称跨分类搜索；
    - `src/features/settings/prompts/use-prompt-assets.ts`：带序号防竞态的状态 hook，封装 `getPromptAssetsSnapshot`、`savePromptAsset`、`deletePromptAsset`、`updatePromptSettings`、`openPromptAssetsDir`；
    - `src/features/settings/prompts/PromptAssetsSection.tsx`：在 `760px` 画布顶部渲染 `SegmentedControl`（本任务挂载「预设与画像」「规则」两项，无空壳占位项；分组头部操作槽提供「打开目录」入口）；
    - `PresetsAndProfileView.tsx`：全局默认预设 `Select`（`field` 240px 宽，含「通用」/「代码助手」/自定义预设，即时保存）、兼容外部项目指令（`AGENTS.md`/`CLAUDE.md`）`Switch`（即时保存）、用户画像 `profile.md` 行与编辑 `Dialog`、角色预设列表（内置「代码助手」标只读并提供「复制为自定义预设」，自定义预设支持新建/编辑 `Dialog` 与删除确认 `Dialog`）；
    - `RulesView.tsx`：全局规则列表（支持开关即时启停、新建/编辑 `Dialog` 与删除确认）+ 已信任空间只读规则展示（若有）+ 预算截断/解析诊断内联提示条。
  - `src/app/App.tsx`：向 `ChatWorkspace` 传入 `T-154` 预透传的 `onOpenPromptSettings={() => openSettings("prompts")}`，点亮输入舱预设胶囊右上线性跳转图标（与模型胶囊跳模型广场同构；**零修改 `ChatWorkspace.tsx`、`ChatComposer.tsx` 与 `PresetSwitcher.tsx`**）。
  - `docs/design/patterns.md`：同步登记设置页 5 分类与「指令与技能」布局规范。
  - `harness/arch-baseline.json`：移除本任务已消费的 `getPromptAssetsSnapshot`、`savePromptAsset`、`deletePromptAsset`、`updatePromptSettings`、`openPromptAssetsDir` 死导出条目（仅留 `importSkillDirectory` 待 `T-162` 清零）。
- **不做**：
  - 不在本任务堆入「技能」「快捷模板」后两子视图与 E2E 扩充（归 `T-162` 控制单 PR 体量 `<= 800` 行）；不改 `src/features/chat/` 下任何文件（与 `T-160` 在 Wave 8 并行零冲突）；不在主工作台左栏底部新增入口。

## 行为规格

1. **5 分类设置页与跨分类搜索**：设置左侧呈现 5 项分类且选中态与懒挂保活行为同构；在侧栏 `SearchField` 键入「预设」「画像」「代码助手」「规则」「指令」或任意自定义预设/规则名称，可跨分类命中「指令与技能」并一键跳转。
2. **即时保存与失败回滚**：切换全局默认预设 `Select`、外部指令兼容 `Switch` 或单条规则启停 `Switch` 均自动即时保存，不设底部常驻“保存”大按钮；后端返回错误时立即回滚乐观值并在触发位置附近呈内联 `role="alert"`。
3. **内置只读与 Dialog 表单合规**：内置「代码助手」不提供删除/覆写按钮，提供「复制为自定义预设」预填新建表单；删除确认 `Dialog` 默焦「取消」、主危险按钮用 `variant="destructive"`；所有 `SettingsRow` 表单控件严格使用 `CONTROL_WIDTH_CLASS`（`field` 240px × 32px）与无头原语（`Select`/`Switch`/`TextField`/`SegmentedControl`/`Dialog`），零原生 `<select>` 或行内原生 `<input>`/`<textarea>`。
4. **左栏极简与预设胶囊联动**：主工作台左栏底部仍仅保留「设置」；点击输入舱预设胶囊右上线性图标直达设置页并自动聚焦「指令与技能」分类。

## 验收项

| 编号 | 行为与结果 | 归属层 | 验证命令 |
|---|---|---|---|
| A1 | 5 分类导航、跨分类搜索命中、「预设与画像」「规则」即时保存与失败回滚、内置只读/复制与 `PresetSwitcher` 直达联动单测通过 | 前端设置页与状态单测 | `bun run test -- src/features/settings src/features/chat/composer` |
| A2 | 改动顶层设置页壳层，定向 `e2e/smoke.spec.ts` 回归通过且 `design-guard`/前端卫生/全量门禁全绿；基于主会话内置浏览器核对亮/暗双模式符合 [anti-patterns.md](../design/anti-patterns.md) 第 2 节 | 顶层壳层定向 E2E + 静态守卫 + 双模式视觉核查 | `bun run test:e2e -- e2e/smoke.spec.ts; bun run lint; python harness/bin/hx.py gate` |

## 设计要点

- **受控体量与组件复杂度**：遵循 `G-06`（单组件 `useState <= 8`、`useRef <= 8`、`Props <= 15`），将表单草稿与请求状态收拢至 `use-prompt-assets.ts` 与独立 Dialog 组件，每个 TSX 文件控制在 350 行以内。
- **Wave 8 并行边界**：因 `T-154` 已预先打通 `ChatWorkspaceProps -> ChatComposerProps -> PresetSwitcher` 的可选 `onOpenPromptSettings`，本任务零修改 `src/features/chat/` 下任何文件；若与 `T-160` 并行开发，两任务仅在 `harness/arch-baseline.json#dead_exports` 的 `getPromptAssetsSnapshot` 处交汇，后合入方做 1 行 rebase 即可零冲突。

## 待澄清

- 无。
