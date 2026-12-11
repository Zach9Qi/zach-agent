---
status: done
updated: 2026-12-12
task: T-097
---

# T-097 前端模型元数据展示与单模型稀疏覆写 UI

## 目标
在服务商广场卡片、连接配置弹窗模型列表与聊天模型切换器中直接展示解析后的模型展示名、上下文上限（含来源语义）及百万 Token 美元单价，并支持按模型完整编辑与清空 `displayName`、`contextWindow`、`maxOutputTokens` 与平面 `pricing` 覆写。

## 范围
- **做**：
  - 在 `src/shared/model-metadata.ts` 提供统一 USD/1M 单价紧凑格式化（`formatUsdPerMillion` / `formatModelPricingCompact`，免费显示 `$0`、小单价保留有效小数、无定价省略）、上下文窗口紧凑格式化（`200k` / `1M`）与元数据来源语义描述纯函数。
  - 扩展 `ProfileDraft`、`src/features/settings/model-overrides-draft.ts` 与 `ModelOverrideControl.tsx`，在保存、同步模型、移除模型与切换预设时完整维护 `modelOverrides`（剔除空条目），支持按模型原位编辑与清空 `displayName`、`contextWindow`（`1_024..=10_000_000`）、`maxOutputTokens`（`1..=2_000_000`）与平面 `pricing`（`inputPerMillion` / `outputPerMillion` 必填，可选 `cacheReadPerMillion` / `cacheWritePerMillion`，范围 `0..=100_000`），同步接入 `SyncProviderModelsResult.resolvedModels` 实现同步后保存前即时预览。
  - 在 `ProviderPlazaCard` 与 `ProviderModelsGroup` 展示 `resolvedModels` 展示名（与模型 ID 不同时展示）、上下文上限（区分 `目录` / `推断` / `覆写` / `默认` 语义）与百万 Token 美元单价。
  - 在 `ModelSwitcherRow` 内以 `muted` 等宽数字紧凑展示上下文上限与百万 Token 美元单价，保持 `h-7` 单行高度与浮层定高布局不变，并支持按 `displayName` 检索模型。
- **不做**：
  - 不修改任何 Rust 后端代码、SQLite Schema 或 Tauri IPC 契约（由 ADR-0027 第 1 批已完成，会话计费落盘与账单展示归第 3 批）。
  - 不做 CNY 实时汇率换算，不复制目录快照到前端。

## 行为规格
1. **美元单价与上下文紧凑格式化**
   - **给定**任意合法的 `ModelPricingDto` 或上下文 Token 数
   - **当**格式化单价与上下文窗口时
   - **那么**免费模型（输入与输出均为 `0`）显示 `$0`，普通价显示 `$3 / $15`，小单价保留有效小数避免四舍五入为 `$0` 或输出科学计数法，无定价则省略；上下文窗口统一为 `200k` / `1M` 格式。
2. **服务商卡片与弹窗模型元数据展示**
   - **给定** `ProviderProfileDto.resolvedModels` 或 `SyncProviderModelsResult.resolvedModels` 已返回模型元数据
   - **当**渲染服务商广场激活卡片（或单模型已解析卡片）及连接配置弹窗模型列表时
   - **那么**展示名与模型 ID 不同时展示展示名，并呈现上下文上限、来源语义（`目录`/`推断`/`覆写`/`默认`）及百万 Token 美元单价；未提供 `resolvedModels` 时保持静默退化，不伪造默认值。
3. **单模型覆写编辑、校验与生命周期清理**
   - **给定**用户在连接配置弹窗打开某个模型的覆写子行
   - **当**编辑或清空 `displayName`、`contextWindow`、`maxOutputTokens` 或平面 `pricing` 时
   - **那么**行内即时预览生效变化；点击「恢复默认」清空该模型全部覆写字段；提交时按后端边界校验并定位首个非法模型自动清筛选展开报错；保存、同步模型、移除模型与切换预设时准确维护 `modelOverrides` 并剔除全空条目。
4. **会话模型选择器行内展示**
   - **给定** `ModelSwitcher` 中模型存在 `resolvedModels` 元数据
   - **当**在服务商列表、收藏、最近使用或全局搜索结果渲染 `ModelSwitcherRow` 时
   - **那么**行内右侧以 `muted` 等宽数字紧凑展示上下文上限与美元单价，不撑高 `h-7` 行高，不破坏按钮可访问名称与模型名字体规则。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | USD 单价格式化、来源标签与上下文窗口紧凑格式化纯函数通过底层单测 | `bun run test -- src/shared/model-metadata.test.ts` |
| A2 | `modelOverrides` 草稿校验、空条目剔除、同步/移除/切预设清理与 `resolvedModels` 预览合并通过单测 | `bun run test -- src/features/settings/provider-profile-draft.test.ts` |
| A3 | `ProviderPlazaCard`、`ProviderModelsGroup`、`ProviderProfileDialog` 与 `ModelSwitcher` 展示及交互测试通过，且不锁样式类名 | `bun run test -- src/features/settings/SettingsView.providers.test.tsx src/features/settings/SettingsView.plaza.test.tsx src/features/chat/ChatWorkspace.model-switcher.test.tsx src/features/chat/model-switcher-filter.test.ts` |
| A4 | `design-guard`、`arch-guard`、`frontend-hygiene` 与 `python harness/bin/hx.py gate` 全绿；亮/暗双模式视觉符合 `docs/design/anti-patterns.md` 第 2 节 | `python harness/bin/hx.py gate --base main` |

## 设计要点
- 将跨 `settings` 与 `chat` 复用的纯格式化函数落在 `src/shared/model-metadata.ts`，遵守 ESLint `boundaries` 单向分层约束。
- 拆分 `src/features/settings/model-overrides-draft.ts`（纯校验/草稿归并）与 `src/features/settings/ModelOverrideControl.tsx`（`ModelOverrideButton` + `ModelOverrideSubRow`），控制组件 `useState`/`Props` 数量在 `arch/component-complexity` 上限内，零 `design-waiver`。

## 待澄清
无
