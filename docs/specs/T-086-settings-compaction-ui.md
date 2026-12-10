---
status: done
updated: 2026-12-10
task: T-086
---

# T-086 设置页上下文压缩配置与服务商模型窗口覆写 UI

## 目标

让用户在设置页中开启或关闭上下文自动压缩、调整 50%–85% 触发阈值，并在模型广场服务商配置弹窗中按模型覆写或清除自定义上下文窗口上限。

## 范围

- 做：
  - 在设置页「通用」分类紧接「执行」分组下方新增「上下文压缩」分组（`CompactionSettingsGroup.tsx`），提供「自动压缩上下文」即时开关与开启态可见的「自动压缩触发阈值」数值输入与保存按钮。
  - 在 `SettingsView` 与 `App` 接入 `runtime.handleSetCompactionSettings`（`set_compaction_settings` IPC）。
  - 在 `settings-index.ts` 新增通用上下文压缩分组关键词索引（`GENERAL_COMPACTION_KEYWORDS`、`generalCompaction`）及模型广场上下文窗口覆写关键词。
  - 扩展 `provider-profile-draft.ts`，支持 `modelContextWindowInputs` 草稿初始化、整数边界校验（`1_024..=10_000_000` 或留空清除）、模型删除同步清理及 `buildSaveProfilePayload` 规范化输出。
  - 在 `ProviderModelsGroup.tsx` 与 `ProviderProfileDialog.tsx` 中为每个模型行增加克制的上下文窗口覆写入口与行内原位展开编辑子行，提交时统一校验并在出错时自动定位展开对应模型行、于弹窗底栏报错阻止提交。
  - 同步补齐 `src/test/tauri-mock-core.ts` 中 `save_provider_profile` 对 `modelContextWindows` 的边界与键校验，以及对应纯函数与组件接线单测。
  - 完成上下文管理计划收尾：返回对话页时同步刷新 `contextStatus`，将 [ADR-0025](../architecture/adr/0025-context-management-and-compaction.md) 更新为 `accepted`，并将执行计划归档至 [completed/context-management.md](../exec-plans/completed/context-management.md)。
- 不做：
  - 不修改聊天区上下文状态指示、`/compact` 交互与压缩分割线（已在 [T-085](T-085-chat-compaction-ui.md) 完成）。
  - 不修改 Rust 后端契约与数据库 Schema（已在 `T-082`–`T-084` 完成）。

## 行为规格

1. **通用设置 → 上下文压缩**：
   - 给定桌面端已加载 `runtimeStatus`（默认 `autoCompactEnabled: true`、`autoCompactThresholdPercent: 85`），当进入「通用」分类时，展示「上下文压缩」分组，含「自动压缩上下文」开关（开启态）与「自动压缩触发阈值」行（回显 `85`）。
   - 当切换「自动压缩上下文」开关时，立即调用 `onSetCompactionSettings({ autoCompactEnabled: next, autoCompactThresholdPercent: persistedThreshold })`（不携带未保存的草稿阈值）；关闭后隐藏阈值行；若 IPC 失败，开关回滚至切换前状态并在分组下方以 `role="alert"` 内联报错。
   - 当自动压缩开启且用户在阈值框输入并点击保存或按回车时，先以 `parseBoundedIntInput` 校验整数闭区间 `50..=85`（遵循 [ADR-0025](../architecture/adr/0025-context-management-and-compaction.md) “仅可提前”规则）；非法值直接内联报错且不发 IPC；合法值调用 `onSetCompactionSettings({ autoCompactEnabled: true, autoCompactThresholdPercent: value })` 并展示保存结果，失败时内联报错。
   - 当处于非桌面预览或 `runtimeLoading` 初始读取态时，禁用写控件并展示与 `ExecutionStepsGroup` 一致的状态提示。
2. **模型广场弹窗 → 按模型上下文窗口覆写**：
   - 给定编辑或新建服务商弹窗中的可用模型列表，每行右侧提供上下文窗口入口按钮：未覆写时显示轻量入口，已覆写且为合法整数时显示紧凑缩写（如 `128k`、`200k`、`1M`），输入非法草稿时以危险语义色提示。
   - 当点击某模型的窗口入口时，在该模型行下方原位展开编辑子行（复用 `TextField`），支持输入整数、按回车或点击「完成」收起、按 Escape 仅收起子行不关闭弹窗，以及点击「恢复默认」清空覆写。
   - 当移除模型或切换新建预设时，同步清理对应或已不存在模型的覆写键；当编辑弹窗提交时，统一校验全部非空窗口输入（闭区间 `1_024..=10_000_000`），若存在非法项则清除模型筛选并自动展开对应模型行、在弹窗底栏 `role="alert"` 报错并阻止提交；全部合法时经 `buildSaveProfilePayload` 以规范化 `Record<string, number>` 提交保存。
3. **跨分类搜索**：
   - 当在设置搜索框输入“上下文压缩”“自动压缩”“触发阈值”“compact”等词时，精准命中通用页上下文压缩分组；输入“上下文窗口”“modelContextWindows”等词时命中模型广场分类。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `provider-profile-draft` 与 `settings-index` 纯函数单测通过，覆盖窗口覆写边界（`< 1024`、`> 10_000_000`、非整数、留空清除）、模型删除清理、payload 构造与搜索路由 | `bunx vitest run src/features/settings/provider-profile-draft.test.ts src/features/settings/settings-index.test.ts` |
| A2 | 设置页与服务商弹窗组件接线单测通过，覆盖自动压缩开关即时保存/失败回滚、阈值 `50–85` 校验、模型窗口覆写编辑/恢复默认与非法值拦截展开 | `bunx vitest run src/features/settings/SettingsView.test.tsx src/features/settings/SettingsView.providers.test.tsx` |
| A3 | 类型检查、ESLint（含 `design-guard`、`arch-guard`、`boundaries`）与仓库门禁全绿 | `bun run typecheck`、`bun run lint`、`python harness/bin/hx.py gate` |
| A4 | UI 样式只使用 `docs/design/tokens.md` 语义类，`design-guard` 零未豁免报错，控件宽度遵循 `e2e/layout-invariants.ts` 档位约束，亮/暗双模式对照 `docs/design/anti-patterns.md` 第 2 节无反模式 | `bun run lint`、`bunx vitest run src/test/design-guard.test.ts src/test/frontend-hygiene.test.ts` |

## 设计要点

- 契约依据：[ADR-0025](../architecture/adr/0025-context-management-and-compaction.md) 第 1、5 节；IPC 类型位于 `src/types/ipc-provider.ts`（`RuntimeStatusDto`、`SetCompactionSettingsInput`、`ProviderProfileDto.modelContextWindows`、`SaveProviderProfileInput.modelContextWindows`），运行时写入封装位于 `src/app/hooks/use-runtime-settings.ts`（`handleSetCompactionSettings`）。
- 组件划分：新增独立 `src/features/settings/CompactionSettingsGroup.tsx` 保持与 `ExecutionStepsGroup.tsx` 同构的草稿作用域同步与状态提示；阈值保存按钮通过 `aria-label="保存阈值"` 与执行步数「保存」按钮区分可访问名称。
- 草稿与校验：在 `ProfileDraft` 中以 `modelContextWindowInputs: Record<string, string>` 暂存原始文本输入，允许非法草稿保留在输入框中供修正，并由 `validateDraftModelContextWindows` 在提交前统一转换并定位错误模型行。
- 控件合规：全部输入复用 `TextField`（阈值行采用 `width="compact"`，模型子行采用 `width="fill"`），零原生 `<input>`，零多余说明小字。

## 待澄清

无。
