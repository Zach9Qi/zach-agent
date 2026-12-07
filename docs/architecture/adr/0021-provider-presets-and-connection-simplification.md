---
status: proposed
updated: 2026-12-07
---

# ADR-0021 服务商预设注册表、兼容选项收敛与保存后模型同步契约（部分取代 0013）

## 背景

设置页「模型与连接」的连接配置弹窗直接暴露协议层细节：协议类型、Base URL、Anthropic 认证模式、OpenAI Chat 的系统提示词角色 / 输出上限字段 / 流式用量统计、Responses 的只读「会话状态模式」行与独立的「钥匙串状态」行。普通用户只想填一个 API 密钥就能用。人类已于 2026-12-07 拍板：新建配置先选服务商预设，预设决定协议、Base URL 与兼容选项；兼容开关收敛且不做任何「失败后换参数自动重试」；保存后有密钥即自动同步一次模型。

现行契约见 [ADR-0013](0013-multi-profile-providers-and-persistent-policy.md) 第 2、4 节（`ProviderProfileConfig` / `ProviderProfileDto` / `SaveProviderProfileInput` / `SyncProviderModelsInput` 的形状、协议专属选项互斥挂载、18 项命令）与 [ADR-0014](0014-reasoning-effort-and-unbounded-steps.md) 决策 8（Anthropic `maxOutputTokens`）。本 ADR 改写这些形状，`sync_provider_models` 的密钥安全边界、钥匙串账户名规则与 `send_message` 单次快照规则保持不变。

代码现状里有三条事实直接影响决策：

1. 三个适配器都按 `{baseUrl}/v1/<资源>` 拼接端点（`crates/provider-openai-chat/src/lib.rs:173,242` 等），所以 `baseUrl` 语义是「不含 `/v1` 的根地址」。智谱的 OpenAI 兼容路径是 `/api/paas/v4/chat/completions`，DeepSeek 官方文档给的是 `https://api.deepseek.com/chat/completions`（不带 `/v1`），这两家无法用「根地址 + 固定 `/v1`」表达。
2. OpenAI Chat 路径当前**从不发送**输出上限字段：`src-tauri/src/runtime/turn_runner.rs:382-393` 只在 `anthropic_messages` 协议下设置 `TurnRequest.max_tokens`，`crates/provider-openai-chat/src/encode.rs:346-350` 在 `max_tokens == None` 时两个字段都不输出。`maxTokensParam` 选项目前对请求体零影响。
3. OpenAI Chat 流解码器在任意数据块出现 `usage` 时都会解析（`crates/provider-openai-chat/src/sse.rs:235-237`），不依赖请求里是否带 `stream_options.include_usage`。

## 决策

### 1. 预设注册表：唯一真相源在宿主 `src-tauri/src/provider_presets.rs`

- 新增模块 `src-tauri/src/provider_presets.rs`，以 `const` 静态表定义 7 个预设。放在宿主而不是协议 crate：预设要同时引用三个协议 crate 的配置类型与宿主的 `ProtocolKindDto`，宿主是唯一同时依赖它们的组合根；协议 crate 不应知道「DeepSeek」这类商业实体。
- 前端不再保存任何预设 Base URL 或协议默认值。注册表经 `RuntimeStatusDto.providerPresets` 下发（见第 4 节），不新增「列预设」命令：表只有 7 行，跟随每次状态返回的开销可以忽略，前端也无需额外加载时序。
- 注册表条目字段：`id`、`name`（展示名，也是新建配置的默认名称）、`protocol`、`base_url`（根地址，语义同自定义配置）、`api_path_prefix`（仅 OpenAI Chat 使用；其余协议恒为 `/v1`，由单测锁定）、`supports_model_listing`、`default_models`、以及 OpenAI Chat 兼容三项 `system_role` / `max_tokens_param` / `include_usage`、Anthropic 的 `auth_mode`。

首批预设（2026-12-07 核实，依据见文末「核实记录」）：

| `id` | 展示名 | 协议 | `base_url` | 路径前缀 | 列模型 | `system_role` | `max_tokens_param` | `include_usage` | 认证 | `default_models` |
|---|---|---|---|---|---|---|---|---|---|---|
| `anthropic` | Anthropic | `anthropic_messages` | `https://api.anthropic.com` | `/v1` | 支持（分页） | - | - | - | `x-api-key` | 空 |
| `openai` | OpenAI | `openai_responses` | `https://api.openai.com` | `/v1` | 支持 | - | - | - | Bearer | 空 |
| `deepseek` | DeepSeek | `openai_chat_completions` | `https://api.deepseek.com` | 空串 | 支持（`GET /models`） | `system` | `max_tokens` | `true` | Bearer | 空 |
| `openrouter` | OpenRouter | `openai_chat_completions` | `https://openrouter.ai/api` | `/v1` | 支持 | `system` | `max_tokens` | `false` | Bearer | 空 |
| `moonshot` | Moonshot（Kimi） | `openai_chat_completions` | `https://api.moonshot.cn` | `/v1` | 支持 | `system` | `max_completion_tokens` | `true` | Bearer | 空 |
| `zhipu` | 智谱 | `openai_chat_completions` | `https://open.bigmodel.cn/api/paas` | `/v4` | 不支持 | `system` | `max_tokens` | `false` | Bearer | `glm-5.4` |
| `dashscope` | 通义（DashScope） | `openai_chat_completions` | `https://dashscope.aliyuncs.com/compatible-mode` | `/v1` | 不支持 | `system` | `max_tokens` | `true` | Bearer | `qwen4-max`、`qwen3.7-plus`、`qwen3.8-flash` |

取值理由：

- DeepSeek 官方 Chat 文档列出的角色只有 `system` / `user` / `assistant` / `tool` / `latest_reminder`，不含 `developer`，所以全部兼容预设固定 `system`。
- OpenRouter 文档的请求体 schema 没有 `stream_options`，但写明「usage 在最后一个数据块恰好返回一次」；智谱对应字段名是 `stream_options.chunk_include_usage` 而非 `include_usage`，且默认在最后一块返回 `usage`。两家关掉 `include_usage` 不丢用量（解码器见背景第 3 条），也不发送对方未文档化的参数。
- 智谱与通义兼容模式的官方文档都没有列模型接口（通义的模型列表接口是 `/api/v1/models`，响应结构为 `output.models[].model`，与 OpenAI 形状不同），按「不支持」处理并给出内置默认模型。默认模型只是快照，用户可删，模型变动后改注册表一行即可。
- OpenRouter 公开目录 `GET https://openrouter.ai/api/v1/models` 2026-12-07 实测响应体 917,307 字节，低于 ADR-0013 的 `MAX_MODELS_BODY_BYTES`（2 MiB），不调整上限。

### 2. 兼容选项收敛（不做任何失败后自动换参数重试）

- **系统提示词角色**：删除该选项与 `OpenAiSystemRoleDto`。OpenAI 官方 Chat API 参考只写「o1 及更新模型用 `developer` 消息取代 `system`」，没有写「`system` 会被视作 `developer`」；后一说法只出现在 Microsoft Azure 推理模型文档里（限 `o4-mini`、`o3`、`o3-mini`、`o1`）。核实不成立，因此按人类预案改为推断：预设取注册表值（全部 `system`）；自定义配置在 `baseUrl` 主机名（小写比较）恰为 `api.openai.com` 时发 `developer`，其余发 `system`。不提供覆盖开关。
- **输出上限字段**：预设取注册表值；自定义配置可选覆盖 `maxTokensParam`，缺省时按同一主机名规则推断（`api.openai.com` 用 `max_completion_tokens`，其余用 `max_tokens`）。按背景第 2 条，该字段当前对请求体无影响；本 ADR 只保证一旦请求带上限，字段名按此规则选择。
- **流式用量统计**：预设取注册表值；自定义配置可选覆盖 `includeUsage`，缺省 `true`。
- **认证模式**：Anthropic 预设固定 `x-api-key`；自定义配置且协议为 `anthropic_messages` 时可选覆盖 `authMode`，缺省 `api_key`。
- **最大输出 Token**：从 `anthropic` 子对象上提为 Profile 顶层 `maxOutputTokens`，仅当解析后协议为 `anthropic_messages` 时允许非空（取值 `1..=1_000_000` 不变，ADR-0014 决策 8 的加载期越界归 `null` 规则保留）。
- **路径前缀**：`OpenAiChatConfig` 新增 `api_path_prefix: String`（默认 `"/v1"`），`stream` 与 `list_models` 分别请求 `{base_url}{api_path_prefix}/chat/completions` 与 `{base_url}{api_path_prefix}/models`。只有注册表能设置非默认前缀；自定义配置恒为 `/v1`，`baseUrl` 语义不变。

### 3. `connection.json` Schema（破坏性替换）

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
  authMode?: "api_key" | "bearer",                       // 仅 anthropic_messages
  maxTokensParam?: "max_completion_tokens" | "max_tokens", // 仅 openai_chat_completions；缺省 = 推断
  includeUsage?: boolean                                  // 仅 openai_chat_completions；缺省 true
}
```

- 删除 Profile 顶层的 `protocol`、`baseUrl`、`anthropic`、`openaiChat`。预设配置的协议与地址不落盘，每次由注册表解析，保证注册表是唯一真相源。
- 宿主内部新增 `ResolvedConnection { preset, protocol, base_url, api_path_prefix, auth_mode, system_role, max_tokens_param, include_usage, supports_model_listing }`，由 `ProviderProfileConfig::resolve()` 产出。`to_anthropic_config` / `to_openai_chat_config` / `to_openai_responses_config`、`send_message` 快照构建与 `sync_provider_models` 一律只读 `ResolvedConnection`。
- 校验：`preset != custom` 却带 `custom`、`preset == custom` 却缺 `custom`、`custom` 内出现与 `protocol` 不匹配的字段、非 Anthropic 协议的 `maxOutputTokens` 非空，保存时报 `INVALID_INPUT`，加载时视为一致性失败整文件回退默认。
- 默认配置：单条 `{ id: "anthropic", name: "Anthropic", preset: "anthropic", customModels: ["claude-sonnet-4-5"] }`，激活该配置与模型。默认 ID 从 `anthropic-default` 改为 `anthropic`，避免回退后的默认配置继承旧 `provider-profile:anthropic-default` 钥匙串条目（旧条目可能属于指向中转地址的配置，继承后会把中转密钥发往 `api.anthropic.com`）。

### 4. IPC 与 DTO（19 项命令）

- `RuntimeStatusDto` 新增 `providerPresets: ProviderPresetDto[]`，按第 1 节表序。`ProviderPresetDto = { id, name, protocol, baseUrl, supportsModelListing, defaultModels }`（`id` 不含 `custom`）。
- `ProviderProfileDto = { id, name, preset, protocol, baseUrl, custom?, maxOutputTokens, syncedModels, customModels, reasoningEfforts, supportedReasoningEfforts, supportsModelListing, apiKeyConfigured }`。其中 `protocol`、`baseUrl`、`supportsModelListing` 是解析后的只读值，供列表摘要、`ModelSwitcher` 与同步按钮使用；`custom` 仅自定义配置下发。
- `SaveProviderProfileInput = { id, name, preset, custom?, maxOutputTokens?, syncedModels, customModels, apiKey?, clearApiKey?, activate?, preferredModel? }`。
- `SyncProviderModelsInput = { profileId?, preset, custom?, apiKey? }`，返回 `{ models }` 不变。删除原 `protocol` / `baseUrl` / `anthropic` 字段。`supportsModelListing == false` 的预设直接报 `INVALID_INPUT`，不发请求。
- 新增命令 `refresh_provider_models`（权限 `allow-refresh-provider-models`），入参 `RefreshProviderModelsInput = { profileId }`，返回 `RuntimeStatusDto`。语义：
  1. 校验 `profileId` 存在、解析后 `supportsModelListing == true`（否则 `INVALID_INPUT`）；钥匙串 `provider-profile:<id>` 为 `Ok(None)` 或纯空白时报 `MISSING_API_KEY`，`Err(_)` 报 `CREDENTIAL_ERROR`。
  2. **不持有** `config_write_lock` 发起 `list_models`（单次整体超时沿用 30 s），只用已落盘配置的 `ResolvedConnection` 与钥匙串密钥。入参只有 `profileId`，前端无从传入地址。
  3. 拿到结果后加锁、重读快照：Profile 已删除，或其 `(preset, protocol, base_url, api_path_prefix)` 与第 1 步不一致时报 `INVALID_INPUT`（文案「连接配置在同步期间已变更，请重试」）且不写盘。
  4. 只替换该 Profile 的 `syncedModels`（`customModels` 不动），按 ADR-0014 收敛 `reasoningEfforts`；若它是激活配置且 `activeModel` 为空或已不在可用集合内，改为首个可用模型（可能仍为 `null`）；校验后原子落盘并返回状态。
- 保存后自动同步由前端编排：`save_provider_profile` 成功且返回的该 Profile `apiKeyConfigured && supportsModelListing` 时调用一次 `refresh_provider_models`；失败只提示不回滚保存。不把同步塞进 `save_provider_profile`：保存会被最长 30 s 的网络请求拖住，且失败语义会和保存失败混在一起。
- `capabilities/default.json` 由 18 项 `allow-*` 增至 19 项。

### 5. 密钥安全边界（不放宽）

- ADR-0013 第 2 节的 `sync_provider_models` 规则全部保留，比较对象从「请求的 `(protocol, baseUrl)`」改为「请求解析出的 `(preset, protocol, base_url, api_path_prefix)`」：未传 `apiKey` 时必须带已存在的 `profileId`，且请求解析结果与该 Profile 落盘解析结果完全一致，否则 `INVALID_INPUT`。
- 预设配置的地址只来自注册表：`SaveProviderProfileInput` / `SyncProviderModelsInput` 在 `preset != custom` 时禁止携带 `custom`（即禁止携带任何 `baseUrl`），违者 `INVALID_INPUT`，所以前端无法为预设配置伪造地址。`refresh_provider_models` 只收 `profileId`。
- **新建即清**：`save_provider_profile` 创建新 `id`（当前配置列表中不存在）且未传 `apiKey` 时，先对 `provider-profile:<id>` 执行幂等 `delete_secret`（`NoEntry` 视为成功）再落盘。旧 `connection.json` 被丢弃后，旧钥匙串条目成为孤儿；前端生成的新 ID（如 `anthropic-1`）可能与旧 ID 重名，此规则防止新配置静默继承指向其他地址的旧密钥。删除失败报 `CREDENTIAL_ERROR` 且不改盘。
- 临时 `apiKey` 仍只放进单次调用的 `SingleSecretCredentialStore`，不写钥匙串、不落盘；`Debug` 输出 `[REDACTED]`。

## 备选方案与放弃原因

- **预设注册表放前端 TS 常量**：前后端各一份会漂移，且后端无法据此拒绝伪造地址。
- **预设落盘时仍写 `protocol` / `baseUrl`，加载时与注册表比对**：注册表变更（如通义域名迁移）会让旧文件整体回退或需要迁移逻辑；不落盘则注册表改一行即全部生效。
- **新增 `list_provider_presets` 命令**：多一项权限与一次前端加载时序，收益只是少传 7 行静态数据。
- **把模型同步并入 `save_provider_profile`**：保存被网络拖住，失败语义混杂；独立命令可复用为「刷新模型」。
- **让前端在保存后调用 `sync_provider_models` 再二次保存**：两次往返之间配置可能被改，二次保存需要整份草稿，且弹窗此时已卸载。
- **系统提示词角色固定 `system`**：OpenAI 官方文档没有保证 `system` 等价于 `developer`，对官方主机保守发 `developer`。
- **智谱走 Anthropic 兼容端点 `https://open.bigmodel.cn/api/anthropic`**：可复用现有 `/v1/messages` 拼接，但 [T-054](../../specs/T-054-anthropic-prompt-caching.md) 的顶层 `cache_control` 只按官方 Anthropic 端点验证过，第三方兼容层是否接受未知；OpenAI 兼容路径有完整官方文档。
- **为智谱 / 通义仍尝试 `GET /models`**：官方无文档，每次保存都可能弹出同步失败提示；改用内置默认模型。

## 后果（好的和坏的）

- **好**：新建预设配置只需填密钥；协议细节集中在宿主一张表里，加一家服务商是一行注册表加一条单测；DeepSeek 等拒收 `developer` 角色的服务商不再因默认值报错；预设地址无法被前端伪造。
- **坏（旧配置）**：旧 `connection.json` 含顶层 `protocol` / `baseUrl` 且缺 `preset`，`deny_unknown_fields` 下解析失败，整文件回退为单条 Anthropic 预设默认配置，用户须在设置页重建全部连接配置，首次保存时覆写旧文件。
- **坏（钥匙串）**：账户名规则 `provider-profile:<id>`、服务名 `DEFAULT_SERVICE_NAME` 不变。旧配置对应的钥匙串条目不会被自动删除，成为孤儿留在系统钥匙串里，用户可在系统钥匙串管理器手动清理；应用只会在新配置复用同一 `id` 时触碰它们，而「新建即清」规则会先删除再写入。默认配置 ID 改为 `anthropic`，不读取旧 `provider-profile:anthropic-default`。
- **坏（契约）**：`RuntimeStatusDto`、`ProviderProfileDto`、`SaveProviderProfileInput`、`SyncProviderModelsInput` 破坏性变更，须同步改 Rust DTO、`src/types/ipc-provider.ts`、黄金夹具 `src/test/fixtures/session-ipc-golden.json`、`e2e/tauri-mock.ts` 与相关测试；命令数 18 → 19。
- **坏（能力边界）**：自定义配置的 OpenAI Chat 路径前缀固定 `/v1`，路径不是 `/v1` 的兼容网关只能等注册表收录；智谱、通义的默认模型会过时，需要随官方更新改注册表；Moonshot 与通义只收录中国大陆地域地址，国际站用户需用自定义配置。
- **坏（无效选项）**：在 OpenAI Chat 路径开始发送输出上限之前，`maxTokensParam` 覆盖对请求体无影响（背景第 2 条）。

## 如何机械地守住这个决策

- `src-tauri/src/provider_presets.rs` 单测：7 个 `id` 唯一且顺序固定；每个 `base_url` 通过 `validate_base_url` 且归一化后不变；展示名通过 `validate_profile_name`；`default_models` 全部通过 `validate_model`；`supports_model_listing == false` 当且仅当 `default_models` 非空；非 OpenAI Chat 协议的 `api_path_prefix` 恒为 `/v1`；逐条断言第 1 节表格的解析结果。
- `crates/provider-openai-chat` 的本地 `TcpListener` mock 测试锁定 `api_path_prefix` 为空串、`/v1`、`/v4` 时 `stream` 与 `list_models` 实际请求路径。
- `src-tauri/tests/ipc_contract.rs`：Rust 侧 `ProviderPresetDto` 序列化结果与黄金夹具 `providerPresets` 逐字段相等；`e2e/tauri-mock.ts` 从同一夹具读取 `providerPresets`，不手写预设地址；19 项命令的 ACL 正负向测试与 `capabilities/default.json` 最小授权。
- `src-tauri/tests/providers_and_policy.rs`：预设携带 `custom` 被拒、未传密钥时解析结果不一致被拒、新建即清、`refresh_provider_models` 的成功写回、同步期间配置变更被拒且不写盘、`customModels` 不被覆盖。
- `src-tauri/src/config.rs` 单测：旧形状 JSON 回退默认、默认 ID 为 `anthropic`、主机名推断规则（`api.openai.com` / `API.OpenAI.com` / `api.openai.com.evil.example` / 其他主机）。
- 前端：`src/features/settings/` 非测试源码不得出现服务商地址字面量（vitest 扫描断言），保证注册表单一真相源。

## 核实记录（2026-12-07 查阅）

- Anthropic 列模型 `GET /v1/models`（分页 `after_id` / `limit`）：https://platform.claude.com/docs/en/api/models/list
- OpenAI 列模型 `GET https://api.openai.com/v1/models`：https://developers.openai.com/api/reference/resources/models
- OpenAI Chat 角色与输出上限原文（「With o1 models and newer, `developer` messages replace the previous `system` messages.」「With o1 models and newer, use `developer` messages for this purpose instead.」；`max_tokens`「now deprecated in favor of `max_completion_tokens`」）：https://developers.openai.com/api/reference/resources/chat
- Azure 文档的「`system` 会被视作 `developer`」原文（限 `o4-mini`、`o3`、`o3-mini`、`o1`，非 OpenAI 官方）：https://learn.microsoft.com/en-us/azure/foundry/openai/how-to/reasoning
- DeepSeek：OpenAI 格式 base_url `https://api.deepseek.com`，Anthropic 格式 `https://api.deepseek.com/anthropic`：https://api-docs.deepseek.com/ ；列模型 `GET /models`：https://api-docs.deepseek.com/api/list-models ；Chat 角色、`stream_options.include_usage`、`max_tokens`：https://api-docs.deepseek.com/api/create-chat-completion
- OpenRouter：`GET https://openrouter.ai/api/v1/models`（鉴权可选）：https://openrouter.ai/docs/api-reference/list-available-models ；Chat 端点 `https://openrouter.ai/api/v1/chat/completions`、`max_tokens`、流式末块 usage：https://openrouter.ai/docs/api/reference/overview
- Moonshot（Kimi）：服务地址 `https://api.moonshot.cn`、角色、`stream_options.include_usage`、`max_completion_tokens`（`max_tokens` 已弃用）：https://platform.kimi.com/docs/api/chat ；列模型 `GET /v1/models`：https://platform.kimi.com/docs/api/list-models
- 智谱：OpenAI 兼容 base_url `https://open.bigmodel.cn/api/paas/v4/`：https://docs.bigmodel.cn/cn/guide/develop/openai/introduction ；对话补全 `POST /paas/v4/chat/completions`、`stream_options.chunk_include_usage`、`max_tokens`、默认末块返回 usage：https://docs.bigmodel.cn/api-reference/模型-api/对话补全 ；文档索引无列模型接口：https://docs.bigmodel.cn/llms.txt ；模型编码 `glm-5.4`：https://docs.bigmodel.cn/cn/guide/models/glm-5.4.md
- 通义（DashScope）：北京通用域名 `https://dashscope.aliyuncs.com/compatible-mode/v1`「目前仍可继续使用」，建议迁移业务空间专属域名：https://help.aliyun.com/model-studio/base-url ；兼容模式文档仅列 `POST .../chat/completions`，支持 `stream_options.include_usage` 与 `max_tokens`：https://help.aliyun.com/zh/model-studio/compatibility-of-openai-with-dashscope ；模型列表接口为原生 `/api/v1/models`、结构 `output.models[].model`：https://help.aliyun.com/zh/model-studio/list-models ；模型编码 `qwen4-max` / `qwen3.7-plus` / `qwen3.8-flash`：https://help.aliyun.com/zh/model-studio/getting-started/models
- 未鉴权探测：`dashscope.aliyuncs.com/compatible-mode/v1/models`、`open.bigmodel.cn/api/paas/v4/models` 均返回 401；鉴权可能先于路由执行，401 不能证明路由存在，故不据此判定「支持列模型」。
