---
status: done
updated: 2026-12-07
task: T-058
---

# T-058 服务商预设注册表、路径前缀与连接 Schema/DTO 收敛

## 目标
后端以宿主静态注册表作为服务商预设的唯一真相源，按预设与自定义两种连接形态解析协议、根地址、路径前缀与兼容选项；收敛连接 Schema 与 IPC DTO，删除无效兼容开关，并拦截已有配置切换服务商或改主机不换密钥的危险保存。

## 范围
- 做：
  - 新增 `src-tauri/src/provider_presets.rs` 静态注册表（7 个预设，取值见 [ADR-0021](../architecture/adr/0021-config-file-split-and-provider-presets.md) 第 2 节表格）与 `ResolvedConnection` 解析。
  - `crates/provider-openai-chat/src/lib.rs`：`OpenAiChatConfig` 新增 `api_path_prefix: String`（默认 `"/v1"`），参与 `stream` 与 `list_models` 的端点拼接。
  - `src-tauri/src/provider_config.rs`（[T-057](T-057-split-providers-and-settings-config.md) 更名后）：`ProviderProfileConfig` 改为 `{ id, name, preset, custom?, maxOutputTokens?, syncedModels, customModels, reasoningEfforts }`，新增 `CustomConnectionConfig { protocol, baseUrl, authMode?, includeUsage? }`；系统提示词角色按主机名全等推断；新增归一化源（`scheme`、`host`、`port` 三元组）提取辅助函数。
  - `src-tauri/src/dto/provider.rs`（及 `dto/mod.rs`、`lib.rs` 导出）：删除 `OpenAiSystemRoleDto`、`OpenAiMaxTokensParamDto`、`AnthropicProfileOptionsDto`、`OpenAiChatProfileOptionsDto`；新增 `ProviderPresetIdDto`、`ProviderPresetDto`、`CustomConnectionDto`；按 ADR-0021 第 5 节改写 `ProviderProfileDto`、`RuntimeStatusDto`、`SaveProviderProfileInput`、`SyncProviderModelsInput`（命令数保持 18 项）。
  - `src-tauri/src/runtime/profile_ops.rs`、新增 `src-tauri/src/runtime/model_sync.rs`（在 `runtime/mod.rs` 注册）与 `turn_runner.rs`：将 `SingleSecretCredentialStore` 与 `sync_provider_models` 从 `profile_ops.rs` 拆入 `model_sync.rs`（抽共享 `fetch_models_for_connection` 辅助函数，并将 `profile_ops.rs` 的 `persist_provider_store` 设为 `pub(super)` 供 T-059 复用）；适配器构建、快照、保存与同步一律读 `ResolvedConnection`；`maxOutputTokens` 改读 Profile 顶层字段；宿主不再设置 `OpenAiChatConfig.max_tokens_param`；`sync_provider_models` 改用四元组 `(preset, protocol, base_url, api_path_prefix)` 校验并拒绝不支持列模型的预设；`save_provider_profile` 抽私有辅助函数 `validate_profile_update_boundary` 对已存在 `id` 增加「禁止变更 `preset`」与「自定义配置改源须传 `apiKey` 或 `clearApiKey: true`」两条校验。
  - 前端最小接入与单一真相源守卫（保持门禁全绿，不做界面改版）：`src/types/ipc-provider.ts`、黄金夹具 `src/test/fixtures/session-ipc-golden.json`（含 `providerPresets` 与新 Profile 形状）、`src/test/ipc-golden-contract.test.ts`、`src/features/settings/provider-profile-draft.ts`（删除 `PROTOCOL_DEFAULT_BASE_URL`、`SYSTEM_ROLE_OPTIONS`、`MAX_TOKENS_OPTIONS`；新建草稿一律 `preset: "custom"` 且 Base URL 初始为空；编辑预设保留原 `preset`）、`ProviderProfileDialog.tsx`（删除「系统提示词角色」「输出上限字段」两行；编辑预设时协议与 Base URL 置灰显示解析值；Base URL 占位改为通用示例）、`settings-index.ts`（移除「系统提示词角色」「输出上限字段」两词）、新增 `src/features/settings/provider-source-scan.test.ts`（扫描 `src/**/*.{ts,tsx}` 排除 `*.test.*` 加 `e2e/tauri-mock.ts`，黄金夹具除外，禁止出现 7 个服务商域名字面量）、`e2e/tauri-mock.ts`（从黄金夹具读取 `providerPresets` 与默认配置地址，去除域名硬编码）及受新 DTO 形状影响的既有单测与 E2E 适配。
- 不做：
  - `DEFAULT_PROFILE_ID` 改名与新建即清（已在 [T-057](T-057-split-providers-and-settings-config.md) 落地）。
  - `refresh_provider_models` 第 19 项命令、capability 与前端 `refreshProviderModels`（[T-059](T-059-refresh-provider-models-command.md)）。
  - 设置页按预设新建、「高级」折叠、密钥行合并、保存后自动同步的界面改版（[T-060](T-060-provider-presets-settings-ui.md)）。
  - OpenAI Chat 发送输出上限与字段名规则（后续另立任务）；协议 crate 内 `MaxTokensParam` 不动。
  - 读取或迁移旧 `connection.json`、清理旧钥匙串条目、国际站预设、失败后自动换参数重试。
- 删除的行为与对应断言（供 `tests-integrity` 与审查核对）：
  - 删除 `OpenAiSystemRoleDto`、`OpenAiMaxTokensParamDto`、`AnthropicProfileOptionsDto`、`OpenAiChatProfileOptionsDto` 及顶层 `protocol`/`baseUrl`/`anthropic`/`openaiChat` 写法：
    - `src-tauri/src/provider_config.rs`：删除旧 `openaiChat.systemRole` / `maxTokensParam` / `anthropic` 嵌套校验断言，替换为 `preset` / `custom` 互斥校验与主机名推断断言。
    - `src-tauri/tests/ipc_contract.rs`：删除旧 `anthropic`、`openaiChat`、`systemRole`、`maxTokensParam` 字段的合法反序列化与键集断言，改为断言这些字段被 `deny_unknown_fields` 拒绝，并新增 `providerPresets` 与黄金夹具逐字段断言。
    - `src-tauri/tests/providers_and_policy.rs`：删除按旧 `OpenAiChatProfileOptionsDto { system_role, max_tokens_param }` 透传旧字段的断言，改为验证主机名推断与新安全拒绝路径。
  - 删除前端 `PROTOCOL_DEFAULT_BASE_URL` 常量与「系统提示词角色」「输出上限字段」控件：
    - `src/features/settings/SettingsView.test.tsx`（第 390–391 行）：删除 `getByRole("combobox", { name: "系统提示词角色" })` 与 `getByRole("combobox", { name: "输出上限字段" })` 可见性断言。
    - `src/features/settings/provider-profile-draft.test.ts`（第 63、66、104 行）：删除切换协议自动填充 `https://api.openai.com` 及 `openaiChat` 字段断言，替换为自定义草稿 `preset: "custom"` 与 `custom` 载荷断言。
    - `src/test/ipc-golden-contract.test.ts`、`src/app/App.test.tsx`（第 842 行）、`src/features/settings/SettingsView.test.tsx`（第 330、402 行）、`e2e/settings-providers-policy.spec.ts`、`e2e/smoke.spec.ts`：移除旧 `anthropic` / `openaiChat` / `systemRole` / `maxTokensParam` 字段；因编辑预设时 Base URL 置灰且新建自定义草稿 Base URL 初始为空，将 `App.test.tsx:842`、`SettingsView.test.tsx:330`、`e2e/smoke.spec.ts:224-234` 在预设配置上直接改写 `Base URL` 测非法 URL 报错的步骤改由自定义配置覆盖，并在 `SettingsView.test.tsx:402` 新建自定义草稿点「同步模型」前先填入 `Base URL`。

## 行为规格

注册表与解析
- 给定注册表，当读取 `RuntimeStatusDto.providerPresets` 时，那么按 `anthropic, openai, deepseek, openrouter, moonshot, zhipu, dashscope` 顺序返回 7 项，每项 `{ id, name, protocol, baseUrl, supportsModelListing, defaultModels }` 与 ADR-0021 第 2 节表格逐字段一致，且不含 `custom`。
- 给定 `preset: "deepseek"`，当构建 OpenAI Chat 适配器时，那么 `base_url = "https://api.deepseek.com"`、`api_path_prefix = ""`、角色 `system`、`include_usage = true`，`stream` 与 `list_models` 分别请求 `https://api.deepseek.com/chat/completions` 与 `https://api.deepseek.com/models`。
- 给定 `preset: "zhipu"`，当构建适配器时，那么请求发往 `https://open.bigmodel.cn/api/paas/v4/chat/completions`，`include_usage = false`。
- 给定 `preset: "anthropic"`，那么认证头为 `x-api-key`，无输入可将其改为 Bearer。
- 给定 `preset: "openai"`，那么使用 Responses 协议、`https://api.openai.com`、`store: None`。
- 给定任意 OpenAI Chat 配置，当编码请求时，那么请求体不含 `max_tokens` 与 `max_completion_tokens`。

兼容选项推断（仅 `preset: "custom"`）
- 给定自定义 `openai_chat_completions` 且 `baseUrl` 主机名（小写全等）为 `api.openai.com`，当编码请求时，那么系统提示词角色为 `developer`。
- 给定自定义 `openai_chat_completions` 且主机名为其他值（含 `api.openai.com.evil.example`、`127.0.0.1`），那么角色为 `system`。
- 给定自定义 `openai_chat_completions` 传 `includeUsage: false`，那么请求体不含 `stream_options`；未传时含 `stream_options.include_usage: true`。
- 给定自定义 `anthropic_messages` 且未传 `authMode`，那么认证为 `x-api-key`；传 `bearer` 则为 Bearer。

Schema 校验与加载
- 给定 `preset != "custom"` 且带 `custom`，当 `save_provider_profile` 或 `sync_provider_models` 时，那么返回 `INVALID_INPUT`，不触碰钥匙串与磁盘。
- 给定 `preset == "custom"` 且缺 `custom`，那么返回 `INVALID_INPUT`。
- 给定 `custom.protocol = "openai_responses"` 且带 `authMode` 或 `includeUsage`，或 `anthropic_messages` 带 `includeUsage`，或 `openai_chat_completions` 带 `authMode`，那么返回 `INVALID_INPUT`。
- 给定解析后协议不是 `anthropic_messages` 且 `maxOutputTokens` 非空，那么返回 `INVALID_INPUT`；为 `anthropic_messages` 时取值 `1..=1_000_000`，越界报 `INVALID_INPUT`。
- 给定入参含已删除字段（`protocol`、`baseUrl`、`anthropic`、`openaiChat`、`systemRole`、`maxTokensParam`）或任何未知字段，那么反序列化失败。
- 给定 `providers.json` 为 T-057 形状（Profile 顶层含 `protocol` / `baseUrl`、缺 `preset`），当加载时，那么回退默认配置：单条 `{ id: "anthropic", name: "Anthropic", preset: "anthropic", customModels: ["claude-sonnet-4-5"] }`，激活该配置与模型。
- 给定已落盘的 Anthropic 配置 `maxOutputTokens: 0`，当加载时，那么该值归 `null`，其余配置保留，不整文件回退。
- 给定新形状的多配置文件，当保存后重读时，那么与写入值相等，且预设配置的落盘 JSON 不含 `protocol` 与 `baseUrl` 键。

密钥安全边界
- 给定 `sync_provider_models` 未传 `apiKey`、传已存在 `profileId`，且请求解析出的 `(preset, protocol, base_url, api_path_prefix)` 与该配置落盘解析结果不一致（例：已存 `preset: "deepseek"`，请求 `preset: "custom"` 指向 `https://attacker.example`），那么返回 `INVALID_INPUT`，不读取钥匙串、不发请求。
- 给定 `sync_provider_models` 请求 `supportsModelListing == false` 的预设（`zhipu` / `dashscope`），那么返回 `INVALID_INPUT`，不发请求。
- 给定 `sync_provider_models` 传 `apiKey`，那么只经单次调用的内存凭据存储使用，调用后钥匙串与 `providers.json` 均无变化。
- 给定 `save_provider_profile` 编辑已存在的 `id` 且 `preset` 与已存值不同（如把 `deepseek-1` 改为 `custom`，或把 `custom` 改为 `anthropic`），那么在触碰钥匙串与磁盘前返回 `INVALID_INPUT`，钥匙串与 `providers.json` 均无变化。
- 给定 `save_provider_profile` 编辑已存在的自定义配置，新 `baseUrl` 归一化源（`scheme` 与 `host` 小写，`port` 缺省时 `http` 取 80、`https` 取 443）与已存值不同，且既未传 `apiKey` 也未传 `clearApiKey: true`，那么在触碰钥匙串与磁盘前返回 `INVALID_INPUT`，钥匙串与 `providers.json` 均无变化。
- 给定同上但同时传了新 `apiKey` 或 `clearApiKey: true`，那么校验通过并按对应规则更新或清除钥匙串后落盘。
- 给定编辑已存在的自定义配置仅改路径或接口类型、或大小写/显式默认端口等价（如 `https://gw.example` 改为 `HTTPS://GW.EXAMPLE:443/proxy`）且未传 `apiKey`，那么允许保存并保留原钥匙串条目。

单一真相源
- 给定 `src/**/*.{ts,tsx}`（排除 `*.test.ts`、`*.test.tsx`）与 `e2e/tauri-mock.ts`（黄金夹具 `src/test/fixtures/session-ipc-golden.json` 除外），那么不出现 `api.anthropic.com`、`api.openai.com`、`deepseek.com`、`openrouter.ai`、`moonshot.cn`、`bigmodel.cn`、`aliyuncs.com` 字面量。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 注册表单测：7 项顺序与逐字段取值、`id` 唯一、`base_url` 通过 `validate_base_url` 且归一化不变、展示名通过 `validate_profile_name`、`default_models` 通过 `validate_model`、`supports_model_listing == false` 当且仅当 `default_models` 非空、非 OpenAI Chat 协议前缀恒为 `/v1` | `cargo test -p zach-agent --lib provider_presets` |
| A2 | `provider_config.rs` 单测：Schema 互斥校验、主机名推断（含 `api.openai.com.evil.example`）、源提取与归一化比较（默认端口 80/443 等价、大小写无关、端口/主机变更识别）、T-057 形状回退默认、预设落盘不含 `protocol`/`baseUrl`、`maxOutputTokens` 加载归 `null` | `cargo test -p zach-agent --lib provider_config` |
| A3 | `api_path_prefix` 为空串、`/v1`、`/v4` 时 mock 服务端收到的 `stream` 与 `list_models` 请求路径；Chat 请求体无输出上限字段 | `cargo test -p provider-openai-chat --test http_stream` 与 `cargo test -p provider-openai-chat --test list_models` |
| A4 | 集成测试：预设带 `custom` 被拒；编辑已有 `id` 变更 `preset` 被拒；自定义配置改源未传 `apiKey` 且未 `clearApiKey: true` 被拒且零钥匙串/磁盘改动；改源带 `apiKey` 或 `clearApiKey: true` 成功；同源改路径/接口类型保留密钥；`sync_provider_models` 四元组不一致被拒且零请求、不支持列模型的预设被拒 | `cargo test -p zach-agent --test providers_and_policy` |
| A5 | IPC 契约与分层预算：新 DTO 的 camelCase 键集与 `deny_unknown_fields`（含 `maxTokensParam`、`systemRole`、`anthropic`、`openaiChat` 被拒）、`ProviderPresetDto` 序列化与黄金夹具 `providerPresets` 逐字段相等、`SaveProviderProfileInput`/`SyncProviderModelsInput` 的 `Debug` 输出 `[REDACTED]`、18 项命令 ACL 通过、`runtime/` 与 `dto/` 守住 650 行/文件与 150 行/函数预算 | `cargo test -p zach-agent --test ipc_contract` 与 `cargo test -p zach-agent --test layering` |
| A6 | 前端黄金契约、草稿载荷与全量域名扫描：`provider-source-scan.test.ts` 扫描 `src/**/*.{ts,tsx}`（排除测试）与 `e2e/tauri-mock.ts`，确认零服务商域名字面量 | `bun run test -- src/test/ipc-golden-contract.test.ts src/features/settings/provider-profile-draft.test.ts src/features/settings/provider-source-scan.test.ts` |
| A7 | `e2e/tauri-mock.ts` 从黄金夹具读取 `providerPresets` 与默认配置地址，设置页与冒烟 E2E 在新契约下通过 | `bun run test:e2e -- e2e/settings-providers-policy.spec.ts e2e/smoke.spec.ts` |
| A8 | 全工作区门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点
- 契约与取舍见 [ADR-0021](../architecture/adr/0021-config-file-split-and-provider-presets.md) 第 2～6 节；被部分取代的旧契约见 [ADR-0013](../architecture/adr/0013-multi-profile-providers-and-persistent-policy.md) 第 1、2、4 节与 [ADR-0014](../architecture/adr/0014-reasoning-effort-and-unbounded-steps.md) 决策 8。
- 主机名推断与源比较复用 `validate_base_url` 已依赖的 `tauri::Url`：主机名比较 `host_str()` 小写全等；源比较提取 `(scheme.to_ascii_lowercase(), host.to_ascii_lowercase(), url.port_or_known_default())`。
- 既有 Rust 集成测试（`approval_workspace.rs`、`chat_bridge.rs`、`ipc_contract.rs`、`providers_and_policy.rs`）中原先用本地 mock 服务 `http://127.0.0.1:...` 覆写 `DEFAULT_PROFILE_ID` 的用例，因默认配置改为 `preset: "anthropic"` 且已有 `id` 不可切 `preset`，改为新建 `preset: "custom"` 配置并激活。
- `ProviderProfileDto.protocol` / `baseUrl` 保留为解析后只读值，`ModelSwitcher` 与 `formatProfileSummary` 无需改读法。
- 模块体量预算（`src-tauri/tests/layering.rs` `runtime_and_dto_split_size_budget` 硬限 `runtime/` 与 `dto/` 下非 `tests.rs` 文件 ≤ 650 行、单函数 ≤ 150 行）：拆出 `src-tauri/src/runtime/model_sync.rs` 后 `profile_ops.rs` 降至约 460 行、`model_sync.rs` 约 180 行；将 `save_provider_profile` 的密钥边界校验抽为私有辅助函数 `validate_profile_update_boundary`，确保每个函数远低于 150 行上限。
- 最小前端接入只保证现有弹窗在新契约下通过编译与测试（新建走 `custom` 且 Base URL 初始为空，编辑预设时协议与地址置灰，移除已删两行与 `PROTOCOL_DEFAULT_BASE_URL`），视觉与交互改版留给 [T-060](T-060-provider-presets-settings-ui.md)。
- 文件清单（33 个）：
  - Rust 生产（10 个）：`crates/provider-openai-chat/src/lib.rs`、`src-tauri/src/provider_presets.rs`（新）、`src-tauri/src/provider_config.rs`、`src-tauri/src/dto/provider.rs`、`src-tauri/src/dto/mod.rs`、`src-tauri/src/lib.rs`、`src-tauri/src/runtime/mod.rs`、`src-tauri/src/runtime/profile_ops.rs`、`src-tauri/src/runtime/model_sync.rs`（新）、`src-tauri/src/runtime/turn_runner.rs`。
  - TS 生产（4 个）：`src/types/ipc-provider.ts`、`src/features/settings/provider-profile-draft.ts`、`src/features/settings/ProviderProfileDialog.tsx`、`src/features/settings/settings-index.ts`。
  - Rust 测试（8 个）：`crates/provider-openai-chat/tests/http_stream.rs`、`crates/provider-openai-chat/tests/list_models.rs`、`src-tauri/src/runtime/tests.rs`、`src-tauri/tests/approval_workspace.rs`、`src-tauri/tests/chat_bridge.rs`、`src-tauri/tests/context_budget.rs`、`src-tauri/tests/ipc_contract.rs`、`src-tauri/tests/providers_and_policy.rs`。
  - TS/E2E 测试、夹具与 mock（11 个）：`src/test/fixtures/session-ipc-golden.json`、`src/test/ipc-golden-contract.test.ts`、`src/services/chat.test.ts`、`src/app/App.test.tsx`、`src/features/chat/ChatWorkspace.test.tsx`、`src/features/settings/provider-profile-draft.test.ts`、`src/features/settings/SettingsView.test.tsx`、`src/features/settings/provider-source-scan.test.ts`（新）、`e2e/tauri-mock.ts`、`e2e/settings-providers-policy.spec.ts`、`e2e/smoke.spec.ts`。
- 体量预估：生产代码约 780 行（Rust 约 610 行：注册表约 160、provider_config 约 140、dto/lib 约 135、runtime 拆分与改动约 150、openai-chat 前缀约 25；TS 约 170 行），测试与夹具/mock 约 1,130 行（含 `provider_config.rs` 原约 340 行单测改写约 240 行、`provider_presets.rs` 单测约 100 行、其余 7 个 Rust 测试文件改写与新增约 495 行、前端/E2E 夹具与测试约 295 行）；合计约 1,910 行、33 个文件。因前后端共享 DTO 的破坏性字段收敛必须原子过编译，既有测试文件的字面量适配占 13 个文件；拆出 [T-059](T-059-refresh-provider-models-command.md) 后核心生产改动控制在 800 行内。
- 风险 `high`：持久化 Schema、共享 IPC DTO 与钥匙串边界同时变更。

## 核实记录（2026-12-07 查阅）
- Anthropic 列模型 `GET /v1/models`（分页 `after_id` / `limit`）：https://platform.claude.com/docs/en/api/models/list
- OpenAI 列模型 `GET https://api.openai.com/v1/models`：https://developers.openai.com/api/reference/resources/models
- OpenAI Chat 角色原文（「With o1 models and newer, `developer` messages replace the previous `system` messages.」「With o1 models and newer, use `developer` messages for this purpose instead.」）：https://developers.openai.com/api/reference/resources/chat
- Azure 文档的「`system` 会被视作 `developer`」原文（限 `o4-mini`、`o3`、`o3-mini`、`o1`，非 OpenAI 官方）：https://learn.microsoft.com/en-us/azure/foundry/openai/how-to/reasoning
- DeepSeek：OpenAI 格式 base_url `https://api.deepseek.com`，Anthropic 格式 `https://api.deepseek.com/anthropic`：https://api-docs.deepseek.com/ ；列模型 `GET /models`：https://api-docs.deepseek.com/api/list-models ；Chat 角色与 `stream_options.include_usage`：https://api-docs.deepseek.com/api/create-chat-completion
- OpenRouter：`GET https://openrouter.ai/api/v1/models`（鉴权可选，实测 917,307 字节）：https://openrouter.ai/docs/api-reference/list-available-models ；Chat 端点 `https://openrouter.ai/api/v1/chat/completions` 与流式末块 usage：https://openrouter.ai/docs/api/reference/overview
- Moonshot（Kimi）：服务地址 `https://api.moonshot.cn`、角色、`stream_options.include_usage`：https://platform.kimi.com/docs/api/chat ；列模型 `GET /v1/models`：https://platform.kimi.com/docs/api/list-models
- 智谱：OpenAI 兼容 base_url `https://open.bigmodel.cn/api/paas/v4/`：https://docs.bigmodel.cn/cn/guide/develop/openai/introduction ；对话补全 `POST /paas/v4/chat/completions`、`stream_options.chunk_include_usage`、默认末块返回 usage：https://docs.bigmodel.cn/api-reference/模型-api/对话补全 ；文档索引无列模型接口：https://docs.bigmodel.cn/llms.txt ；模型编码 `glm-5.4`：https://docs.bigmodel.cn/cn/guide/models/glm-5.4.md
- 通义（DashScope）：北京通用域名 `https://dashscope.aliyuncs.com/compatible-mode/v1`「目前仍可继续使用」，建议迁移业务空间专属域名：https://help.aliyun.com/model-studio/base-url ；兼容模式文档仅列 `POST .../chat/completions`，支持 `stream_options.include_usage`：https://help.aliyun.com/zh/model-studio/compatibility-of-openai-with-dashscope ；模型列表接口为原生 `/api/v1/models`、结构 `output.models[].model`：https://help.aliyun.com/zh/model-studio/list-models ；模型编码 `qwen4-max` / `qwen3.7-plus` / `qwen3.8-flash`：https://help.aliyun.com/zh/model-studio/getting-started/models
- 未鉴权探测：`dashscope.aliyuncs.com/compatible-mode/v1/models`、`open.bigmodel.cn/api/paas/v4/models` 均返回 401；鉴权可能先于路由执行，不能据此判定路由存在。

## 待澄清
（无；以下 6 项均已由人类于 2026-12-07 拍板：`system` 角色按主机名全等推断；彻底删除 `maxTokensParam`；智谱与通义使用内置默认模型列表；OpenRouter 与智谱关闭 `include_usage`；首批不加国际站预设；已有配置禁切服务商且自定义改源须带新密钥或显式清除密钥。）
