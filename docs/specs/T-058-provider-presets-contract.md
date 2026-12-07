---
status: todo
updated: 2026-12-07
task: T-058
---

# T-058 服务商预设注册表、连接 Schema/DTO 收敛与模型刷新命令契约

## 目标
后端能按服务商预设解析协议、地址与兼容选项，前端只需提交「预设 + 名称 + 密钥」即可保存可用连接，并能用一条只收 `profileId` 的命令把上游模型写回已保存配置。

## 范围
- 做：
  - 新增 `src-tauri/src/provider_presets.rs` 静态注册表（7 个预设，取值见 [ADR-0021](../architecture/adr/0021-config-file-split-and-provider-presets.md) 第 2 节表格）与 `ResolvedConnection` 解析。
  - `src-tauri/src/provider_config.rs`（[T-057](T-057-split-providers-and-settings-config.md) 更名后）：`ProviderProfileConfig` 改为 `{ id, name, preset, custom?, maxOutputTokens?, syncedModels, customModels, reasoningEfforts }`，新增 `CustomConnectionConfig { protocol, baseUrl, authMode?, includeUsage? }`；默认配置 ID 改为 `anthropic`；系统提示词角色按主机名推断。
  - `src-tauri/src/dto/provider.rs`：删除 `OpenAiSystemRoleDto`、`OpenAiMaxTokensParamDto`、`AnthropicProfileOptionsDto`、`OpenAiChatProfileOptionsDto`；新增 `ProviderPresetIdDto`、`ProviderPresetDto`、`CustomConnectionDto`、`RefreshProviderModelsInput`；按 ADR-0021 第 5 节改写 `ProviderProfileDto`、`RuntimeStatusDto`、`SaveProviderProfileInput`、`SyncProviderModelsInput`。
  - `src-tauri/src/runtime/profile_ops.rs`：保存、同步改读 `ResolvedConnection`；新建即清；新增 `refresh_provider_models`。`turn_runner.rs` 的 `maxOutputTokens` 改读 Profile 顶层字段。宿主不再设置 `OpenAiChatConfig.max_tokens_param`。
  - `src-tauri/src/commands.rs` 与 `capabilities/default.json` 注册第 19 项命令 `refresh_provider_models`。
  - `crates/provider-openai-chat`：`OpenAiChatConfig.api_path_prefix`（默认 `"/v1"`）参与 `stream` 与 `list_models` 的端点拼接。
  - 双端最小接入（保持门禁全绿，不做界面改版）：`src/types/ipc-provider.ts`、`src/services/chat.ts`（新增 `refreshProviderModels`）、黄金夹具 `src/test/fixtures/session-ipc-golden.json`（含 `providerPresets`）、`e2e/tauri-mock.ts`（从夹具读取预设并实现新命令）、`provider-profile-draft.ts` 与 `ProviderProfileDialog.tsx` 的载荷映射（新建草稿一律 `preset: "custom"`；删除「系统提示词角色」与「输出上限字段」两行；预设配置的协议与 Base URL 控件置灰显示解析值）。
- 不做：
  - 设置页弹窗改版、预设选择、「高级」折叠、密钥行合并、保存后自动同步的界面编排（[T-059](T-059-provider-presets-settings-ui.md)）。
  - OpenAI Chat 发送输出上限与其字段名规则（后续另立任务）；协议 crate 内 `MaxTokensParam` 不动。
  - 读取或迁移旧 `connection.json`、清理旧钥匙串条目；国际站预设。
  - 失败后自动换参数重试。

## 行为规格

注册表与解析
- 给定注册表，当读取 `RuntimeStatusDto.providerPresets` 时，那么按 `anthropic, openai, deepseek, openrouter, moonshot, zhipu, dashscope` 顺序返回 7 项，每项 `{ id, name, protocol, baseUrl, supportsModelListing, defaultModels }` 与 ADR-0021 第 2 节表格逐字段一致，且不含 `custom`。
- 给定 `preset: "deepseek"` 的配置，当构建 OpenAI Chat 适配器时，那么 `base_url = "https://api.deepseek.com"`、`api_path_prefix = ""`、角色 `system`、`include_usage = true`，请求发往 `https://api.deepseek.com/chat/completions`。
- 给定 `preset: "zhipu"`，当构建适配器时，那么请求发往 `https://open.bigmodel.cn/api/paas/v4/chat/completions`，`include_usage = false`。
- 给定 `preset: "anthropic"`，当构建适配器时，那么认证头为 `x-api-key`，且无任何输入能把它改为 Bearer。
- 给定 `preset: "openai"`，当构建适配器时，那么使用 Responses 协议、`https://api.openai.com`、`store: None`。
- 给定任意 OpenAI Chat 配置，当编码请求时，那么请求体不含 `max_tokens` 与 `max_completion_tokens`（与现状一致）。

兼容选项推断（仅 `preset: "custom"`）
- 给定自定义 `openai_chat_completions` 且 `baseUrl` 主机名为 `api.openai.com`，当编码请求时，那么系统提示词角色为 `developer`。
- 给定自定义 `openai_chat_completions` 且主机名为其他值（含 `api.openai.com.evil.example`、`127.0.0.1`），那么角色为 `system`。
- 给定自定义 `openai_chat_completions` 传 `includeUsage: false`，那么请求体不含 `stream_options`；未传时含 `stream_options.include_usage: true`。
- 给定自定义 `anthropic_messages` 且未传 `authMode`，那么认证为 `x-api-key`；传 `bearer` 则为 Bearer。

Schema 校验
- 给定 `preset != "custom"` 且带 `custom`，当 `save_provider_profile` 或 `sync_provider_models` 时，那么返回 `INVALID_INPUT`，不触碰钥匙串与磁盘。
- 给定 `preset == "custom"` 且缺 `custom`，那么返回 `INVALID_INPUT`。
- 给定 `custom.protocol = "openai_responses"` 且带 `authMode` 或 `includeUsage`，或 `anthropic_messages` 带 `includeUsage`，或 `openai_chat_completions` 带 `authMode`，那么返回 `INVALID_INPUT`。
- 给定解析后协议不是 `anthropic_messages` 且 `maxOutputTokens` 非空，那么返回 `INVALID_INPUT`；为 `anthropic_messages` 时取值 `1..=1_000_000`，越界报 `INVALID_INPUT`。
- 给定入参含已删除字段（`protocol`、`baseUrl`、`anthropic`、`openaiChat`、`systemRole`、`maxTokensParam`）或任何未知字段，那么反序列化失败。

加载与默认配置
- 给定 `providers.json` 为 T-057 形状（Profile 顶层含 `protocol` / `baseUrl`、缺 `preset`），当加载时，那么回退默认配置：单条 `{ id: "anthropic", name: "Anthropic", preset: "anthropic", customModels: ["claude-sonnet-4-5"] }`，激活该配置与模型。
- 给定已落盘的 Anthropic 配置 `maxOutputTokens: 0`，当加载时，那么该值归 `null`，其余配置保留，不整文件回退。
- 给定新形状的多配置文件，当保存后重读时，那么与写入值相等，且预设配置的落盘 JSON 不含 `protocol` 与 `baseUrl` 键。

密钥安全边界
- 给定 `sync_provider_models` 未传 `apiKey`、传已存在 `profileId`，且请求解析出的 `(preset, protocol, base_url, api_path_prefix)` 与该配置落盘解析结果不一致（例：已存 `preset: "deepseek"`，请求 `preset: "custom"` 指向 `https://attacker.example`），那么返回 `INVALID_INPUT`，不读取钥匙串、不发请求。
- 给定 `sync_provider_models` 请求 `supportsModelListing == false` 的预设（`zhipu` / `dashscope`），那么返回 `INVALID_INPUT`，不发请求。
- 给定 `sync_provider_models` 传 `apiKey`，那么只经单次调用的内存凭据存储使用，调用后钥匙串与 `providers.json` 均无变化。
- 给定 `save_provider_profile` 创建新 `id`、未传 `apiKey`，且钥匙串已有 `provider-profile:<id>` 旧条目，当保存成功后，那么该条目已删除、返回的该配置 `apiKeyConfigured == false`；若删除失败则返回 `CREDENTIAL_ERROR` 且不改盘。
- 给定编辑已存在 `id` 且未传 `apiKey`、未传 `clearApiKey`，那么钥匙串条目保持不变。

`refresh_provider_models`
- 给定已保存的 `preset: "deepseek"` 配置且钥匙串有密钥，当调用 `refresh_provider_models({ profileId })` 且上游返回 `["deepseek-v4-pro","deepseek-flash"]` 时，那么该配置 `syncedModels` 被替换为该列表、`customModels` 不变，返回的 `RuntimeStatusDto` 已写入 `providers.json`。
- 给定该配置为激活配置且 `activeModel == null`，当刷新成功且可用集合非空时，那么 `activeModel` 为首个可用模型；给定 `activeModel` 仍在可用集合内，那么保持不变；给定其已不在集合内，那么改为首个可用模型或 `null`。
- 给定刷新结果不再包含某模型，那么该模型在 `reasoningEfforts` 中的条目被移除（除非它仍在 `customModels` 中）。
- 给定 `profileId` 不存在、或该配置 `supportsModelListing == false`，那么返回 `INVALID_INPUT`。
- 给定钥匙串无条目或为空白，那么返回 `MISSING_API_KEY`；钥匙串读失败返回 `CREDENTIAL_ERROR`；均不发请求。
- 给定上游请求进行期间该配置被删除，或其解析后的 `(preset, protocol, base_url, api_path_prefix)` 被改动，当结果返回时，那么返回 `INVALID_INPUT` 且 `providers.json` 不变。
- 给定上游失败（超时、HTTP 4xx/5xx、超限），那么返回经 `to_ipc_error` 脱敏的错误（上游失败为 `PROVIDER_ERROR`），`providers.json` 不变。
- 给定 `refresh_provider_models` 网络请求进行中，那么其他配置写命令（如 `set_active_model`）不被阻塞。

IPC 与授权
- 给定主窗口本地来源，那么 19 项命令全部通过 ACL；`capabilities/default.json` 的 `allow-*` 恰为 19 项，含 `allow-refresh-provider-models`。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 注册表单测：7 项顺序与逐字段取值、`id` 唯一、`base_url` 通过 `validate_base_url` 且归一化不变、展示名通过 `validate_profile_name`、`default_models` 通过 `validate_model`、`supports_model_listing == false` 当且仅当 `default_models` 非空、非 OpenAI Chat 协议前缀恒为 `/v1` | `cargo test -p zach-agent --lib provider_presets` |
| A2 | `provider_config.rs` 单测：Schema 互斥校验、主机名推断（含 `api.openai.com.evil.example`）、T-057 形状回退默认且默认 ID 为 `anthropic`、预设落盘不含 `protocol`/`baseUrl`、`maxOutputTokens` 加载归 `null` | `cargo test -p zach-agent --lib provider_config` |
| A3 | `api_path_prefix` 为空串、`/v1`、`/v4` 时 mock 服务端收到的 `stream` 与 `list_models` 请求路径；Chat 请求体无输出上限字段 | `cargo test -p provider-openai-chat --test http_stream` 与 `cargo test -p provider-openai-chat --test list_models` |
| A4 | 集成测试：预设带 `custom` 被拒、未传密钥时解析结果不一致被拒且零请求、不支持列模型的预设被拒、新建即清与失败不改盘、`refresh_provider_models` 写回与激活模型收敛、同步期间配置变更被拒且不写盘、上游失败不写盘、`customModels` 不被覆盖 | `cargo test -p zach-agent --test providers_and_policy` |
| A5 | IPC 契约：新 DTO 的 camelCase 键集与 `deny_unknown_fields`（含 `maxTokensParam`、`systemRole` 被拒）、`ProviderPresetDto` 序列化与黄金夹具 `providerPresets` 逐字段相等、19 项命令 ACL 正负向与最小授权、`SaveProviderProfileInput`/`SyncProviderModelsInput` 的 `Debug` 输出 `[REDACTED]` | `cargo test -p zach-agent --test ipc_contract` 与 `cargo test -p zach-agent --test config_contract` |
| A6 | 前端黄金契约：`refreshProviderModels` 调用 `refresh_provider_models` 且键名为 `{ input: { profileId } }`；新形状 `SaveProviderProfileInput` / `SyncProviderModelsInput` 与夹具一致；`provider-profile-draft.test.ts` 覆盖新建草稿生成 `preset: "custom"` 载荷 | `bun run test -- src/test/ipc-golden-contract.test.ts src/features/settings/provider-profile-draft.test.ts` |
| A7 | `e2e/tauri-mock.ts` 从夹具读取 `providerPresets`（不含服务商地址字面量），既有设置页 E2E 在新契约下通过 | `bun run test:e2e -- e2e/settings-providers-policy.spec.ts` |
| A8 | 全工作区门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点
- 契约与取舍见 [ADR-0021](../architecture/adr/0021-config-file-split-and-provider-presets.md) 第 2～6 节；被部分取代的旧契约见 [ADR-0013](../architecture/adr/0013-multi-profile-providers-and-persistent-policy.md) 第 2、4 节与 [ADR-0014](../architecture/adr/0014-reasoning-effort-and-unbounded-steps.md) 决策 8。
- 主机名推断用 `validate_base_url` 已依赖的 `tauri::Url` 解析，比较 `host_str()` 的小写值与 `"api.openai.com"` 全等，不做后缀匹配。
- `refresh_provider_models` 网络请求阶段不持有 `providers_write_lock`，写回阶段持锁重读快照再比较解析结果，避免 30 s 网络请求阻塞其他配置写命令；比较字段固定为 `(preset, protocol, base_url, api_path_prefix)`。
- `ProviderProfileDto.protocol` / `baseUrl` 保留为解析后只读值，`ModelSwitcher`、`formatProfileSummary`、`settings-index.ts` 无需改读法。
- 最小前端接入只保证现有弹窗在新契约下可用（新建走 `custom`，编辑预设配置时协议与地址置灰），视觉与交互改版全部留给 T-059。
- 体量预估：Rust 生产代码约 530 行（注册表约 150、provider_config/dto 约 200、profile_ops 与命令约 180），TS 生产代码约 90 行，测试与夹具约 650 行，合计约 1,270 行，文件约 20 个；在单任务上限内。
- 风险 `high`：持久化 Schema、IPC 命令与 DTO、钥匙串边界同时变更。

## 待澄清
以下各项人类已于 2026-12-07 决定，记录在此供实现时对照。

1. **`system` 角色**：OpenAI 官方 Chat API 参考只写「o1 及更新模型用 `developer` 取代 `system`」，「`system` 会被视作 `developer`」仅见于 Microsoft Azure 文档。已决定：按主机名推断（`api.openai.com` 发 `developer`，其余发 `system`），不提供覆盖开关。
2. **输出上限字段**：已决定彻底删除 `maxTokensParam`（DTO、自定义高级项、推断规则）；「最大输出 Token」只对 Anthropic 协议有效；OpenAI Chat 发送输出上限另立后续任务。
3. **智谱与通义不调用列模型接口**：已决定内置默认模型 `glm-5.4` 与 `qwen4-max` / `qwen3.7-plus` / `qwen3.8-flash`（2026-12-07 官方文档快照）。
4. **OpenRouter 与智谱关闭 `include_usage`**：已决定由预设决定兼容选项，两家关闭（流末块仍返回 usage）。
5. **地域**：已决定首批不加国际站预设；Moonshot 只收录 `api.moonshot.cn`，通义只收录北京通用域名 `dashscope.aliyuncs.com`。
