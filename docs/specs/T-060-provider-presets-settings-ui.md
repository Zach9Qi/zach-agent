---
status: todo
updated: 2026-12-07
task: T-060
---

# T-060 设置页按服务商预设新建连接、高级折叠与保存后按需同步模型

## 目标
用户新建连接时依次选服务商、确认名称、填 API 密钥即可保存；协议细节收进默认折叠的「高级」，保存后在需要时自动同步一次模型并正确处理并发乱序，失败时看得到原因且配置已保存；设置搜索索引与当前控件保持一致。

## 范围
- 做：
  - `src/features/settings/ProviderProfileDialog.tsx`、`ProviderModelsGroup.tsx`、`provider-profile-draft.ts`、`ProviderProfilesSection.tsx`，以及 `src/app/hooks/use-runtime-settings.ts`、`src/app/App.tsx`、`src/features/settings/SettingsView.tsx` 中保存返回状态与按需刷新回调（含常驻序号去重）的完整接线。
  - 「服务商」选择行、预设与自定义两种主表单、「高级」折叠区、API 密钥行内清除、删除只读冗余行、编辑自定义配置改主机时的前端密钥必填/清除校验、不支持列模型时的同步按钮状态与提示、保存后按需调用 `refresh_provider_models`（含按 `profileId` 的序号去重）并在设置页显示结果。
  - `src/features/settings/settings-index.ts` 与 `settings-index.test.ts`：移除已删控件词（「协议类型」「会话状态模式」「钥匙串状态」「清除密钥」），新增「服务商」「接口类型」「高级」；拆出静态界面关键词集合 `PROVIDERS_UI_KEYWORDS` 并补源码覆盖结构守卫。
  - `e2e/settings-providers-policy.spec.ts` 与 `e2e/smoke.spec.ts` 覆盖新流程并产出亮/暗截图；适配 `src/app/App.test.tsx` 与 `src/features/settings/SettingsView.test.tsx`。
- 不做：
  - 任何后端、IPC、DTO 改动（契约以 [T-058](T-058-provider-presets-contract.md) 与 [T-059](T-059-refresh-provider-models-command.md) 为准）。
  - 单一真相源扫描测试 `provider-source-scan.test.ts`（已在 [T-058](T-058-provider-presets-contract.md) 落地并由全量门禁持续执行）。
  - `ModelSwitcher` 的推理强度记忆与模型手动添加交互（保持现状）。
  - 编辑已保存配置时切换服务商（需新建配置）。
  - 失败后自动换参数重试、同步进度轮询或后台定时同步。
- 删除的行为与对应断言（供 `tests-integrity` 与审查核对）：
  - 删除弹窗独立的「钥匙串状态」只读行（改并入 API 密钥行占位与行内「清除」按钮）、Responses 只读「会话状态模式」行（「无状态」），并将自定义表单的「协议类型」标签改为「接口类型」：
    - `src/features/settings/SettingsView.test.tsx`（第 277–324、338、387、395–396、985 行）：删除对独立「已存入系统钥匙串」行、`"协议类型"` 下拉、`getByText("无状态")` 与 `"清除密钥"` 按钮名的旧断言，改为断言 API 密钥行占位「已配置，留空保持不变」/「输入 API 密钥」、行内「清除」按钮、新「服务商」/「接口类型」控件，并反向断言独立「钥匙串状态」「会话状态模式」行不存在。
    - `src/app/App.test.tsx`（第 835、850 行）：删除弹窗内独立 `"已存入系统钥匙串"` 文本断言，改为断言 API 密钥行占位与行内「清除」按钮；适配保存新密钥触发 `refresh_provider_models` 后的反馈文本（第 3055 行）。
    - `e2e/smoke.spec.ts`（第 210、231、235–236 行）：删除弹窗内独立 `"已存入系统钥匙串"` / `"尚未配置密钥"` 与 `"清除密钥"` 按钮名的旧断言，改为校验密钥输入框占位与行内 `"清除"` 按钮。
    - `e2e/settings-providers-policy.spec.ts`（第 195–196 行）：编辑 Anthropic 预设时先展开默认折叠的「高级」再操作「最大输出 Token」，并新增 4 条新流程亮/暗截图与断言。

## 行为规格

新建：服务商与主表单
- 给定点击「新增连接配置」，当弹窗打开时，那么首行为「服务商」`Select`，选项按 `providerPresets` 顺序列出 7 个预设展示名，末项为「自定义」，默认选中第一项。
- 给定选中任一预设，那么主表单依次为「服务商」「配置名称」「API 密钥」三行，之后是「可用模型」组；不显示接口类型与 Base URL 控件。
- 给定选中预设且现有配置中无同名配置，那么配置名称预填该预设展示名；已有同名时依次取「名称 2」「名称 3」……直到不重名；用户可改。
- 给定选中 `supportsModelListing == false` 的预设（智谱、通义），那么草稿 `customModels` 预填该预设 `defaultModels`，首个默认模型为首选模型。
- 给定在新建草稿中切换服务商，那么 `syncedModels` 清空、`customModels` 换成新预设的 `defaultModels`；配置名称若仍等于上一预设的预填名则换成新预填名，用户改过则保留；已输入的 API 密钥保留。
- 给定选中「自定义」，那么主表单依次为「服务商」「配置名称」「接口类型」「Base URL」「API 密钥」五行；名称预填为空，接口类型选项为三协议，Base URL 输入框为空且占位为通用示例（不含任何服务商地址）。

编辑已保存配置与改主机校验
- 给定编辑预设配置，那么「服务商」行显示该预设展示名的只读文字，不可切换；其余布局同新建预设。
- 给定编辑自定义配置，那么「服务商」行显示「自定义」只读文字，配置名称、接口类型、Base URL 可编辑。
- 给定编辑已保存的自定义配置且已存密钥（`savedKeyConfigured == true`），当用户把 Base URL 改为不同的归一化源（`scheme`、`host`、`port` 任一变化）且未填新 API 密钥时，那么弹窗内提示「修改服务地址的主机后须重新填写或清除 API 密钥」；若直接点击保存则展示 `role="alert"` 的上述文案，不发 `save_provider_profile` 请求（填入新密钥或先点击「清除」后可正常保存）。
- 给定编辑已保存的自定义配置且未存密钥（`savedKeyConfigured == false`），当用户修改 Base URL 源且未填新密钥时，那么保存载荷自动带 `clearApiKey: true`，满足后端安全校验，允许修正地址。

API 密钥行
- 给定配置已在钥匙串存有密钥，那么密钥输入框占位为「已配置，留空保持不变」，同一行右侧有「清除」按钮；点击后调用现有清除逻辑，成功后占位变为「输入 API 密钥」且「清除」按钮消失。
- 给定新建草稿或未配置密钥，那么同一行不显示「清除」按钮。
- 给定弹窗任意状态，那么不出现独立的「钥匙串状态」行、Responses「会话状态模式」行、「系统提示词角色」行与「输出上限字段」行。

「高级」折叠区
- 给定弹窗打开，那么「高级」默认折叠，展开按钮带 `aria-expanded`；展开状态只在本次弹窗内保持。
- 给定 Anthropic 预设，那么「高级」只含「最大输出 Token」。
- 给定自定义配置且接口类型为 `anthropic_messages`，那么「高级」含「认证模式」（`x-api-key` / `Bearer Token`）与「最大输出 Token」。
- 给定自定义配置且接口类型为 `openai_chat_completions`，那么「高级」只含「流式用量统计」（默认开启）。
- 给定其余配置（OpenAI、DeepSeek、OpenRouter、Moonshot、智谱、通义预设，及自定义 `openai_responses`），那么不渲染「高级」。
- 给定「最大输出 Token」输入非法值并保存，那么「高级」自动展开并显示现有校验文案，不发保存请求。
- 给定保存载荷，那么流式用量统计为开启时不传 `includeUsage`、关闭时传 `false`；预设配置载荷不含 `custom`；非 Anthropic 协议载荷不含 `maxOutputTokens`。

可用模型组
- 给定 `supportsModelListing == false` 的预设，那么不显示「同步模型」按钮，组内说明文字为「该服务商未提供模型列表接口，已预置常用模型，可手动添加」。
- 给定其他配置，那么「同步模型」按钮与手动添加、列表行为保持现状。

保存后按需自动同步与乱序防护
- 给定保存成功、返回状态中该配置 `apiKeyConfigured && supportsModelListing`，且本次保存属于以下任一情形：新建配置；本次载荷带新填或更换的 `apiKey`；自定义配置的 Base URL 或接口类型与保存前不同，当弹窗关闭后，那么设置页反馈区显示「连接配置已保存，正在同步模型…」并调用一次 `refresh_provider_models({ profileId })`。
- 给定编辑已有配置只改了名称、高级项、首选模型或模型列表，未填新密钥且（自定义配置）未改 Base URL 与接口类型，那么不调用 `refresh_provider_models`，反馈区只显示「连接配置已保存」。
- 给定刷新成功且为该 `profileId` 的最新一次刷新，那么反馈区显示「连接配置已保存，已同步 N 个模型」（N 为该配置刷新后 `syncedModels` 数量），配置列表与 `ModelSwitcher` 使用刷新后的状态。
- 给定刷新失败且为该 `profileId` 的最新一次刷新，那么设置页显示 `role="alert"` 的提示「连接配置已保存，但模型同步失败：<错误信息>。可编辑该配置重试同步或手动添加模型」，配置保持已保存状态。
- 给定满足触发情形但该配置未配置密钥或 `supportsModelListing == false`，那么不调用 `refresh_provider_models`，反馈区只显示「连接配置已保存」。
- 给定刷新进行中用户再次打开编辑器、切换设置分类或点击「返回对话」（卸载 `SettingsView` 与 `ProviderProfilesSection`），那么不阻塞操作；常驻的 `use-runtime-settings.ts` 按 `profileId` 维护单调递增序号表（每次发起刷新及同一配置的保存/删除均递增该配置序号），先发后到的过期刷新结果（无论成功或失败）均直接忽略，既不调用 `applyUpdatedRuntimeStatus` 覆盖全局 `runtimeStatus` / `ModelSwitcher`，也不更新设置页反馈区。

设置搜索索引
- 给定在设置搜索框输入「服务商」「接口类型」或「高级」，那么命中「模型与连接」分类。
- 给定在设置搜索框输入已删除控件词（「协议类型」「系统提示词角色」「输出上限字段」「会话状态模式」「钥匙串状态」），那么不命中「模型与连接」分类。
- 给定 `PROVIDERS_UI_KEYWORDS` 中任一界面关键词，那么它均出现在 `src/features/settings/` 非测试源码中（排除 `settings-index.ts` 自身，计入 `SETTINGS_TABS` 的 `providers` 分类标题与描述）。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 草稿单测：预填名称与去重后缀、切换预设时模型与名称的重置规则、`defaultModels` 预填、各类配置的保存载荷（预设不含 `custom`、开启用量不传 `includeUsage`、非 Anthropic 不含 `maxOutputTokens`）、自定义改源判定（含无密钥时自动 `clearApiKey: true`）、`SyncProviderModelsInput` 载荷、「是否需要自动同步」判定函数覆盖新建 / 新密钥 / 改 Base URL / 改接口类型 / 只改名 / 只改高级项六种情形 | `bun run test -- src/features/settings/provider-profile-draft.test.ts` |
| A2 | 组件测试：预设主表单为服务商、名称、密钥三行，自定义为五行；编辑态服务商只读；自定义改主机且已存密钥未填新密钥时内联提示并拦截提交；「高级」默认折叠、按配置类型的项集、无可放项时不渲染；非法最大输出 Token 自动展开；密钥行内清除；无「钥匙串状态」/「会话状态模式」/「系统提示词角色」/「输出上限字段」行；不支持列模型时无同步按钮并显示说明 | `bun run test -- src/features/settings/SettingsView.test.tsx` |
| A3 | 保存后按需同步与乱序防护：新建与新填密钥时调用一次 `refresh_provider_models` 并显示成功条数；只改名不调用；失败显示 `role="alert"` 且配置仍在列表中；无密钥或不支持列模型时不调用；同一配置两次保存触发两次 refresh（deferred promise）：(a) 先 resolve 后发的 B 成功、再 reject 先发的 A，断言反馈区仍为「连接配置已保存，已同步 N 个模型」且无 `role="alert"`；(b) 先 resolve 后发的 B（新模型列表）、再 resolve 先发的 A（旧模型列表，含点击「返回对话」卸载设置页后 A 才返回的路径），断言反馈区条数与全局 `runtimeStatus` / `ModelSwitcher` 均保持 B 的新模型列表而不被 A 回写 | `bun run test -- src/features/settings/SettingsView.test.tsx src/app/App.test.tsx` |
| A4 | 设置搜索索引与防残留守卫：搜索「服务商」「接口类型」「高级」命中「模型与连接」；已删控件词不命中；断言 `PROVIDERS_UI_KEYWORDS` 每一项均出现在 `src/features/settings/` 非测试源码中（排除 `settings-index.ts` 自身） | `bun run test -- src/features/settings/settings-index.test.ts` |
| A5 | 亮/暗双模式截图核验：`e2e/settings-providers-policy.spec.ts` 覆盖新建 DeepSeek 预设填名称与密钥保存并自动同步成功、自定义 OpenAI Chat 展开「高级」、智谱预设预置模型且无「高级」、同步失败提示，各产出亮/暗 PNG，逐图核对 [anti-patterns.md](../design/anti-patterns.md) 第 2 节；`e2e/smoke.spec.ts` 同步通过；样式仅用 [tokens.md](../design/tokens.md) 语义类，`design-guard` 零未豁免报错 | `bun run test:e2e -- e2e/settings-providers-policy.spec.ts e2e/smoke.spec.ts` 与 `bun run lint` |
| A6 | 全工作区门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点
- 契约见 [ADR-0021](../architecture/adr/0021-config-file-split-and-provider-presets.md) 第 3、5、6 节；界面遵守 [patterns.md](../design/patterns.md) 第 7 节：下拉一律用自定义 `Select` 原语，行一律用 `SettingsGroup` / `SettingsRow`（不传 `className`），不做卡片套卡片，不加彩色状态胶囊。
- 「高级」用 `SettingsGroup` 内的一行可点击标题（`ChevronRight` 旋转指示展开）加条件渲染，不引入新的折叠原语；颜色与字号只用 [tokens.md](../design/tokens.md) 语义类。
- 「是否需要自动同步」与「自定义配置是否变更归一化源」均写成 `provider-profile-draft.ts` 中的纯函数，便于单测全覆盖；按 `profileId` 的单调序号表（`useRef<Map<string, number>>`）与状态更新守卫放在常驻的 `src/app/hooks/use-runtime-settings.ts`（`handleRefreshModels` 过期时跳过 `applyUpdatedRuntimeStatus` 并返回 `{ status: "stale" }`；`handleSaveProfile` 返回更新后的 `RuntimeStatusDto` 并与 `handleDeleteProfile` 一同递增该配置序号，防止旧刷新覆盖后续改名或删除），经 `src/app/App.tsx` 传入 `SettingsView`；`ProviderProfilesSection` 负责保存后触发刷新、在组件未卸载且返回非 `stale` 时更新页面反馈（弹窗保存成功即卸载，避免明文密钥滞留内存）。
- 预设数据经 `use-runtime-settings` 暴露的运行时状态传入弹窗，弹窗不直接调用 IPC。
- `settings-index.ts` 将界面控件/标签词定义为 `PROVIDERS_UI_KEYWORDS`（与英文同义检索词合并导出为 `PROVIDERS_SECTION_KEYWORDS`），既保持中英文检索体验，又让 `settings-index.test.ts` 能精确扫描每个界面词是否仍存在于源码。
- 文件清单（15 个）：
  - 生产（8 个）：`src/app/hooks/use-runtime-settings.ts`、`src/app/App.tsx`、`src/features/settings/SettingsView.tsx`、`ProviderProfilesSection.tsx`、`ProviderProfileDialog.tsx`、`ProviderModelsGroup.tsx`、`provider-profile-draft.ts`、`settings-index.ts`。
  - 测试与 E2E（7 个）：`src/features/settings/provider-profile-draft.test.ts`、`SettingsView.test.tsx`、`settings-index.test.ts`、`src/app/App.test.tsx`、`e2e/settings-providers-policy.spec.ts`、`e2e/smoke.spec.ts`、`e2e/tauri-mock.ts`（如需补充模拟场景）。
- 体量预估：TS 生产代码约 490 行，测试与 E2E 约 640 行，合计约 1,130 行、15 个文件。
- 风险 `medium`：单一设置页功能改版，零后端与契约改动。

## 待澄清
（无；人类已于 2026-12-07 决定：预设配置的名称放主表单第二行；「高级」只放对该类型有意义的项，没有可放项时不显示；仅在新建、新填或更换密钥、自定义配置改 Base URL 或接口类型时自动同步；删除「输出上限字段」；改地址留密钥由后端拦截并由前端提示。）
