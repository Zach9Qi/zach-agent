---
status: done
updated: 2026-12-08
task: T-063
---

# T-063 模型广场重设计：人性化表达、厂商图标、模型搜索滚动窗与实际连通测试

## 目标
将设置页“模型与连接”升级为更人性化、现代化的**模型广场**，为全部内置厂商与自定义网关提供一眼可辨的单色厂商图标，支持在服务商卡片内展开浏览海量模型（带实时搜索与正常视口高度滚动窗），并接入 `T-061` 提供的 `test_provider_model` 命令实现按模型一键实际连通性测试与延迟展示。

## 范围
- 做：
  - **厂商单色图标原语（零硬编码色值、零 `design-waiver`）**：
    - 新增 `src/lib/ui/provider-icon.tsx` 与 `src/lib/ui/provider-icon.test.tsx`：为全部 7 个内置服务商预设（`anthropic`、`openai`、`deepseek`、`openrouter`、`moonshot`、`zhipu`、`dashscope`）提供单色 `currentColor` 矢量标识，为 `custom` 提供中性 `Server` 图标，同时提供 `ProviderIconTile` 图标容器供服务商卡片与快速接入网格复用。
  - **人性化命名与多处联动**：
    - `src/features/settings/settings-index.ts`、`SettingsSidebar.tsx`、`SettingsView.tsx`：分类名称由“模型与连接”改为**“模型广场”**，导航图标改用 `Blocks`，同步更新 `PROVIDERS_UI_KEYWORDS` 与 `settings-index.test.ts`（保留“模型与连接”等旧词在同义词表内以兼容用户搜索）。
    - `src/features/chat/ModelSwitcher.tsx`：触发器与分组头接入 `ProviderIcon` 单色厂商图标；内置预设分组头不再重复拼接协议后缀（自定义网关保留协议短名）；底部入口改为**“前往模型广场…”**。
  - **接入 `test_provider_model` 前端链路**：
    - `src/app/hooks/use-runtime-settings.ts`、`src/app/App.tsx`、`src/features/settings/SettingsView.tsx`：暴露并透传 `handleTestModel`（调用 `testProviderModel`），在配置保存/删除/刷新后递增失效纪元以防过时探针回写。
  - **模型广场主视图重设计（`ProviderProfilesSection.tsx` + `ProviderPlazaCard.tsx`）**：
    - 顶部操作栏展示 `已添加服务商` 与右侧 `+ 添加服务商` 按钮（移除旧“新增连接配置”伪行）。
    - 空态直接展示**服务商快速接入网格**（含厂商图标 + 名称，点击即打开对应预设的新建弹窗）；已有服务商时在底部提供未添加厂商的紧凑快速接入入口。
    - 每个已配置服务商渲染为独立的精致发丝描边卡片（`rounded-md border border-hairline bg-surface-subtle`，零卡片套卡片）：
      - 头部：厂商图标容器 + 名称 + `使用中` 轻标记（仅激活配置）+ `未配密钥` 琥珀提示（仅缺密钥时，去掉冗余“已存密钥”）+ 精简摘要（模型数量 / 当前模型，仅自定义网关展示主机地址），右侧放行内刷新模型（仅支持列模型时）、编辑、删除与展开/收起模型列表按钮；当前激活服务商默认展开（若仅 1 个服务商或搜索命中该服务商模型亦默认展开）。
      - 展开区（`bg-surface-canvas border-t border-hairline`）：
        - **模型搜索栏**：实时过滤模型（大小写不敏感）并展示 `匹配数 / 总数` 与一键清空；
        - **正常范围滚动窗**：模型列表采用 `max-h-[260px] overflow-y-auto` 独立滚动视口（复用 macOS 细滚动条），避免 50+ 模型把设置页撑成无尽长页；
        - **一键切换与实际连通测试**：点选模型行即调用 `set_active_model` 设为当前模型；每行右侧提供 `测试` 按钮调用 `test_provider_model`，展示 `测试中`（呼吸点）、`已连通 · {latencyMs}ms`（点击可复测）或 `连接失败` + 行下紧凑 `role="alert"` 原因说明；按 `profileId::model` 维护单调序号防乱序，卸载或配置变更/删除时自动忽略迟到响应。
  - **连接弹窗减负与保存前连通测试（`ProviderProfileDialog.tsx`、`ProviderModelsGroup.tsx`、`provider-profile-draft.ts`）**：
    - 清理弹窗副标题与所有自明表单项 `description`（仅在自定义网关改主机且未填新密钥时保留实际条件告警 `ORIGIN_CHANGE_KEY_REQUIRED_MESSAGE`）。
    - 在预设展示处加入 `ProviderIcon`；将 2 项 `流式用量统计` 下拉框改为开关 `Switch`。
    - 弹窗内模型列表视窗增至 `max-h-[240px] overflow-y-auto`，保持关键字筛选并新增**保存前模型连通测试**（携带当前草稿连接参数与输入框临时密钥或已存 `profileId`，修改连接参数或密钥后自动清除过时测试态并递增序列防串写）。
  - **规范与测试**：
    - 更新 `docs/design/patterns.md` 补充模型广场与单色厂商图标规范。
    - 完善组件单测、草稿构建单测与亮/暗双模式 E2E（覆盖多模型搜索、滚动窗、厂商图标与卡片/弹窗连通测试成功/失败/防乱序），并产出亮/暗 PNG 核验视觉质量。
- 不做：
  - 任何后端 Rust / Tauri IPC / capability 变更（已于 `T-061` 完成）。
  - 模型收藏、分组标签或费率元数据展示（不在本任务范围）。
- 删除的行为与对应断言（供 `tests-integrity` 与审查核对）：
  - 将“模型与连接”重命名为“模型广场”，将底部入口由“管理连接与模型…”改为“前往模型广场…”，将旧列表中“新增连接配置”设置行与“新增配置”按钮改为顶部/快速接入的“添加服务商”动作，将 `流式用量统计` 由 2 项 `Select` 改为 `Switch`，移除内置预设在 `ModelSwitcher` 分组头中重复的协议后缀与弹窗内自明 `description`：
    - `src/features/settings/settings-index.test.ts`：同步更新分类标题与 `PROVIDERS_UI_KEYWORDS` 断言（验证“模型广场”为正式标题，同时旧词“模型与连接”作为同义词仍可命中）。
    - `src/features/settings/SettingsView.test.tsx`、`src/app/App.test.tsx`、`src/features/chat/ChatWorkspace.test.tsx`、`e2e/smoke.spec.ts`、`e2e/settings-providers-policy.spec.ts`：更新 Tab 名称（`模型广场`）、按钮名称（`添加服务商` / `前往模型广场...` / `删除 <名称>`）、`流式用量统计` `Switch` 断言与分组头断言，并大幅扩充厂商图标、卡片模型搜索、滚动窗、一键切模型及卡片/弹窗实际连通测试（成功/失败/防乱序/改参重置）断言。

## 行为规格

厂商图标与人性化表达
- 给定 `ProviderIcon` 传入任意 `ProviderPresetId`（7 个内置厂商与 `custom`），那么均渲染对应的 `aria-hidden` 单色 `currentColor` SVG，无硬编码色值。
- 给定进入设置页或打开对话输入舱 `ModelSwitcher`，那么分类名称显示为“模型广场”，各服务商展示对应厂商图标，底部直达入口为“前往模型广场…”。

模型广场卡片、搜索与滚动窗
- 给定已配置多个服务商（含提供 15+ 模型的服务商），那么每个服务商以独立卡片呈现，当前激活服务商默认展开；卡片展开后提供实时搜索框与 `max-h-[260px] overflow-y-auto` 独立滚动视窗，输入关键字即时筛选并展示 `匹配数 / 总数`，无匹配时展示清空入口；点击任意模型即调用 `set_active_model` 切换激活模型。
- 给定当前尚未配置任何服务商，那么模型广场展示各厂商预设快速接入网格，点击某厂商卡片即打开预选该厂商的新建弹窗。
- 给定点击服务商卡片头部刷新按钮（仅 `supportsModelListing === true` 显示），那么调用 `onRefreshModels(profile.id)` 刷新模型列表并更新状态提示，刷新失败时内联报错。

实际模型连通测试（卡片与弹窗）
- 给定用户在服务商卡片展开列表内点击某模型的“测试”按钮，那么调用 `test_provider_model`（传 `profileId`、`preset`、可选 `custom`、`model`，不传 `apiKey`），进行中展示“测试中”呼吸态，成功后展示 `已连通 · {latencyMs}ms`，失败后展示 `连接失败` 与该行下方紧凑 `role="alert"` 原因，点击可复测；并发测试多个模型互不阻塞，过期/乱序响应或配置编辑/删除后的迟到结果不会回写覆盖最新状态。
- 给定用户在新增或编辑服务商弹窗内点击某模型的“测试”按钮，那么调用 `test_provider_model`（携带草稿 `preset`、`custom`、输入的 `apiKey` 及编辑态 `profileId`、`model`），支持保存前验证连通性；当用户修改 `preset`/`protocol`/`baseUrl`/`authMode`/`apiKeyInput` 后，已有的弹窗测试状态自动失效且在途旧响应被丢弃。
- 给定弹窗内自定义 OpenAI Chat 配置展开高级选项，那么“流式用量统计”以 `Switch` 控件呈现，切换后按契约写入 `includeUsage`（开启省略、关闭传 `false`）。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `ProviderIcon`、草稿 `buildTestModelPayload` 与 `settings-index` 单测全绿 | `bun run test -- src/lib/ui/provider-icon.test.tsx src/features/settings/provider-profile-draft.test.ts src/features/settings/settings-index.test.ts` |
| A2 | 模型广场卡片展开/搜索/滚动窗/一键切换/卡片刷新/卡片与弹窗实际连通测试（含成功/失败/并发防乱序/改参失效）、快速接入网格、`ModelSwitcher` 图标与 `App` 链路单测全绿 | `bun run test -- src/features/settings/ src/features/chat/ChatWorkspace.test.tsx src/app/App.test.tsx` |
| A3 | 亮/暗双模式 E2E 与视觉核验：覆盖模型广场厂商图标、多模型搜索滚动窗、卡片与弹窗连通测试及 `ModelSwitcher` 图标，产出亮/暗 PNG 核对 `docs/design/anti-patterns.md` 第 2 节；`design-guard` 零未豁免报错 | `bun run test:e2e -- e2e/settings-providers-policy.spec.ts e2e/smoke.spec.ts` 与 `bun run lint` |
| A4 | 全工作区门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点
- 探针状态隔离与防乱序：新增纯函数/轻量 helper（如 `buildTestModelPayload` 与单调序号 `probeSeqRef`）分别管理卡片级与弹窗级模型探针；卡片级在 `profile.id` 被编辑保存、删除或刷新时递增该 `profile.id` 的失效纪元，弹窗级在连接参数指纹（`preset|protocol|baseUrl|authMode|apiKeyInput|savedKeyConfigured`）变化时递增纪元并清空展示态，杜绝跨配置或改密钥后旧成功态误留。
- 风险 `medium`：纯前端模型广场 UI 重设计与 `test_provider_model` 接入，零后端/IPC/capability 改动。

## 待澄清
（无；人类已于 2026-12-08 明确提出：改名为“模型广场”、增加厂商图标、为多模型提供商提供搜索与滚动窗、增加模型实际连通测试。）
