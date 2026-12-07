---
status: proposed
updated: 2026-12-07
---

# ADR-0021 配置文件拆分、服务商预设注册表、兼容选项收敛与保存后模型同步契约（部分取代 0013、0014）

## 背景

设置页「模型与连接」的连接配置弹窗直接暴露协议层细节：协议类型、Base URL、Anthropic 认证模式、OpenAI Chat 的系统提示词角色 / 输出上限字段 / 流式用量统计、Responses 的只读「会话状态模式」行与独立的「钥匙串状态」行。人类已于 2026-12-07 拍板：新建配置先选服务商预设，预设决定协议、Base URL 与兼容选项；兼容开关收敛，删除输出上限字段选项，不做任何「失败后换参数自动重试」；必要时保存后自动同步一次模型；同时把 `connection.json` 拆成 `providers.json` 与 `settings.json`。

现行契约见 [ADR-0013](0013-multi-profile-providers-and-persistent-policy.md) 第 2、3、4 节（Profile 形状、协议专属选项互斥挂载、`policy.json` 路径推导、18 项命令）与 [ADR-0014](0014-reasoning-effort-and-unbounded-steps.md) 决策 7、8（`maxSteps` 存于 `connection.json`、Anthropic `maxOutputTokens`）。本 ADR 改写这些部分；`sync_provider_models` 的密钥安全边界、钥匙串账户名规则与 `send_message` 前置阶段单次快照规则保持不变。

代码现状里有四条事实直接影响决策：

1. `connection.json` 同时存服务商配置与通用运行偏好 `maxSteps`（`src-tauri/src/config.rs` 的 `ConnectionStoreConfig`），文件名是单连接时代遗留；`policy.json` 路径由 `derive_policy_path_from_config(config_path)` 从 `connection.json` 路径推导（`src-tauri/src/policy_config.rs:82`），`ChatRuntime::with_components` 以 `connection.json` 的完整路径为入参（`src-tauri/src/runtime/mod.rs:93`），测试有 38 处按此注入。
2. 三个适配器都按 `{baseUrl}/v1/<资源>` 拼接端点（`crates/provider-openai-chat/src/lib.rs:173,242` 等），所以 `baseUrl` 语义是「不含 `/v1` 的根地址」。智谱的 OpenAI 兼容路径是 `/api/paas/v4/chat/completions`，DeepSeek 官方文档给的是 `https://api.deepseek.com/chat/completions`（不带 `/v1`），这两家无法用「根地址 + 固定 `/v1`」表达。
3. OpenAI Chat 路径当前**从不发送**输出上限字段：`src-tauri/src/runtime/turn_runner.rs:382-393` 只在 `anthropic_messages` 协议下设置 `TurnRequest.max_tokens`，`crates/provider-openai-chat/src/encode.rs:346-350` 在 `max_tokens == None` 时两个字段都不输出。
4. OpenAI Chat 流解码器在任意数据块出现 `usage` 时都会解析（`crates/provider-openai-chat/src/sse.rs:235-237`），不依赖请求里是否带 `stream_options.include_usage`。

## 决策

### 1. 配置文件拆分：`providers.json` 与 `settings.json`

- `app_config_dir` 下的配置文件从 `connection.json` + `policy.json` 改为三份，各自独立读写：
  - `providers.json`：服务商相关的全部内容，即 `activeProfileId`、`activeModel`、`profiles`（含各 Profile 的 `reasoningEfforts` 与 `maxOutputTokens`）。根结构 `ConnectionStoreConfig` 更名为 `ProviderStoreConfig`，去掉 `maxSteps`。
  - `settings.json`：通用运行偏好，根结构 `AppSettingsConfig { maxSteps?: number | null }`（`camelCase`、`deny_unknown_fields`，字段 `#[serde(default)]`），作为以后通用设置的归宿。
  - `policy.json`：形状与语义不变。
- 三个文件都沿用现有原子写（同目录唯一临时文件 + `sync_all` + 关闭句柄 + `rename`）与「文件不存在、解析失败或一致性校验失败时回退默认」语义。`settings.json` 加载时把越界 `maxSteps` 归 `null`（ADR-0014 决策 6 的规则搬过来），默认 `{ maxSteps: null }`。
- 不迁移、不读取旧 `connection.json`：启动时忽略它，也不主动删除。
- 模块落点（`src-tauri/src/`）：
  - 新增 `config_store.rs`：三个文件名常量 `PROVIDERS_CONFIG_FILENAME = "providers.json"`、`SETTINGS_CONFIG_FILENAME = "settings.json"`、`POLICY_CONFIG_FILENAME = "policy.json"`（从 `policy_config.rs` 移入）；`ConfigPaths { providers, settings, policy }` 与 `ConfigPaths::in_dir(app_config_dir)`；从 `config.rs` 移入的 `write_json_atomic`。
  - `config.rs` 更名为 `provider_config.rs`，只保留服务商配置的类型、校验与加载/保存（`load_provider_store_or_default`、`save_provider_store_atomic`）。
  - 新增 `settings_config.rs`：`AppSettingsConfig`、`validate_max_steps`（从 `config.rs` 移入）、`load_settings_or_default`、`save_settings_atomic`。
  - `policy_config.rs`：删除 `derive_policy_path_from_config`，路径改由 `ConfigPaths` 给出。
- 运行时与测试注入：`ChatRuntime::new(config_dir)` 与 `ChatRuntime::with_components(config_dir, credentials, http_client)` 改收 `app_config_dir` 目录，内部 `ConfigPaths::in_dir` 推导三份路径；`with_policy_path` 保留供策略测试单独注入；`with_max_steps` 改写内存中的 `AppSettingsConfig`。`ChatRuntime` 的 `config_path` / `config` / `config_write_lock` 更名为 `providers_path` / `providers` / `providers_write_lock`，新增 `settings_path` / `settings` / `settings_write_lock`。`lib.rs` 的 `.setup` 改传 `app.path().app_config_dir()?`。
- 读写来源：`RuntimeStatusDto.maxSteps` 字段与 IPC 形状不变，值改读 `settings` 快照；`set_max_steps` 只持 `settings_write_lock` 写 `settings.json`，不触碰 `providers.json`；其余服务商命令只写 `providers.json`。`send_message` 前置阶段各读一次 `providers` 与 `settings` 快照，进行中的运行不受后续修改影响。

理由：

- 配置与会话数据分离。会话库 `app_data_dir/zach-agent.sqlite` 在首个正式版本前随 Schema 变更删库重建，配置不应跟着丢；Tauri 惯例是用户配置放 `app_config_dir`、应用数据放 `app_data_dir`。存储插件（`crates/storage-sqlite`）只管会话与 Trace，不应感知服务商。
- `connection.json` 是单连接时代的名字，现在既装多服务商又装通用偏好，名字与内容都不再对应。按领域拆开后，改服务商不会与改步数争同一把写锁，以后新增通用设置也有明确去处。

### 2. 预设注册表：唯一真相源在宿主 `src-tauri/src/provider_presets.rs`

- 新增模块 `src-tauri/src/provider_presets.rs`，以 `const` 静态表定义 7 个预设。放在宿主而不是协议 crate：预设要同时引用三个协议 crate 的配置类型与宿主的 `ProtocolKindDto`，宿主是唯一同时依赖它们的组合根；协议 crate 不应知道「DeepSeek」这类商业实体。
- 前端不再保存任何预设 Base URL 或协议默认值。注册表经 `RuntimeStatusDto.providerPresets` 下发（见第 5 节），不新增「列预设」命令：表只有 7 行，跟随每次状态返回的开销可以忽略，前端也无需额外加载时序。
- 注册表条目字段：`id`、`name`（展示名，也是新建配置的默认名称）、`protocol`、`base_url`（根地址，语义同自定义配置）、`api_path_prefix`（仅 OpenAI Chat 使用；其余协议恒为 `/v1`，由单测锁定）、`supports_model_listing`、`default_models`、OpenAI Chat 的 `system_role` 与 `include_usage`、Anthropic 的 `auth_mode`。
- 首批只收录下表 7 家的中国大陆或全球默认地址，不加国际站预设（人类 2026-12-07 决定）；国际站与通义业务空间专属域名走自定义配置。

首批预设（2026-12-07 核实，依据见文末「核实记录」）：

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

- DeepSeek 官方 Chat 文档列出的角色只有 `system` / `user` / `assistant` / `tool` / `latest_reminder`，不含 `developer`，所以全部兼容预设固定 `system`。
- OpenRouter 文档的请求体 schema 没有 `stream_options`，但写明「usage 在最后一个数据块恰好返回一次」；智谱对应字段名是 `stream_options.chunk_include_usage` 而非 `include_usage`，且默认在最后一块返回 `usage`。两家关掉 `include_usage` 不丢用量（背景第 4 条），也不发送对方未文档化的参数。
- 智谱与通义兼容模式的官方文档都没有列模型接口（通义的模型列表接口是 `/api/v1/models`，响应结构为 `output.models[].model`，与 OpenAI 形状不同），按「不支持」处理并给出内置默认模型。默认模型只是快照，用户可删，模型变动后改注册表一行即可。
- OpenRouter 公开目录 `GET https://openrouter.ai/api/v1/models` 2026-12-07 实测响应体 917,307 字节，低于 ADR-0013 的 `MAX_MODELS_BODY_BYTES`（2 MiB），不调整上限。

### 3. 兼容选项收敛（不做任何失败后自动换参数重试）

- **系统提示词角色**：删除该选项与 `OpenAiSystemRoleDto`。OpenAI 官方 Chat API 参考只写「o1 及更新模型用 `developer` 消息取代 `system`」，没有写「`system` 会被视作 `developer`」；后一说法只出现在 Microsoft Azure 推理模型文档里（限 `o4-mini`、`o3`、`o3-mini`、`o1`）。核实不成立，按人类确认改为推断：预设取注册表值（全部 `system`）；自定义配置在 `baseUrl` 主机名（小写比较、全等）为 `api.openai.com` 时发 `developer`，其余发 `system`。不提供覆盖开关。
- **输出上限字段**：彻底删除 `maxTokensParam` 选项（DTO、自定义高级项、推断规则都不保留），删除 `OpenAiMaxTokensParamDto`。宿主构建 `OpenAiChatConfig` 时不再设置 `max_tokens_param`，取协议 crate 默认值；按背景第 3 条，当前请求体不受影响。协议 crate 内的 `MaxTokensParam` 不在本批改动范围。OpenAI Chat 发送输出上限另立后续任务，届时再决定字段名规则。
- **最大输出 Token**：只对 `anthropic_messages` 协议有效。从 `anthropic` 子对象上提为 Profile 顶层 `maxOutputTokens`，解析后协议不是 `anthropic_messages` 时必须为空（取值 `1..=1_000_000` 不变，ADR-0014 决策 6 的加载期越界归 `null` 规则保留）。
- **流式用量统计**：预设取注册表值；自定义配置可选覆盖 `includeUsage`，缺省 `true`。
- **认证模式**：Anthropic 预设固定 `x-api-key`；自定义配置且协议为 `anthropic_messages` 时可选覆盖 `authMode`，缺省 `api_key`。
- **路径前缀**：`OpenAiChatConfig` 新增 `api_path_prefix: String`（默认 `"/v1"`），`stream` 与 `list_models` 分别请求 `{base_url}{api_path_prefix}/chat/completions` 与 `{base_url}{api_path_prefix}/models`。只有注册表能设置非默认前缀；自定义配置恒为 `/v1`，`baseUrl` 语义不变。

### 4. `providers.json` 中的 Profile 形状

```text
ProviderProfileConfig {            // camelCase, deny_unknown_fields
  id, name,
  preset: "anthropic" | "openai" | "deepseek" | "openrouter" | "moonshot" | "zhipu" | "dashscope" | "custom",
  custom?: CustomConnectionConfig, // 当且仅当 preset == "custom" 时存在
  maxOutputTokens?: number | null, // 仅解析后协议为 anthropic_messages 时可非空
  syncedModels, customModels, reasoningEfforts
}
CustomConnectionConfig {           // camelCase, deny_unknown_fields
  protocol, baseUrl,
  authMode?: "api_key" | "bearer", // 仅 anthropic_messages
  includeUsage?: boolean           // 仅 openai_chat_completions；缺省 true
}
```

- 删除 Profile 顶层的 `protocol`、`baseUrl`、`anthropic`、`openaiChat`。预设配置的协议与地址不落盘，每次由注册表解析，保证注册表是唯一真相源。
- 宿主内部新增 `ResolvedConnection { preset, protocol, base_url, api_path_prefix, auth_mode, system_role, include_usage, supports_model_listing }`，由 `ProviderProfileConfig::resolve()` 产出。`to_anthropic_config` / `to_openai_chat_config` / `to_openai_responses_config`、`send_message` 快照构建与 `sync_provider_models` 一律只读 `ResolvedConnection`。
- 校验：`preset != custom` 却带 `custom`、`preset == custom` 却缺 `custom`、`custom` 内出现与 `protocol` 不匹配的字段、非 Anthropic 协议的 `maxOutputTokens` 非空，保存时报 `INVALID_INPUT`，加载时视为一致性失败整文件回退默认。
- 默认 `providers.json`：单条 `{ id: "anthropic", name: "Anthropic", preset: "anthropic", customModels: ["claude-sonnet-4-5"] }`，激活该配置与模型。默认 ID 从 `anthropic-default` 改为 `anthropic`，避免默认配置继承旧 `provider-profile:anthropic-default` 钥匙串条目（旧条目可能属于指向中转地址的配置，继承后会把中转密钥发往 `api.anthropic.com`）。

### 5. IPC 与 DTO（19 项命令）

- `RuntimeStatusDto` 新增 `providerPresets: ProviderPresetDto[]`，按第 2 节表序；`maxSteps` 保留，来源改为 `settings.json`（第 1 节）。`ProviderPresetDto = { id, name, protocol, baseUrl, supportsModelListing, defaultModels }`（`id` 不含 `custom`）。
- `ProviderProfileDto = { id, name, preset, protocol, baseUrl, custom?, maxOutputTokens, syncedModels, customModels, reasoningEfforts, supportedReasoningEfforts, supportsModelListing, apiKeyConfigured }`。其中 `protocol`、`baseUrl`、`supportsModelListing` 是解析后的只读值，供列表摘要、`ModelSwitcher` 与同步按钮使用；`custom` 仅自定义配置下发。
- `SaveProviderProfileInput = { id, name, preset, custom?, maxOutputTokens?, syncedModels, customModels, apiKey?, clearApiKey?, activate?, preferredModel? }`。
- `SyncProviderModelsInput = { profileId?, preset, custom?, apiKey? }`，返回 `{ models }` 不变。删除原 `protocol` / `baseUrl` / `anthropic` 字段。`supportsModelListing == false` 的预设直接报 `INVALID_INPUT`，不发请求。
- 新增命令 `refresh_provider_models`（权限 `allow-refresh-provider-models`），入参 `RefreshProviderModelsInput = { profileId }`，返回 `RuntimeStatusDto`。语义：
  1. 校验 `profileId` 存在、解析后 `supportsModelListing == true`（否则 `INVALID_INPUT`）；钥匙串 `provider-profile:<id>` 为 `Ok(None)` 或纯空白时报 `MISSING_API_KEY`，`Err(_)` 报 `CREDENTIAL_ERROR`。
  2. **不持有** `providers_write_lock` 发起 `list_models`（单次整体超时沿用 30 s），只用已落盘配置的 `ResolvedConnection` 与钥匙串密钥。入参只有 `profileId`，前端无从传入地址。
  3. 拿到结果后加锁、重读快照：Profile 已删除，或其 `(preset, protocol, base_url, api_path_prefix)` 与第 1 步不一致时报 `INVALID_INPUT`（文案「连接配置在同步期间已变更，请重试」）且不写盘。
  4. 只替换该 Profile 的 `syncedModels`（`customModels` 不动），按 ADR-0014 收敛 `reasoningEfforts`；若它是激活配置且 `activeModel` 为空或已不在可用集合内，改为首个可用模型（可能仍为 `null`）；校验后原子写 `providers.json` 并返回状态。
- 保存后自动同步由前端编排，只在必要时触发（人类 2026-12-07 决定）：`save_provider_profile` 成功、返回的该 Profile `apiKeyConfigured && supportsModelListing`，且本次保存属于「新建配置」「新填或更换密钥」「自定义配置修改了 Base URL 或接口类型」之一时，调用一次 `refresh_provider_models`；只改名称或只改高级项不触发。失败只提示，不回滚保存。不把同步塞进 `save_provider_profile`：保存会被最长 30 s 的网络请求拖住，且失败语义会和保存失败混在一起。
- `capabilities/default.json` 由 18 项 `allow-*` 增至 19 项。

### 6. 密钥安全边界（不放宽）

- ADR-0013 第 2 节的 `sync_provider_models` 规则全部保留，比较对象从「请求的 `(protocol, baseUrl)`」改为「请求解析出的 `(preset, protocol, base_url, api_path_prefix)`」：未传 `apiKey` 时必须带已存在的 `profileId`，且请求解析结果与该 Profile 落盘解析结果完全一致，否则 `INVALID_INPUT`。
- 预设配置的地址只来自注册表：`SaveProviderProfileInput` / `SyncProviderModelsInput` 在 `preset != custom` 时禁止携带 `custom`（即禁止携带任何 `baseUrl`），违者 `INVALID_INPUT`，所以前端无法为预设配置伪造地址。`refresh_provider_models` 只收 `profileId`。
- **新建即清**：`save_provider_profile` 创建新 `id`（当前配置列表中不存在）且未传 `apiKey` 时，先对 `provider-profile:<id>` 执行幂等 `delete_secret`（`NoEntry` 视为成功）再落盘。旧 `connection.json` 被忽略后，旧钥匙串条目成为孤儿；前端生成的新 ID（如 `anthropic-1`）可能与旧 ID 重名，此规则防止新配置静默继承指向其他地址的旧密钥。删除失败报 `CREDENTIAL_ERROR` 且不改盘。
- 临时 `apiKey` 仍只放进单次调用的 `SingleSecretCredentialStore`，不写钥匙串、不落盘；`Debug` 输出 `[REDACTED]`。

## 备选方案与放弃原因

- **配置放进 SQLite**：会话库在首个正式版本前随 Schema 变更删库重建，配置会一起丢；存储插件要开始感知服务商与通用设置，违背插件只管会话与 Trace 的边界；配置也失去可直接查看与手工修复的 JSON 形态。
- **单文件仅改名（如 `config.json`）**：名字对了，但服务商配置与通用偏好仍共用一把写锁和一次整文件回退，服务商配置损坏会连带重置步数上限，以后的通用设置也继续挤在服务商文件里。
- **预设注册表放前端 TS 常量**：前后端各一份会漂移，且后端无法据此拒绝伪造地址。
- **预设落盘时仍写 `protocol` / `baseUrl`，加载时与注册表比对**：注册表变更（如通义域名迁移）会让旧文件整体回退或需要迁移逻辑；不落盘则注册表改一行即全部生效。
- **新增 `list_provider_presets` 命令**：多一项权限与一次前端加载时序，收益只是少传 7 行静态数据。
- **把模型同步并入 `save_provider_profile`**：保存被网络拖住，失败语义混杂；独立命令可复用为「刷新模型」。
- **前端保存后调用 `sync_provider_models` 再二次保存**：两次往返之间配置可能被改，且弹窗此时已卸载。
- **保留 `maxTokensParam` 推断与覆盖**：当前请求体从不带输出上限，选项对用户无效果，删掉；OpenAI Chat 支持输出上限时一并设计。
- **系统提示词角色固定 `system`**：OpenAI 官方文档没有保证 `system` 等价于 `developer`，对官方主机保守发 `developer`。
- **智谱走 Anthropic 兼容端点 `https://open.bigmodel.cn/api/anthropic`**：可复用现有 `/v1/messages` 拼接，但 [T-054](../../specs/T-054-anthropic-prompt-caching.md) 的顶层 `cache_control` 只按官方 Anthropic 端点验证过，第三方兼容层是否接受未知；OpenAI 兼容路径有完整官方文档。
- **为智谱 / 通义仍尝试 `GET /models`**：官方无文档，每次同步都可能失败；改用内置默认模型。

## 后果（好的和坏的）

- **好**：新建预设配置只需选服务商、确认名称、填密钥；协议细节集中在宿主一张表里，加一家服务商是一行注册表加一条单测；DeepSeek 等拒收 `developer` 角色的服务商不再因默认值报错；预设地址无法被前端伪造；服务商配置损坏不再连带重置步数上限，会话库删库重建不影响配置。
- **坏（旧配置，用户需重建）**：升级后不再读取 `connection.json`，`providers.json` 与 `settings.json` 都不存在，启动时分别回退默认：服务商只剩单条 Anthropic 预设默认配置，单轮最大步数回到「不设上限」。用户须在设置页重建全部连接配置并重新设置步数上限。旧 `connection.json` 留在 `app_config_dir` 中不被读取也不被删除，用户可手动删除。
- **坏（钥匙串）**：账户名规则 `provider-profile:<id>`、服务名 `DEFAULT_SERVICE_NAME` 不变。旧配置对应的钥匙串条目不会被自动删除，成为孤儿留在系统钥匙串里，用户可在系统钥匙串管理器手动清理；应用只会在新配置复用同一 `id` 时触碰它们，而「新建即清」规则会先删除再写入。默认配置 ID 改为 `anthropic`，不读取旧 `provider-profile:anthropic-default`。
- **坏（契约）**：`RuntimeStatusDto`、`ProviderProfileDto`、`SaveProviderProfileInput`、`SyncProviderModelsInput` 破坏性变更，须同步改 Rust DTO、`src/types/ipc-provider.ts`、黄金夹具 `src/test/fixtures/session-ipc-golden.json`、`e2e/tauri-mock.ts` 与相关测试；命令数 18 → 19；`ChatRuntime::with_components` 入参由文件路径改为目录，38 处测试注入随之修改。
- **坏（能力边界）**：自定义配置的 OpenAI Chat 路径前缀固定 `/v1`，路径不是 `/v1` 的兼容网关只能等注册表收录；智谱、通义的默认模型会过时，需要随官方更新改注册表；无国际站预设，国际站用户需用自定义配置；OpenAI Chat 仍不能设置最大输出 Token。

## 如何机械地守住这个决策

- `src-tauri/src/settings_config.rs` 与 `provider_config.rs` 单测：两个文件各自原子写后同目录只剩目标文件；损坏或旧形状回退默认；`settings.json` 越界 `maxSteps` 归 `null`；存在旧 `connection.json` 时不被读取、不被删除；默认 ID 为 `anthropic`；主机名推断（含 `api.openai.com.evil.example`）。
- `src-tauri/tests/providers_and_policy.rs`：`set_max_steps` 只改 `settings.json`、`save_provider_profile` 只改 `providers.json`；`ConfigPaths::in_dir` 推导三份路径；重启后 `RuntimeStatusDto.maxSteps` 来自 `settings.json`。
- `src-tauri/src/provider_presets.rs` 单测：7 个 `id` 唯一且顺序固定；每个 `base_url` 通过 `validate_base_url` 且归一化后不变；展示名通过 `validate_profile_name`；`default_models` 全部通过 `validate_model`；`supports_model_listing == false` 当且仅当 `default_models` 非空；非 OpenAI Chat 协议的 `api_path_prefix` 恒为 `/v1`；逐条断言第 2 节表格的解析结果。
- `crates/provider-openai-chat` 的本地 `TcpListener` mock 测试锁定 `api_path_prefix` 为空串、`/v1`、`/v4` 时 `stream` 与 `list_models` 实际请求路径。
- `src-tauri/tests/ipc_contract.rs`：Rust 侧 `ProviderPresetDto` 序列化结果与黄金夹具 `providerPresets` 逐字段相等；`e2e/tauri-mock.ts` 从同一夹具读取 `providerPresets`，不手写预设地址；含 `maxTokensParam` 或 `systemRole` 的入参被拒；19 项命令的 ACL 正负向测试与 `capabilities/default.json` 最小授权。
- `src-tauri/tests/providers_and_policy.rs`：预设携带 `custom` 被拒、未传密钥时解析结果不一致被拒、新建即清、`refresh_provider_models` 的成功写回、同步期间配置变更被拒且不写盘、`customModels` 不被覆盖。
- 前端：`src/features/settings/` 非测试源码不得出现服务商地址字面量（vitest 扫描断言），保证注册表单一真相源。

## 核实记录（2026-12-07 查阅）

- Anthropic 列模型 `GET /v1/models`（分页 `after_id` / `limit`）：https://platform.claude.com/docs/en/api/models/list
- OpenAI 列模型 `GET https://api.openai.com/v1/models`：https://developers.openai.com/api/reference/resources/models
- OpenAI Chat 角色原文（「With o1 models and newer, `developer` messages replace the previous `system` messages.」「With o1 models and newer, use `developer` messages for this purpose instead.」）：https://developers.openai.com/api/reference/resources/chat
- Azure 文档的「`system` 会被视作 `developer`」原文（限 `o4-mini`、`o3`、`o3-mini`、`o1`，非 OpenAI 官方）：https://learn.microsoft.com/en-us/azure/foundry/openai/how-to/reasoning
- DeepSeek：OpenAI 格式 base_url `https://api.deepseek.com`，Anthropic 格式 `https://api.deepseek.com/anthropic`：https://api-docs.deepseek.com/ ；列模型 `GET /models`：https://api-docs.deepseek.com/api/list-models ；Chat 角色与 `stream_options.include_usage`：https://api-docs.deepseek.com/api/create-chat-completion
- OpenRouter：`GET https://openrouter.ai/api/v1/models`（鉴权可选）：https://openrouter.ai/docs/api-reference/list-available-models ；Chat 端点 `https://openrouter.ai/api/v1/chat/completions` 与流式末块 usage：https://openrouter.ai/docs/api/reference/overview
- Moonshot（Kimi）：服务地址 `https://api.moonshot.cn`、角色、`stream_options.include_usage`：https://platform.kimi.com/docs/api/chat ；列模型 `GET /v1/models`：https://platform.kimi.com/docs/api/list-models
- 智谱：OpenAI 兼容 base_url `https://open.bigmodel.cn/api/paas/v4/`：https://docs.bigmodel.cn/cn/guide/develop/openai/introduction ；对话补全 `POST /paas/v4/chat/completions`、`stream_options.chunk_include_usage`、默认末块返回 usage：https://docs.bigmodel.cn/api-reference/模型-api/对话补全 ；文档索引无列模型接口：https://docs.bigmodel.cn/llms.txt ；模型编码 `glm-5.4`：https://docs.bigmodel.cn/cn/guide/models/glm-5.4.md
- 通义（DashScope）：北京通用域名 `https://dashscope.aliyuncs.com/compatible-mode/v1`「目前仍可继续使用」，建议迁移业务空间专属域名：https://help.aliyun.com/model-studio/base-url ；兼容模式文档仅列 `POST .../chat/completions`，支持 `stream_options.include_usage`：https://help.aliyun.com/zh/model-studio/compatibility-of-openai-with-dashscope ；模型列表接口为原生 `/api/v1/models`、结构 `output.models[].model`：https://help.aliyun.com/zh/model-studio/list-models ；模型编码 `qwen4-max` / `qwen3.7-plus` / `qwen3.8-flash`：https://help.aliyun.com/zh/model-studio/getting-started/models
- 未鉴权探测：`dashscope.aliyuncs.com/compatible-mode/v1/models`、`open.bigmodel.cn/api/paas/v4/models` 均返回 401；鉴权可能先于路由执行，不能据此判定路由存在。
