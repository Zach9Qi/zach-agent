---
status: accepted
updated: 2026-12-03
---

# ADR-0013 多配置三协议连接、模型同步与持久化安全策略契约

> 部分取代（[ADR-0021](0021-config-file-split-and-provider-presets.md)）：第 2 节的 `connection.json` 文件（拆为 `providers.json` 与 `settings.json`，不再读取旧文件）、协议专属选项挂载、Profile 形状与默认配置；第 3 节 `policy.json` 由 `connection.json` 路径推导（改由 `app_config_dir` 推导）；第 4 节的 `ProviderProfileDto` / `RuntimeStatusDto` / `SaveProviderProfileInput` / `SyncProviderModelsInput` 形状与命令数（18 → 19）。`sync_provider_models` 密钥安全边界、钥匙串账户名 `provider-profile:<id>`、`send_message` 前置阶段单次快照、`policy.json` 形状与第 1 节不变。

## 背景

[M1 执行计划](../../exec-plans/active/M1-desktop-assistant.md) 已完成内核循环（`T-009`）、三协议流式适配（`T-010`/`T-014`/`T-015`）、SQLite 存储（`T-016`～`T-019`、`T-021`/`T-026`）、审批引擎与内置沙箱闭环（`T-020`、`T-022`、`T-023`、`T-027`）。[T-024](../../specs/T-024-settings-multi-profile-and-policy.md) 需将单配置 Anthropic 连接与硬编码默认策略演进为：三协议任意多连接配置（Profile）与独立钥匙串隔离、`/v1/models` 模型同步与自定义模型并存、对话输入舱模型快速切换，以及跨重启 `policy.json` 持久化安全策略配置。本决策演进 [ADR-0009](0009-approval-policy-and-workspace-boundary.md)、[ADR-0010](0010-tauri-ipc-streaming-and-window-shell.md) 与 [ADR-0012](0012-builtin-tools-session-workspace-and-in-stream-approval.md)，不修改 `crates/agent-core/` 与 SQLite Schema v3。

## 决策

### 1. 三协议 `/v1/models` 模型同步契约（不改动 `agent-core`）

- **固有异步方法（不扩展 `ModelProvider` trait）**：三个协议 crate 各自在适配器结构体实现固有方法，直接复用各自的认证头组装、`CredentialStore` 读取、退避重试、`CancelToken` 全链路取消与密钥脱敏逻辑：
  - `provider_anthropic::AnthropicProvider::list_models(&self, cancel: CancelToken) -> Result<Vec<String>, CoreError>`
  - `provider_openai_chat::OpenAiChatProvider::list_models(&self, cancel: CancelToken) -> Result<Vec<String>, CoreError>`
  - `provider_openai_responses::OpenAiResponsesProvider::list_models(&self, cancel: CancelToken) -> Result<Vec<String>, CoreError>`
- **端点与请求头**：统一调用 `GET {base_url}/v1/models`（沿用 `trim_end_matches('/')`）。三 crate 的 `build_headers` 抽出 `accept_mime: &'static str` 参数：`stream` 传 `"text/event-stream"`，`list_models` 传 `"application/json"`；认证头标记 `set_sensitive(true)` 并在构头后立即释放 `SecretString`；Anthropic 保留 `anthropic-version: 2023-06-01` 与 `AuthMode::{ApiKey, Bearer}`，OpenAI 两协议固定 `Authorization: Bearer <secret>`。
- **分页、字节上限与防挂死**：
  - Anthropic 按 `?limit=100` 及经 RFC 3986 percent-encoding 编码的游标 `after_id` 翻页（不依赖未开启的 `reqwest` `query` 特性），上限 `MAX_MODELS_PAGES = 20` 页；维护已见游标集合（`HashSet<String>`），当 `has_more == true` 但 `data` 为空、`last_id` 缺失/纯空白或游标已在已见集合中出现（拦截多页循环如 `A -> B -> A`）时立即停翻。OpenAI 两协议读取单页 `data[].id`。响应结构体兼容未知字段。
  - 单页成功响应体上限 `MAX_MODELS_BODY_BYTES = 2 * 1024 * 1024`（`2 MiB`）：先检 `Content-Length` 超限即拒，再通过 `bytes_stream()` 累计字节读取（禁止无上限 `.bytes().await` 引发 OOM）；非 2xx 错误响应体同样升级为基于 `bytes_stream()` 的有界读取（上限 `MAX_ERROR_BODY_BYTES = 4096`，禁止无界 `.bytes().await`）。
  - 单页 HTTP 请求显式设置 `timeout(Duration::from_secs(15))`，单次 `list_models` 整体超时 `30s`；建连前取消保证零凭据访问与零请求，退避等待与读取响应流均以 `tokio::select!` 监听 `CancelToken`。
- **结果归一化与脱敏（与保存校验统一口径）**：三协议 `list_models` 对每条模型 ID 先执行 `trim()`，再过滤空串、含控制字符或超过 `MAX_MODEL_ID_CHARS = 128` 字符的条目，按首次出现顺序保序去重返回 `Vec<String>`（保证任意 `list_models` 输出项必然通过宿主 `validate_model` 与 `save_provider_profile` 校验）；HTTP/传输/解析/超限错误全链路通过 `active_secret` 精确擦除与正则/模式脱敏映射为 `CoreError::Provider`，不在错误消息中回显完整响应体或密钥片段。

### 2. 多 Profile 模型、钥匙串隔离与 `connection.json` 破坏性升级

- **协议枚举与配置选项**：`ProtocolKindDto` 按 `#[serde(rename_all = "snake_case")]` 定义为 `anthropic_messages`、`openai_chat_completions`、`openai_responses`，与 `agent_core::ProtocolKind` 逐项互转。协议专属选项按当前 `protocol` 互斥挂载（禁止在同一结构体上联用 `#[serde(flatten)]` 与 `#[serde(deny_unknown_fields)]`）：
  - `anthropic_messages`：`anthropic?: { authMode: "api_key" | "bearer", maxOutputTokens?: number | null }`（省略时取默认 `api_key`、`maxOutputTokens = null`，后者取值 `1..=1_000_000`，由 [ADR-0014](0014-reasoning-effort-and-unbounded-steps.md) 新增；传入 `openaiChat` 报 `INVALID_INPUT`）；
  - `openai_chat_completions`：`openaiChat?: { systemRole: "developer" | "system", maxTokensParam: "max_completion_tokens" | "max_tokens", includeUsage: bool }`（省略时取默认 `developer` / `max_completion_tokens` / `true`，传入 `anthropic` 报 `INVALID_INPUT`）；
  - `openai_responses`：无额外字段，传入 `anthropic` 或 `openaiChat` 均报 `INVALID_INPUT`；始终保持无状态 `store: None`（`store: false`）与 `previous_response_id: None`，保证跨配置切换历史安全兼容（ADR-0007）。
- **钥匙串账户名、ID 校验与删除顺序**：
  - 账户名固定为 `provider-profile:<id>`（`profile_credential_key(id)`），服务名沿用 `DEFAULT_SERVICE_NAME`。
  - `id` 校验：`1..=64` 字节且仅允许 ASCII 字母、数字、`-`、`_`，配置列表内唯一；`name` 校验：`trim()` 后非空、`1..=80` Unicode 标量值且无控制字符；`baseUrl` 复用 `validate_base_url`。
  - `delete_provider_profile` 先校验 `profileId` 存在于当前配置列表中（不存在直接返回 `INVALID_INPUT`，不触碰钥匙串），再调用 `delete_secret` 清理钥匙串（失败报 `CREDENTIAL_ERROR` 且不改盘），最后更新 `connection.json`；若删除的是当前激活 Profile，优先顺延至剩余首个含可用模型的 Profile 及其首个模型，否则保留剩余首条且 `activeModel = null`，若无剩余配置则 `activeProfileId = null`、`activeModel = null`。
- **模型列表来源分离与状态机不变量**：
  - 每个 Profile 分离存储 `syncedModels: string[]` 与 `customModels: string[]`（每项 `trim()` 后非空、无控制字符、`<= 128` 字符并保序去重）。重新同步仅更新 `syncedModels`，严禁覆盖或删除 `customModels`。可用模型集合定义为 `syncedModels ∪ customModels`，顺延首个可用模型的确定顺序为：先取 `syncedModels` 首个，空则取 `customModels` 首个。
  - `ConnectionStoreConfig` 跨字段一致性不变量（落盘前校验与 `load_connection_config_or_default` 加载校验完全一致，违者加载时回退默认）：`profiles` 中 `id` 严格唯一、各 Profile 协议选项与 `protocol` 严格匹配；`activeProfileId == None` 时 `activeModel` 必为 `None`；`activeProfileId == Some(id)` 时 `id` 必存在于 `profiles` 且 `activeModel` 若为 `Some(m)` 必属于该 Profile 的 `syncedModels ∪ customModels`。
  - `save_provider_profile` 状态收敛：若传入非空 `preferredModel`，须校验其属于本次配置的 `syncedModels ∪ customModels`（否则报 `INVALID_INPUT`）；当 `activate == Some(true)`、原 `activeProfileId == None` 或本次编辑目标即为当前 `activeProfileId` 时，按优先级 `preferredModel` → 原 `activeModel`（仅编辑同一 Profile 且该模型仍在可用集合内）→ 本配置首个可用模型 → `None` 重新计算 `(activeProfileId, activeModel)`。
  - `set_active_model` 校验 `profileId` 存在且归一化后的 `model` 属于该 Profile 的 `syncedModels ∪ customModels`（否则报 `INVALID_INPUT`）。
- **破坏性替换与 `send_message` 单次快照前置校验**：
  - 首个正式版本前不做旧格式迁移或兼容层。`connection.json` 改为 `ConnectionStoreConfig { activeProfileId, activeModel, maxSteps, profiles }`（`deny_unknown_fields`；`maxSteps` 与各 Profile 的 `reasoningEfforts` 随 [ADR-0014](0014-reasoning-effort-and-unbounded-steps.md) 以 `#[serde(default)]` 扩展，加载时仅丢弃无效 `reasoningEfforts` 条目并将越界 `maxSteps`/`maxOutputTokens` 归 `null` 而不整文件回退）；旧单配置 `connection.json` 解析或一致性校验失败时回退默认 `anthropic-default`（模型 `claude-sonnet-4-5` 置于 `customModels`）并在首次保存时覆写；不再读取旧 `"anthropic"` 钥匙串键。
  - `send_message` 同步前置阶段**仅读取一次** `ConnectionStoreConfig` 快照：① 校验 `activeProfileId` 与 `activeModel` 均非空且可索引到有效 Profile（否则先于建会话返回 `INVALID_INPUT`）；② 基于同一快照的 `provider-profile:<activeProfileId>` 校验钥匙串（`Ok(None)` 立即拒登 `MISSING_API_KEY`，`Err(_)` 立即拒登 `CREDENTIAL_ERROR`，均不建会话、不占锁）；③ 复用该同一快照构建对应协议的 `Arc<dyn ModelProvider>`、`activeModel`、对应模型 `reasoningEfforts` 档位、`maxSteps` 及 Anthropic `maxOutputTokens` 启动后台运行，彻底消除并发切换配置导致的密钥与模型错配。进行中的运行维持启动期快照不变。
- **模型同步密钥安全边界**：`sync_provider_models` 校验 `protocol` 与专属选项互斥（非当前协议选项报 `INVALID_INPUT`）、`baseUrl` 合法；若传入 `Some(apiKey)`，校验 `trim()` 非空且无控制字符（空串/纯空白/含控制字符一律报 `INVALID_INPUT`，严禁静默回退读钥匙串），并在内存构造仅本次调用存活的 `SingleSecretCredentialStore`（`Debug` 输出 `[REDACTED]`）即用即丢，绝不写入钥匙串或磁盘；若未传 `apiKey`（`None`），必须传已存在 `profileId`、请求的 `(protocol, 归一化 baseUrl)` 与该 Profile 已落盘值一致（防止未保存的陌生 URL 劫持已存密钥），且前置核验 `get_secret(provider-profile:<id>)` 为 `Ok(None)` 时直接返回 `MISSING_API_KEY`（`Err(_)` 返回 `CREDENTIAL_ERROR`）。

### 3. 持久化安全策略（`policy.json`）与 `SessionApprovalHook` 协作契约

- **落盘与测试隔离**：持久化至 `app_config_dir/policy.json`（与 `connection.json` 共用同目录临时文件写 + `sync_all` + `rename` 原子替换；解析不匹配时回退默认）。`ChatRuntime::with_components` 由 `config_path` 推导同目录 `policy.json`，并保留 `with_policy_path` 供测试隔离。
- **关闭默认命令键推断与终端工具名复检（防跨工具绕过）**：
  - `src-tauri/src/approval.rs` 构建 `PolicyConfig` 时显式设置 `inspect_default_command_keys = false`（`terminal_exec` 已由 `command_tools` 显式注册，禁止 `file_write` 等文件工具携带多余 `"command"` 字段触发命令评估分支）；
  - `SessionApprovalStore::matches_for_platform` 仅当 `call.tool_name == "terminal_exec"` 时才匹配终端会话豁免分支，严禁非终端工具误用终端豁免。
- **5 个内置工具默认动作（`BuiltinToolDefaultsDto`）**：`fileRead` / `fileList` 默认 `allow`，`fileWrite` / `fileEdit` / `terminalExec` 默认 `ask`（可选 `allow | ask | deny`）：
  - 设为 **`allow`**：文件工具生成 `InsideWorkspace -> Allow` 规则；`terminal_exec` 生成 `WorkspaceBoundary::Any -> Allow` 规则（因省略 `cwd` 时 `observed_boundary` 为 `None`，而显式越界 `cwd` 已由 `summarize_path_checks` 注入 `Ask(High)` 击穿 `Allow`）。
  - 设为 **`ask`**：**不生成任何 `PolicyRule`**，交由引擎默认回退 `RequireApproval(Medium)`，从而保持 `T-023` 流内审批卡“始终允许”会话内存放行机制有效。
  - 设为 **`deny`**：生成 `WorkspaceBoundary::Any -> Deny` 明确拒绝规则（工作区内、省略参数及越界均一律直拒）。
- **自定义规则（`CustomPolicyRuleDto` -> `PolicyRule`）与防绕过校验**：支持增删改；规则合并与 `deny > ask > allow` 优先级遵循 ADR-0009，显式自定义 `Ask` 规则按 ADR-0012 禁止被会话“始终允许”覆盖。宿主强制校验：
  1. `id`：`1..=64` ASCII `[a-zA-Z0-9_:-]`，配置内唯一，禁用 `default-` 与 `baseline-` 宿主保留前缀；`reason` 经 `trim()` 非空、`<= 200` 字符且无控制字符。
  2. `effect == ask` 时 `riskLevel` 必填（`low | medium | high`）；`allow` / `deny` 禁止传入非空 `riskLevel`。
  3. **可选匹配条件空白与控制字符规则**：`toolName`、`pathPattern`、`commandPattern` 三者至少一项为 `Some(...)`；任一传入 `Some(s)` 时须先 `trim()` 非空（拒绝 `""` 与纯空白）且不含 `\0` 或任何控制字符（含 `\n`/`\r`/`\t`）；其中 `toolName` 禁止任何空白字符，而 `pathPattern` 与 `commandPattern` **允许内部普通空格 `' '`**（如 `"git status*"`、`"My Docs/**"`）。
  4. **防跨工具 `Allow` 绕过与越界放行**：
     - 凡 `effect == allow` 的规则，**强制要求 `toolName` 精确等于 5 个受控内置工具名之一**（`file_read` / `file_write` / `file_edit` / `file_list` / `terminal_exec`），禁止省略 `toolName` 或使用通配符（避免 `pathPattern` 意外放行 `terminal_exec` 或 `commandPattern` 越权）；`Deny` 与 `Ask` 仍允许省略 `toolName` 或使用通配符。
     - 凡 `effect == allow` 的规则，禁止 `workspaceBoundary == outside_workspace`。
  5. **命令模式绑定终端工具**：凡配置 `commandPattern`（`Some(...)`）的规则，**强制要求 `toolName == Some("terminal_exec")`**（不再仅黑名单 4 个文件工具，防止通配或未知工具名混用 `commandPattern`）。
- **禁用路径黑名单与强制高危基线**：`deniedPathPatterns` 默认初始化为 9 条 `DEFAULT_DENIED_PATH_PATTERNS`，支持增删与恢复默认（`SecurityPolicyDto` 下发只读 `defaultDeniedPathPatterns` 作为唯一真相源），校验非空白、无 `\0`/控制字符并去重后同步注入 `FsSandboxConfig`、`TerminalConfig` 与 `PolicyConfig`。`enable_high_risk_command_baseline` 恒为 `true`：`SaveSecurityPolicyInput` 不包含该字段且启用 `deny_unknown_fields`，任何试图关闭高危命令基线的请求在反序列化期直接拒绝。
- **策略变更生效与临时豁免清理**：每次绑定工作区的 `send_message` 运行前构建不可变策略快照，进行中运行不受影响；每次成功执行 `save_security_policy` 后立即调用 `SessionApprovalStore::clear_all()` 清理全部会话内存“始终允许”授权，避免策略收紧后旧内存豁免残留。

### 4. 新版 IPC 命令、DTO 与最小授权（18 项命令，含 ADR-0014 扩展）

全部应用命令统一置于 `src-tauri/src/commands.rs`，输入结构体统一 `#[serde(rename_all = "camelCase", deny_unknown_fields)]`。破坏性移除 `save_connection_config`，扩展并锁定以下 18 项命令（`T-024` 引入 16 项，[ADR-0014](0014-reasoning-effort-and-unbounded-steps.md) 新增 `set_model_reasoning_effort` 与 `set_max_steps`；`capabilities/default.json` 仅包含 `"windows": ["main"]`、5 项窗口权限、`"dialog:allow-open"` 与下表 18 项 `allow-*` 权限）：

| 命令 | 权限标识 | Rust 形参与前端 `invoke` 键名 | 返回值 |
|---|---|---|---|
| `app_info` | `allow-app-info` | `()`；`invoke("app_info")` | `AppInfo` |
| `get_runtime_status` | `allow-get-runtime-status` | `()`；`invoke("get_runtime_status")` | `RuntimeStatusDto` |
| `save_provider_profile` | `allow-save-provider-profile` | `(input: SaveProviderProfileInput)`；`invoke("save_provider_profile", { input })` | `Result<RuntimeStatusDto, IpcError>` |
| `delete_provider_profile` | `allow-delete-provider-profile` | `(input: DeleteProviderProfileInput)`；`invoke("delete_provider_profile", { input })` | `Result<RuntimeStatusDto, IpcError>` |
| `set_active_model` | `allow-set-active-model` | `(input: SetActiveModelInput)`；`invoke("set_active_model", { input })` | `Result<RuntimeStatusDto, IpcError>` |
| `set_model_reasoning_effort` | `allow-set-model-reasoning-effort` | `(input: SetModelReasoningEffortInput)`；`invoke("set_model_reasoning_effort", { input })` | `Result<RuntimeStatusDto, IpcError>` |
| `set_max_steps` | `allow-set-max-steps` | `(input: SetMaxStepsInput)`；`invoke("set_max_steps", { input })` | `Result<RuntimeStatusDto, IpcError>` |
| `sync_provider_models` | `allow-sync-provider-models` | `(input: SyncProviderModelsInput)`；`invoke("sync_provider_models", { input })` | `Result<SyncProviderModelsResult, IpcError>` |
| `get_security_policy` | `allow-get-security-policy` | `()`；`invoke("get_security_policy")` | `Result<SecurityPolicyDto, IpcError>` |
| `save_security_policy` | `allow-save-security-policy` | `(input: SaveSecurityPolicyInput)`；`invoke("save_security_policy", { input })` | `Result<SecurityPolicyDto, IpcError>` |
| `send_message` | `allow-send-message` | `(input: SendMessageInput, on_event)`；`invoke("send_message", { input, onEvent })` | `Result<StartRunAck, IpcError>` |
| `cancel_run` | `allow-cancel-run` | `(input: CancelRunInput)`；`invoke("cancel_run", { input })` | `Result<CancelRunAck, IpcError>` |
| `list_sessions` | `allow-list-sessions` | `()`；`invoke("list_sessions")` | `Result<Vec<SessionSummaryDto>, IpcError>` |
| `get_session_detail` | `allow-get-session-detail` | `(input: SessionIdInput)`；`invoke("get_session_detail", { input })` | `Result<SessionDetailDto, IpcError>` |
| `rename_session` | `allow-rename-session` | `(input: RenameSessionInput)`；`invoke("rename_session", { input })` | `Result<SessionSummaryDto, IpcError>` |
| `delete_session` | `allow-delete-session` | `(input: SessionIdInput)`；`invoke("delete_session", { input })` | `Result<DeleteSessionAck, IpcError>` |
| `set_session_workspace` | `allow-set-session-workspace` | `(input: SetSessionWorkspaceInput)`；`invoke("set_session_workspace", { input })` | `Result<SessionSummaryDto, IpcError>` |
| `resolve_approval` | `allow-resolve-approval` | `(input: ResolveApprovalInput)`；`invoke("resolve_approval", { input })` | `Result<ResolveApprovalAck, IpcError>` |

- **核心 DTO 形状（均 `camelCase`）**：
  - `RuntimeStatusDto`：`{ platform, activeProfileId: string | null, activeModel: string | null, maxSteps: number | null, profiles: ProviderProfileDto[] }`，其中 `ProviderProfileDto` 为 `{ id, name, protocol, baseUrl, anthropic?, openaiChat?, syncedModels, customModels, reasoningEfforts, supportedReasoningEfforts, apiKeyConfigured }`（绝不含明文密钥）。
  - `SaveProviderProfileInput`：`{ id, name, protocol, baseUrl, anthropic?, openaiChat?, syncedModels, customModels, apiKey?, clearApiKey?, activate?, preferredModel? }`；`DeleteProviderProfileInput`：`{ profileId }`；`SetActiveModelInput`：`{ profileId, model }`；`SetModelReasoningEffortInput`：`{ profileId, model, effort: ReasoningEffortDto | null }`；`SetMaxStepsInput`：`{ maxSteps: number | null }`；`SyncProviderModelsInput`：`{ profileId?, protocol, baseUrl, anthropic?, apiKey? }` -> `{ models: string[] }`。
  - `SecurityPolicyDto`：`{ builtinDefaults, customRules, deniedPathPatterns, defaultDeniedPathPatterns, enableHighRiskCommandBaseline: true }`；`SaveSecurityPolicyInput`：`{ builtinDefaults, customRules, deniedPathPatterns }`。

### 5. 前端视图、输入舱模型切换器与视觉边界

- **`SettingsView`（`src/features/settings/`）**：遵守 [patterns.md](../../design/patterns.md) 第 7 节，作为脱离对话侧栏的独立全页双栏设置视图（左栏返回图标 + 搜索框 + `通用` / `模型与连接` / `安全与权限` / `关于` 四分类 Tab，右栏 `max-w-[640px]` 单列分组内容，演进自 `T-028`），全站下拉框统一复用自定义 `Select` 原语、全程复用 `SettingsGroup` / `SettingsRow`（不传 `className`）；支持跨分类实时搜索并保持切 Tab/搜索期草稿不丢失；“通用”页含外观与“单轮最大步数”配置，Anthropic 连接配置含可选“最大输出 Token”（[ADR-0014](0014-reasoning-effort-and-unbounded-steps.md)）；同一时刻至多展开 1 个 Profile 编辑器或 1 条自定义规则编辑器，禁止卡片套卡片、禁止彩色胶囊状态标、禁止向 `localStorage` 写入除主题偏好外的任何凭据或配置。模型列表支持关键字筛选与限高可滚动容器，应对上百条远端模型返回；浏览器预览态禁用持久化与同步写操作并明确提示。
- **`ModelSwitcher`（`src/features/chat/ModelSwitcher.tsx`）**：升级 `ChatWorkspace` 左下角模型触发器，触发按钮显示当前模型名（若已设推理强度则显示“模型名 · 档位”），点击弹出 `shadow-popover` 浮层按 Profile 分组展示可用模型（标出未配置密钥的纯文字状态），一键调用 `set_active_model` 切换（切后对下一轮 `send_message` 生效）；每条模型行支持展开行内单选组（`role="radiogroup"`，选项取“默认”加后端派生的 `supportedReasoningEfforts`，内联渲染不用 portal `Select`）单独调用 `set_model_reasoning_effort` 而不切换激活模型，底部固定“管理连接与模型...”直达设置页；支持外部点击与捕获阶段 `Escape` 关闭。`ChatEmptyState` 动态覆盖无连接配置、无选中模型与未配置密钥三态，不再硬编码 `Anthropic`。

## 备选方案与放弃原因

- **在 `agent_core::ModelProvider` trait 中新增 `list_models`**：会导致微内核 SPI 变更并迫使所有测试 mock provider 同步改造；在三协议 crate 各自实现固有方法，保持 `crates/agent-core/` 零改动。
- **保留旧 `connection.json` 与 `save_connection_config` 兼容迁移层**：违背发布前不做兼容原则并引入双份 DTO 与死代码；直接破坏性替换，旧文件解析不匹配时回退默认配置。
- **整表提交全量连接配置列表**：会导致跨表单并发写覆写，并迫使全量配置在未编辑的 Profile 上重复核对密钥边界；采用按单条 `profileId` 的独立 CRUD 与独立 `set_active_model` 命令消除覆盖风险并最小化密钥传输。
- **将内置工具设为 `ask` 时显式生成 `PolicyEffect::Ask` 规则**：会触发 ADR-0012 “禁止覆盖显式 `Ask`”逻辑而使流内审批卡的“始终允许”按钮全部失效；不生成规则以依赖引擎默认 `RequireApproval(Medium)` 语义自然保持两层职责正交。

## 后果（好的和坏的）

- **好**：不改 `crates/agent-core/` 与 SQLite Schema v3 即完成三协议切换与持久化策略；单条密钥按 `provider-profile:<id>` 隔离且同步草稿不泄露已有密钥至陌生 URL；策略变更原子落盘并立即作废旧内存豁免。
- **坏**：破坏性替换 `RuntimeStatusDto` 与 `save_connection_config`，须同步更新前后端契约测试、黄金夹具与 `e2e/tauri-mock.ts`；旧版单配置 `connection.json` 与旧 `"anthropic"` 钥匙串条目需在设置页重新配置保存。

## 如何机械地守住这个决策

- `crates/provider-anthropic/`、`provider-openai-chat/`、`provider-openai-responses/`：本地 `TcpListener` mock 测试锁定 `Accept: application/json`、Anthropic 分页上限与 `HashSet` 多页循环游标检测、成功体 `2 MiB` 与错误体 `4096 B` 基于 `bytes_stream()` 的有界读取、`trim()` + `<= 128` 字符归一化、超时与建连前/读流取消及 HTTP/传输错误密钥脱敏。
- `src-tauri/tests/config_contract.rs` 与 `ipc_contract.rs` + `src/test/ipc-golden-contract.test.ts`：锁定 18 命令（含 [ADR-0014](0014-reasoning-effort-and-unbounded-steps.md) 新增 2 项）、`capabilities/default.json` 最小授权、全部输入 DTO `deny_unknown_fields`、`SecretString` `Debug` 脱敏、任意经 `list_models` 归一化输出的模型集合均可通过 `validate_model` 与 `save_provider_profile` 校验的跨层契约测试，以及扩展后的双端黄金夹具对齐。
- `src-tauri/tests/` 集成测试：覆盖三协议 `send_message` 单次快照路由与跨协议安全续聊、无激活配置/无激活模型前置 `INVALID_INPUT`、多 Profile 钥匙串隔离与删前存在性校验、`save_provider_profile`/`set_active_model` 激活态收敛、未保存草稿临时 `apiKey`（含空串拒登 `INVALID_INPUT`、无密钥报 `MISSING_API_KEY`）同步与禁跨变更 URL 复用旧密钥、运行中旧 run 快照隔离、`policy.json` 5 工具默认动作与 `SessionApprovalHook` 协作、属性矩阵防跨工具绕过测试（向 `file_write`/`file_edit` 注入多余 `command` 字段及向默认 `ask` 的 `terminal_exec` 传命中 `pathPattern` 的工作区内 `cwd` 均不得改判 `Allow`）、允许含内部空格的 `commandPattern`/`pathPattern` 与拦截空 matcher / 越界 `Allow` / 非终端 `commandPattern` / 非内置单工具 `Allow`、高危命令基线不可关闭及改策略清空 `SessionApprovalStore`。
- 前端单测、`design-guard`、E2E 与亮/暗双模式截图锁住 `SettingsView`、`ModelSwitcher`、`localStorage` 零密钥与视觉去 AI 味红线；[T-024](../../specs/T-024-settings-multi-profile-and-policy.md) 验收通过后将本 ADR 状态改为 `accepted`。
