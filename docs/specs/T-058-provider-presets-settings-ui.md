---
status: todo
updated: 2026-12-07
task: T-058
---

# T-058 设置页按服务商预设新建连接、高级折叠与保存后自动同步模型

## 目标
用户新建连接时先选服务商，主路径只填 API 密钥即可保存；协议细节收进默认折叠的「高级」，保存后有密钥就自动同步一次模型，失败时看得到原因且配置已保存。

## 范围
- 做：
  - `src/features/settings/ProviderProfileDialog.tsx`、`ProviderModelsGroup.tsx`、`provider-profile-draft.ts`、`ProviderProfilesSection.tsx`，以及 `src/app/hooks/use-runtime-settings.ts`、`SettingsView.tsx` 中保存与同步回调的接线。
  - 「服务商」选择行、自定义配置字段、「高级」折叠区、API 密钥行内清除、删除只读冗余行、不支持列模型时的同步按钮状态与提示、保存后调用 `refresh_provider_models` 并在设置页显示结果。
  - 删除前端服务商地址与协议默认地址常量（`PROTOCOL_DEFAULT_BASE_URL` 等），预设数据只读 `RuntimeStatusDto.providerPresets`。
  - `e2e/settings-providers-policy.spec.ts` 覆盖新流程并产出亮/暗截图；`e2e/tauri-mock.ts` 支持 `refresh_provider_models` 成功与失败两条路径。
- 不做：
  - 任何后端、IPC、DTO 改动（契约以 [T-057](T-057-provider-presets-contract.md) 为准）。
  - `ModelSwitcher` 的推理强度记忆与模型手动添加交互（保持现状）。
  - 编辑已保存配置时切换服务商（需新建配置）。
  - 失败后自动换参数重试、同步进度轮询或后台定时同步。

## 行为规格

新建：服务商选择
- 给定点击「新增连接配置」，当弹窗打开时，那么首行为「服务商」`Select`，选项按 `providerPresets` 顺序列出 7 个预设展示名，末项为「自定义」，默认选中第一项。
- 给定选中任一预设，那么主路径只显示「服务商」与「API 密钥」两行，以及「可用模型」组与默认折叠的「高级」；不显示配置名称、接口类型、Base URL 控件。
- 给定选中预设且现有配置中无同名配置，那么配置名称默认取该预设展示名；已有同名时依次取「名称 2」「名称 3」……直到不重名。
- 给定选中 `supportsModelListing == false` 的预设（智谱、通义），那么草稿 `customModels` 预填该预设 `defaultModels`，首个默认模型为首选模型。
- 给定在新建草稿中切换服务商，那么 `syncedModels` 清空、`customModels` 换成新预设的 `defaultModels`；配置名称若仍等于上一预设的默认名则换成新默认名，用户改过则保留；已输入的 API 密钥保留。
- 给定选中「自定义」，那么主路径显示「配置名称」「接口类型」「Base URL」「API 密钥」四行；接口类型选项为三协议，Base URL 输入框为空且占位为通用示例（不含任何服务商地址）。

编辑已保存配置
- 给定编辑预设配置，那么「服务商」行显示该预设展示名的只读文字，不可切换；其余布局同新建预设。
- 给定编辑自定义配置，那么「服务商」行显示「自定义」只读文字，配置名称、接口类型、Base URL 可编辑。

API 密钥行
- 给定配置已在钥匙串存有密钥，那么密钥输入框占位为「已配置，留空保持不变」，同一行右侧有「清除」按钮；点击后调用现有清除逻辑，成功后占位变为「输入 API 密钥」且「清除」按钮消失。
- 给定新建草稿或未配置密钥，那么同一行不显示「清除」按钮。
- 给定弹窗任意状态，那么不再出现独立的「钥匙串状态」行，也不出现 Responses「会话状态模式」行与「系统提示词角色」行。

「高级」折叠区
- 给定弹窗打开，那么「高级」默认折叠，展开按钮带 `aria-expanded`；展开状态只在本次弹窗内保持。
- 给定预设配置，那么「高级」内有「配置名称」；仅当预设协议为 `anthropic_messages`（Anthropic 预设）时另有「最大输出 Token」。其余预设的「高级」只含「配置名称」。
- 给定自定义配置且接口类型为 `anthropic_messages`，那么「高级」含「认证模式」（`x-api-key` / `Bearer Token`）与「最大输出 Token」。
- 给定自定义配置且接口类型为 `openai_chat_completions`，那么「高级」含「输出上限字段」（「自动（按 Base URL 推断）」/ `max_completion_tokens` / `max_tokens`，默认「自动」）与「流式用量统计」（默认开启）。
- 给定自定义配置且接口类型为 `openai_responses`，那么不渲染「高级」。
- 给定「最大输出 Token」输入非法值并保存，那么「高级」自动展开并显示现有校验文案，不发保存请求。
- 给定保存载荷，那么「自动」对应不传 `maxTokensParam`，流式用量统计为开启时不传 `includeUsage`；预设配置载荷不含 `custom`。

可用模型组
- 给定 `supportsModelListing == false` 的预设，那么不显示「同步模型」按钮，组内说明文字为「该服务商未提供模型列表接口，已预置常用模型，可手动添加」。
- 给定其他配置，那么「同步模型」按钮与手动添加、列表行为保持现状。

保存后自动同步
- 给定保存成功且返回状态中该配置 `apiKeyConfigured && supportsModelListing`，当弹窗关闭后，那么设置页反馈区显示「连接配置已保存，正在同步模型…」并调用一次 `refresh_provider_models({ profileId })`。
- 给定刷新成功，那么反馈区显示「连接配置已保存，已同步 N 个模型」（N 为该配置刷新后 `syncedModels` 数量），配置列表与 `ModelSwitcher` 使用刷新后的状态。
- 给定刷新失败，那么设置页显示 `role="alert"` 的提示「连接配置已保存，但模型同步失败：<错误信息>。可编辑该配置重试同步或手动添加模型」，配置保持已保存状态。
- 给定保存成功但该配置未配置密钥或 `supportsModelListing == false`，那么不调用 `refresh_provider_models`，反馈区只显示「连接配置已保存」。
- 给定刷新进行中用户再次打开编辑器或切换设置分类，那么不阻塞操作；刷新结果返回后仍按上述规则更新反馈。

单一真相源
- 给定 `src/features/settings/` 下非测试源码，那么不出现 `api.anthropic.com`、`api.openai.com`、`deepseek.com`、`openrouter.ai`、`moonshot.cn`、`bigmodel.cn`、`aliyuncs.com` 字面量。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 草稿单测：预设默认名与去重后缀、切换预设时模型与名称的重置规则、`defaultModels` 预填、各类配置的保存载荷（预设不含 `custom`、「自动」不传 `maxTokensParam`、开启用量不传 `includeUsage`）、`SyncProviderModelsInput` 载荷 | `bun run test -- src/features/settings/provider-profile-draft.test.ts` |
| A2 | 组件测试：新建预设只显示服务商与密钥两行、自定义显示四行、编辑态服务商只读、「高级」默认折叠与按配置类型的项集、非法最大输出 Token 自动展开、密钥行内清除、无「钥匙串状态」/「会话状态模式」/「系统提示词角色」行、不支持列模型时无同步按钮与说明文字 | `bun run test -- src/features/settings/SettingsView.test.tsx` |
| A3 | 保存后自动同步：有密钥且支持列模型时调用一次 `refresh_provider_models` 并显示成功条数；失败显示 `role="alert"` 且配置仍在列表中；无密钥或不支持列模型时不调用 | `bun run test -- src/features/settings/SettingsView.test.tsx` |
| A4 | 单一真相源扫描：新增 `src/features/settings/provider-source-scan.test.ts` 读取 `src/features/settings/` 下非测试源码，断言无服务商地址字面量 | `bun run test -- src/features/settings/provider-source-scan.test.ts` |
| A5 | 亮/暗双模式截图核验：`e2e/settings-providers-policy.spec.ts` 覆盖新建 DeepSeek 预设只填密钥保存并自动同步成功、自定义 OpenAI Chat 展开「高级」、智谱预设预置模型、同步失败提示，各产出亮/暗 PNG，逐图核对 [anti-patterns.md](../design/anti-patterns.md) 第 2 节；样式仅用 [tokens.md](../design/tokens.md) 语义类，`design-guard` 零未豁免报错 | `bun run test:e2e -- e2e/settings-providers-policy.spec.ts` 与 `bun run lint` |
| A6 | 全工作区门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点
- 契约见 [ADR-0021](../architecture/adr/0021-provider-presets-and-connection-simplification.md) 第 2、4 节；界面遵守 [patterns.md](../design/patterns.md) 第 7 节：下拉一律用自定义 `Select` 原语，行一律用 `SettingsGroup` / `SettingsRow`（不传 `className`），不做卡片套卡片，不加彩色状态胶囊。
- 「高级」用 `SettingsGroup` 内的一行可点击标题（`ChevronRight` 旋转指示展开）加条件渲染，不引入新的折叠原语；颜色与字号只用 [tokens.md](../design/tokens.md) 语义类。
- 保存后同步的编排放在 `ProviderProfilesSection`（弹窗保存成功即卸载，避免明文密钥滞留内存）；`onSaveProfile` 需返回保存后的 `RuntimeStatusDto` 以判断是否触发刷新。
- 预设数据经 `use-runtime-settings` 暴露的运行时状态传入弹窗，弹窗不直接调用 IPC。
- 风险 `medium`：单一设置页功能改版，零后端与契约改动。

## 待澄清
以下各项不阻塞实现，按「默认」执行，人类改口时再改 spec。

1. **预设配置的名称放在哪**：人类要求「主路径只剩 API 密钥、名称默认取服务商名（可改）」。默认：预设配置把「配置名称」放进「高级」，因此每个预设配置都有「高级」区。可选改法：名称留在主路径作为第二行。
2. **自动同步会恢复用户删掉的同步模型**：用户在弹窗里删掉某个同步模型后保存，自动同步会把它重新拉回 `syncedModels`。默认：照人类方案每次保存都同步。可选改法：仅在新建配置、换了密钥或改了自定义地址时自动同步。
3. **「输出上限字段」覆盖项当前无效**：见 [T-057](T-057-provider-presets-contract.md) 待澄清第 2 条。默认：照人类方案在自定义 OpenAI Chat 的「高级」中显示；若人类选择删除该字段，本任务同步删去该行。
