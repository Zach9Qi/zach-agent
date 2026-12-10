---
status: accepted
updated: 2026-12-10
---

# ADR-0021 配置文件拆分、服务商预设注册表、兼容选项收敛与保存后模型同步契约（部分取代 0013、0014）

> 后续演进：第 1、2 节的模块落点（`config_store`、`provider_config`、`settings_config`、`policy_config`、`provider_presets`）、`ChatRuntime::new(config_dir, credentials)` 双参构造签名与 `providers_and_policy` 集成测试已由 [ADR-0024](0024-headless-agent-runtime-and-turn-outcomes.md)（`T-075`）整体迁入无头 `crates/agent-runtime/`，`src-tauri/src/` 仅保留 5 个纯桌面壳文件；第 5 节的 `capabilities/default.json` 命令清单随后经 `T-061`、[ADR-0022](0022-terminal-shell-selection-and-syntax-scoped-approval.md)、[ADR-0023](0023-message-timestamps-and-session-rewind.md) 与 [ADR-0025](0025-context-management-and-compaction.md) 扩展至 27 项。配置文件语义、预设注册表与密钥安全边界保持不变。

## 背景

设置页「模型与连接」的连接配置弹窗直接暴露协议层细节：协议类型、Base URL、Anthropic 认证模式、OpenAI Chat 的系统提示词角色 / 输出上限字段 / 流式用量统计、Responses 的只读「会话状态模式」行与独立的「钥匙串状态」行。人类已于 2026-12-07 拍板：新建配置先选服务商预设，预设决定协议、Base URL 与兼容选项；兼容开关收敛，删除输出上限字段选项，不做任何「失败后换参数自动重试」；必要时保存后自动同步一次模型；同时把 `connection.json` 拆成 `providers.json` 与 `settings.json`。

现行契约见 [ADR-0013](0013-multi-profile-providers-and-persistent-policy.md) 第 1～4 节与 [ADR-0014](0014-reasoning-effort-and-unbounded-steps.md) 决策 7、8。本 ADR 改写其中的配置文件、Profile 形状、OpenAI Chat 端点拼接、`policy.json` 路径推导与命令清单；`sync_provider_models` 的密钥安全边界、钥匙串账户名规则与 `send_message` 前置阶段单次快照规则保持不变。

代码现状里有四条事实直接影响决策：

1. `connection.json` 同时存服务商配置与通用运行偏好 `maxSteps`（`src-tauri/src/config.rs` 的 `ConnectionStoreConfig`），文件名是单连接时代遗留；`policy.json` 路径由 `derive_policy_path_from_config(config_path)` 推导（`src-tauri/src/policy_config.rs:82`），`ChatRuntime::with_components` 以 `connection.json` 完整路径为入参（`src-tauri/src/runtime/mod.rs:93`），测试中有 25 处 `with_components` 调用。
2. 三个适配器都按 `{baseUrl}/v1/<资源>` 拼接端点（`crates/provider-openai-chat/src/lib.rs:173,242` 等），`baseUrl` 语义是「不含 `/v1` 的根地址」。智谱的 OpenAI 兼容路径是 `/api/paas/v4/chat/completions`，DeepSeek 官方文档给的是 `https://api.deepseek.com/chat/completions`，这两家无法用「根地址 + 固定 `/v1`」表达。
3. OpenAI Chat 路径当前**从不发送**输出上限字段：`src-tauri/src/runtime/turn_runner.rs:382-393` 只在 `anthropic_messages` 协议下设置 `TurnRequest.max_tokens`。
4. OpenAI Chat 流解码器在任意数据块出现 `usage` 时都会解析（`crates/provider-openai-chat/src/sse.rs:235-237`），不依赖请求里是否带 `stream_options.include_usage`。

## 决策

### 1. 配置文件拆分：`providers.json` 与 `settings.json`

- `app_config_dir` 下的配置文件改为三份，各自独立读写：
  - `providers.json`：`activeProfileId`、`activeModel`、`favoriteModels`、`recentModels`（上限 10 条、仅实际发消息时记录并按最久未用淘汰）、`profiles`（含各 Profile 的 `maxOutputTokens`，2026-12-08 修订：移除按模型 `reasoningEfforts`）。根结构 `ConnectionStoreConfig` 更名为 `ProviderStoreConfig`，去掉 `maxSteps`。
  - `settings.json`：通用运行偏好，根结构 `AppSettingsConfig { maxSteps?: number | null, reasoningEffort?: ReasoningEffortDto | null }`（`camelCase`、`deny_unknown_fields`，字段 `#[serde(default)]`），作为以后通用设置的归宿（2026-12-08 修订：新增全局 `reasoningEffort`，仅接受三协议通用五档 `low`/`medium`/`high`/`xhigh`/`max`，加载期非通用值归 `null` 不影响 `maxSteps`；2026-12-09 演进：`terminalShell` 字段见 [ADR-0022](0022-terminal-shell-selection-and-syntax-scoped-approval.md) 第 7 节）。
  - `policy.json`：形状与语义不变。
- 三个文件都沿用现有原子写（同目录唯一临时文件 + `sync_all` + 关闭句柄 + `rename`）与「不存在、解析失败或一致性校验失败时回退默认」语义。`settings.json` 加载时把越界 `maxSteps` 与非通用 `reasoningEffort` 分别归 `null`，默认 `{ maxSteps: null, reasoningEffort: null }`。
- 不迁移、不读取旧 `connection.json`：启动时忽略它，也不主动删除。
- 模块落点（`src-tauri/src/`）：新增 `config_store.rs`（`PROVIDERS_CONFIG_FILENAME`、`SETTINGS_CONFIG_FILENAME`、从 `policy_config.rs` 移入的 `POLICY_CONFIG_FILENAME`，`ConfigPaths { providers, settings, policy }` 与 `ConfigPaths::in_dir`，从 `config.rs` 移入的 `write_json_atomic`）；`config.rs` 更名为 `provider_config.rs`；新增 `settings_config.rs`（`AppSettingsConfig`、`validate_max_steps`、加载与原子保存）；`policy_config.rs` 删除 `derive_policy_path_from_config`。
- 运行时与测试注入：`ChatRuntime::new(config_dir)` 与 `with_components(config_dir, credentials, http_client)` 改收 `app_config_dir` 目录；`with_policy_path` 保留；`with_max_steps` 改写内存 `AppSettingsConfig`。字段 `config_*` 更名为 `providers_*`，新增 `settings_path` / `settings` / `settings_write_lock`；`lib.rs` 的 `.setup` 改传 `app_config_dir()?`。
- 读写来源：`RuntimeStatusDto.maxSteps` 形状不变，值改读 `settings` 快照；`set_max_steps` 只持 `settings_write_lock` 写 `settings.json`；服务商命令只写 `providers.json`。`send_message` 前置阶段各读一次两份快照。
- **旧钥匙串条目（随拆分同时生效）**：忽略旧文件后，旧 `provider-profile:<id>` 条目成为孤儿，但可能被同名新配置继承并发往不匹配的地址。因此与拆分同批落地两条规则：
  - 默认 `providers.json` 为空（`activeProfileId: null`、`activeModel: null`、`profiles: []`，2026-12-08 修订：不预置默认服务商与默认模型），首次启动不读取任何旧钥匙串条目。
  - **新建即清**：`save_provider_profile` 创建当前列表中不存在的 `id` 且未传 `apiKey` 时，先对 `provider-profile:<id>` 执行幂等 `delete_secret`（`NoEntry` 视为成功）再落盘；删除失败报 `CREDENTIAL_ERROR` 且不改盘。前端生成的新 ID（如 `anthropic-1`）可能与旧 ID 重名，此规则防止静默继承旧密钥。

理由：配置与会话数据分离。会话库 `app_data_dir/zach-agent.sqlite` 在首个正式版本前随 Schema 变更删库重建，配置不应跟着丢；Tauri 惯例是用户配置放 `app_config_dir`、应用数据放 `app_data_dir`；存储插件（`crates/storage-sqlite`）只管会话与 Trace，不应感知服务商。`connection.json` 是单连接时代的名字，按领域拆开后改服务商不会与改步数争同一把写锁，以后新增通用设置也有明确去处。

### 2. 预设注册表：唯一真相源在宿主 `src-tauri/src/provider_presets.rs`

- 以 `const` 静态表定义 7 个预设。放在宿主而不是协议 crate：预设同时引用三个协议 crate 的配置类型与宿主的 `ProtocolKindDto`，宿主是唯一同时依赖它们的组合根；协议 crate 不应知道「DeepSeek」这类商业实体。
- 前端不保存任何预设 Base URL 或协议默认值，注册表经 `RuntimeStatusDto.providerPresets` 下发（第 5 节），不新增「列预设」命令：表只有 7 行，跟随状态返回的开销可以忽略。
- 条目字段：`id`、`name`（展示名，也是新建配置的预填名称）、`protocol`、`base_url`（根地址）、`api_path_prefix`（仅 OpenAI Chat 使用，其余协议恒为 `/v1`）、`supports_model_listing`、`default_models`、OpenAI Chat 的 `system_role` 与 `include_usage`、Anthropic 的 `auth_mode`。
- 首批不加国际站预设（人类 2026-12-07 决定）；国际站与通义业务空间专属域名走自定义配置。

首批预设（2026-12-07 核实，官方文档链接与原文见 [T-058](../../specs/T-058-provider-presets-contract.md)「核实记录」）：

| `id` | 展示名 | 协议 | `base_url` | 路径前缀 | 列模型 | `system_role` | `include_usage` | 认证 | `default_models` |
|---|---|---|---|---|---|---|---|---|---|
| `anthropic` | Anthropic | `anthropic_messages` | `https://api.anthropic.com` | `/v1` | 支持（分页） | - | - | `x-api-key` | 空 |
| `openai` | OpenAI | `openai_responses` | `https://api.openai.com` | `/v1` | 支持 | - | - | Bearer | 空 |
| `deepseek` | DeepSeek | `openai_chat_completions` | `https://api.deepseek.com` | 空串 | 支持（`GET /models`） | `system` | `true` | Bearer | 空 |
| `openrouter` | OpenRouter | `openai_chat_completions` | `https://openrouter.ai/api` | `/v1` | 支持 | `system` | `false` | Bearer | 空 |
| `moonshot` | Moonshot（Kimi） | `openai_chat_completions` | `https://api.moonshot.cn` | `/v1` | 支持 | `system` | `true` | Bearer | 空 |
| `zhipu` | 智谱 | `openai_chat_completions` | `https://open.bigmodel.cn/api/paas` | `/v4` | 不支持 | `system` | `false` | Bearer | `glm-5.4` |
| `dashscope` | 通义（DashScope） | `openai_chat_completions` | `https://dashscope.aliyuncs.com/compatible-mode` | `/v1` | 不支持 | `system` | `true` | Bearer | `qwen4-max`、`qwen3.7-plus`、`qwen3.8-flash` |

取值理由：

- DeepSeek 官方 Chat 文档的角色不含 `developer`，所以全部兼容预设固定 `system`。
- OpenRouter 请求体 schema 没有 `stream_options`，但「usage 在最后一个数据块恰好返回一次」；智谱对应字段名是 `stream_options.chunk_include_usage`，且默认在最后一块返回 `usage`。两家关掉 `include_usage` 不丢用量（背景第 4 条），也不发送对方未文档化的参数。
- 智谱与通义兼容模式的官方文档都没有列模型接口（通义的 `/api/v1/models` 返回 `output.models[].model`，与 OpenAI 形状不同），按「不支持」处理并内置默认模型。默认模型只是快照，用户可删，变动后改注册表一行。
- OpenRouter 公开目录实测响应体 917,307 字节，低于 ADR-0013 的 `MAX_MODELS_BODY_BYTES`（2 MiB），不调整上限。

### 3. 兼容选项收敛（不做任何失败后自动换参数重试）

- **系统提示词角色**：删除该选项与 `OpenAiSystemRoleDto`。OpenAI 官方 Chat API 参考只写「o1 及更新模型用 `developer` 取代 `system`」，「`system` 会被视作 `developer`」只出现在 Microsoft Azure 文档里。按人类确认改为推断：预设取注册表值；自定义配置在 `baseUrl` 主机名（小写、全等）为 `api.openai.com` 时发 `developer`，其余发 `system`。不提供覆盖开关。
- **输出上限字段**：彻底删除 `maxTokensParam` 选项与 `OpenAiMaxTokensParamDto`。宿主构建 `OpenAiChatConfig` 时不再设置 `max_tokens_param`，取协议 crate 默认值；按背景第 3 条，请求体不受影响。OpenAI Chat 发送输出上限另立后续任务。
- **最大输出 Token**：只对 `anthropic_messages` 有效，上提为 Profile 顶层 `maxOutputTokens`；解析后协议不是 `anthropic_messages` 时必须为空（取值范围与加载期越界归 `null` 规则不变）。
- **流式用量统计**：预设取注册表值；自定义配置可选覆盖 `includeUsage`，缺省 `true`。
- **认证模式**：Anthropic 预设固定 `x-api-key`；自定义 `anthropic_messages` 可选覆盖 `authMode`，缺省 `api_key`。
- **路径前缀（改写 ADR-0013 第 1 节端点拼接）**：`OpenAiChatConfig` 新增 `api_path_prefix: String`（默认 `"/v1"`），`stream` 与 `list_models` 分别请求 `{base_url}{api_path_prefix}/chat/completions` 与 `{base_url}{api_path_prefix}/models`。只有注册表能设置非默认前缀；自定义配置恒为 `/v1`。Anthropic 与 Responses 的拼接不变。

### 4. `providers.json` 中的 Profile 形状

```text
ProviderProfileConfig {            // camelCase, deny_unknown_fields
  id, name,
  preset: "anthropic" | "openai" | "deepseek" | "openrouter" | "moonshot" | "zhipu" | "dashscope" | "custom",
  custom?: CustomConnectionConfig, // 当且仅当 preset == "custom" 时存在
  maxOutputTokens?: number | null, // 仅解析后协议为 anthropic_messages 时可非空
  syncedModels, customModels
}
CustomConnectionConfig {           // camelCase, deny_unknown_fields
  protocol, baseUrl,
  authMode?: "api_key" | "bearer", // 仅 anthropic_messages
  includeUsage?: boolean           // 仅 openai_chat_completions；缺省 true
}
```

- 删除 Profile 顶层的 `protocol`、`baseUrl`、`anthropic`、`openaiChat`。预设配置的协议与地址不落盘，每次由注册表解析。
- 宿主内部新增 `ResolvedConnection { preset, protocol, base_url, api_path_prefix, auth_mode, system_role, include_usage, supports_model_listing }`，由 `ProviderProfileConfig::resolve()` 产出；适配器构建、`send_message` 快照与 `sync_provider_models` 一律只读它。
- 校验：`preset != custom` 却带 `custom`、`preset == custom` 却缺 `custom`、`custom` 内出现与 `protocol` 不匹配的字段、非 Anthropic 协议的 `maxOutputTokens` 非空，保存时报 `INVALID_INPUT`，加载时整文件回退默认。
- 默认 `providers.json`：空配置 `{ activeProfileId: null, activeModel: null, profiles: [] }`（2026-12-08 修订，不预置默认服务商或模型）。

### 5. IPC 与 DTO（19 项命令）

- `RuntimeStatusDto` 新增 `providerPresets: ProviderPresetDto[]`（第 2 节表序），`maxSteps` 与全局 `reasoningEffort` 来源见第 1 节，`supportedReasoningEfforts` 下发三协议通用五档（`low`/`medium`/`high`/`xhigh`/`max`），`set_model_reasoning_effort` 替换为 `set_reasoning_effort`（权限 `allow-set-reasoning-effort`）。`ProviderPresetDto = { id, name, protocol, baseUrl, supportsModelListing, defaultModels }`。
- `ProviderProfileDto = { id, name, preset, protocol, baseUrl, custom?, maxOutputTokens, syncedModels, customModels, supportsModelListing, apiKeyConfigured }`；`protocol`、`baseUrl`、`supportsModelListing` 是解析后的只读值。
- `SaveProviderProfileInput = { id, name, preset, custom?, maxOutputTokens?, syncedModels, customModels, apiKey?, clearApiKey?, activate?, preferredModel? }`。
- `SyncProviderModelsInput = { profileId?, preset, custom?, apiKey? }`，返回 `{ models }`。`supportsModelListing == false` 的预设直接报 `INVALID_INPUT`，不发请求。
- 新增命令 `refresh_provider_models`（权限 `allow-refresh-provider-models`），入参 `{ profileId }`，返回 `RuntimeStatusDto`：
  1. 校验 `profileId` 存在且 `supportsModelListing == true`（否则 `INVALID_INPUT`）；钥匙串为 `Ok(None)` 或纯空白报 `MISSING_API_KEY`，`Err(_)` 报 `CREDENTIAL_ERROR`。
  2. **不持有** `providers_write_lock` 发起 `list_models`（整体超时 30 s），只用已落盘配置的 `ResolvedConnection` 与钥匙串密钥。
  3. 结果返回后加锁重读快照：Profile 已删除，或 `(preset, protocol, base_url, api_path_prefix)` 与第 1 步不一致时报 `INVALID_INPUT`（「连接配置在同步期间已变更，请重试」）且不写盘。
  4. 只替换该 Profile 的 `syncedModels`；若它是激活配置且 `activeModel` 为空或不在可用集合内，改为首个可用模型（可能为 `null`）；原子写 `providers.json` 并返回状态。
- 保存后自动同步由前端编排，只在新建配置、新填或更换密钥、自定义配置修改 Base URL 或接口类型时触发；失败只提示，不回滚保存。不并入 `save_provider_profile`：保存会被最长 30 s 的网络请求拖住，且失败语义会和保存失败混在一起。
- `capabilities/default.json` 由 18 项 `allow-*` 增至 19 项。

### 6. 密钥安全边界（不放宽）

- ADR-0013 第 2 节的 `sync_provider_models` 规则全部保留，比较对象改为请求解析出的 `(preset, protocol, base_url, api_path_prefix)`：未传 `apiKey` 时必须带已存在的 `profileId`，且与该 Profile 落盘解析结果完全一致，否则 `INVALID_INPUT`。
- 预设配置的地址只来自注册表：入参在 `preset != custom` 时携带 `custom` 一律 `INVALID_INPUT`；`refresh_provider_models` 只收 `profileId`。
- `save_provider_profile` 对已存在 `id` 增加两条校验（人类 2026-12-07 选定后端拦截），均在触碰钥匙串与磁盘之前执行：
  - `preset` 与已存值不同，报 `INVALID_INPUT`（改服务商须新建配置）。
  - 自定义配置新 `baseUrl` 的源（scheme、host、port 三元组：scheme 与 host 小写，port 缺省时按 scheme 取 80 / 443）与已存值不同，且既未传 `apiKey` 也未传 `clearApiKey: true`，报 `INVALID_INPUT`，防止已存密钥被带到新主机。同源仅改路径或接口类型不受此限。
- 第 1 节的空默认配置与新建即清规则同属本边界。临时 `apiKey` 仍只放进单次调用的 `SingleSecretCredentialStore`，不写钥匙串、不落盘。

## 备选方案与放弃原因

- **配置放进 SQLite**：会话库随 Schema 变更删库重建时配置会一起丢；存储插件要开始感知服务商与通用设置；配置也失去可直接查看与手工修复的 JSON 形态。
- **单文件仅改名**：服务商配置与通用偏好仍共用写锁与整文件回退，服务商配置损坏会连带重置步数上限。
- **预设注册表放前端 TS 常量**：前后端各一份会漂移，后端也无法据此拒绝伪造地址。
- **预设落盘时仍写 `protocol` / `baseUrl`**：注册表变更会让旧文件整体回退或需要迁移逻辑。
- **新增 `list_provider_presets` 命令**：多一项权限与一次加载时序，收益只是少传 7 行静态数据。
- **把模型同步并入 `save_provider_profile`**：保存被网络拖住，失败语义混杂。
- **前端保存后调用 `sync_provider_models` 再二次保存**：两次往返之间配置可能被改，且弹窗此时已卸载。
- **保留 `maxTokensParam`**：当前请求体从不带输出上限，选项无效果。
- **系统提示词角色固定 `system`**：OpenAI 官方文档没有保证 `system` 等价于 `developer`，对官方主机保守发 `developer`。
- **智谱走 Anthropic 兼容端点**：[T-054](../../specs/T-054-anthropic-prompt-caching.md) 的顶层 `cache_control` 只按官方端点验证过；OpenAI 兼容路径有完整官方文档。
- **为智谱 / 通义仍尝试 `GET /models`**：官方无文档，每次同步都可能失败。
- **只在前端拦截改主机不填密钥**：绕过前端直接调 IPC 即可把密钥带到新主机。

## 后果（好的和坏的）

- **好**：新建预设配置只需选服务商、确认名称、填密钥；加一家服务商是一行注册表加一条单测；DeepSeek 等拒收 `developer` 的服务商不再因默认值报错；服务商配置损坏不再连带重置步数上限，会话库删库重建不影响配置。
- **坏（旧配置，用户需重建）**：升级后不再读取 `connection.json`，服务商默认为空，单轮最大步数回到「不设上限」。用户须重建全部连接配置并重新设置步数上限。旧 `connection.json` 不被读取也不被删除，可手动删除。
- **坏（钥匙串）**：账户名规则 `provider-profile:<id>` 与服务名不变。旧条目不会被自动删除，成为孤儿，可在系统钥匙串管理器手动清理；应用只会在新建同名配置时触碰它们，且会先删除。
- **坏（契约）**：`RuntimeStatusDto`、`ProviderProfileDto`、`SaveProviderProfileInput`、`SyncProviderModelsInput` 破坏性变更，须同步改 Rust DTO、`src/types/ipc-provider.ts`、黄金夹具、`e2e/tauri-mock.ts` 与相关测试；命令数 18 → 19；`with_components` 入参由文件路径改为目录，25 处测试调用随之修改。
- **坏（能力边界）**：自定义 OpenAI Chat 路径前缀固定 `/v1`；智谱、通义默认模型会过时；无国际站预设；OpenAI Chat 仍不能设置最大输出 Token；改自定义配置主机必须重填密钥。

## 如何机械地守住这个决策

- `settings_config.rs` 与 `provider_config.rs` 单测：原子写后同目录只剩目标文件；损坏或旧形状回退默认；越界 `maxSteps` 归 `null`；主机名推断（含 `api.openai.com.evil.example`）。
- `src-tauri/tests/providers_and_policy.rs`：旧 `connection.json` 被忽略且原样保留；存在旧持久化文件加同名钥匙串条目时，首次启动默认 `profiles` 为空且零钥匙串读取，新建同名不带密钥配置先删旧条目且 `apiKeyConfigured` 为 `false`；新建即清失败时 `CREDENTIAL_ERROR` 且不写盘；`set_max_steps` 只改 `settings.json`；预设变更与改主机不带密钥被拒；`refresh_provider_models` 写回、同步期间配置变更被拒、`customModels` 不被覆盖。
- `provider_presets.rs` 单测：`id` 唯一且顺序固定；`base_url` 通过 `validate_base_url` 且归一化不变；`default_models` 通过 `validate_model`；`supports_model_listing == false` 当且仅当 `default_models` 非空；非 OpenAI Chat 前缀恒为 `/v1`。
- `crates/provider-openai-chat` 的 mock 测试锁定前缀为空串、`/v1`、`/v4` 时的实际请求路径。
- `src-tauri/tests/ipc_contract.rs`：`ProviderPresetDto` 与黄金夹具 `providerPresets` 逐字段相等；含 `maxTokensParam` / `systemRole` 的入参被拒；19 项命令 ACL 正负向。
- 前端：`src/**/*.{ts,tsx}`（排除测试）与 `e2e/tauri-mock.ts` 不得出现 7 个服务商域名字面量（vitest 扫描，黄金夹具除外）；`settings-index.test.ts` 断言 `PROVIDERS_UI_KEYWORDS` 中每个界面关键词都出现在 `src/features/settings/` 非测试源码中（排除 `settings-index.ts` 自身），且已删除控件词不再命中。
