---
status: todo
updated: 2026-12-03
task: T-024
---

# T-024 设置页 UI、三协议多配置切换、模型同步与持久化安全策略

## 目标
用户在设置页与对话输入舱中可管理任意多个三协议连接配置、通过 `/v1/models` 同步并自定义可用模型列表、一键切换全局激活模型，并持久化配置内置工具默认动作、自定义审批规则与敏感路径禁用黑名单。

## 范围
- **做**：
  - **三协议 `/v1/models` 拉取（`crates/provider-anthropic/`、`provider-openai-chat/`、`provider-openai-responses/`）**：
    - 各自实现固有 `list_models(&self, cancel: CancelToken) -> Result<Vec<String>, CoreError>`，发送 `GET {base_url}/v1/models`（`Accept: application/json`），复用认证头、退避重试、全链路取消与密钥脱敏。
    - Anthropic 支持 `?limit=100` 与 percent-encoded 游标 `after_id` 分页（上限 `20` 页，维护已见游标 `HashSet` 检测空页/空游标/任意重复游标如 `A -> B -> A` 立即停翻）；三协议成功响应体上限 `2 MiB`（`Content-Length` 前检 + `bytes_stream()` 有界读取防 OOM），非 2xx 错误响应体亦升级为 `bytes_stream()` 有界读取（上限 `4096` 字节）；单页 `15s` 超时与整次 `30s` 总超时；每条模型 ID 先 `trim()` 再过滤空串、控制字符及 `> 128` 字符并保序去重（与宿主 `validate_model` 口径一致）。
  - **多 Profile 连接配置、钥匙串隔离与三协议运行时路由（`src-tauri/`）**：
    - 引入 `provider-openai-chat` 与 `provider-openai-responses` workspace 依赖；破坏性替换旧 `connection.json`、`RuntimeStatusDto` 与 `save_connection_config`（不迁移旧格式与旧 `"anthropic"` 钥匙串键，旧文件解析或一致性校验失败回退默认 `anthropic-default` / `claude-sonnet-4-5` 并于首次保存覆写）。
    - 实现 Profile 校验与状态机不变量（`id`: `1..=64` ASCII `[a-zA-Z0-9_-]` 唯一、`name`: `1..=80` 非控制字符、`baseUrl`、协议专属参数与 `protocol` 严格互斥且省略同协议选项取默认值、`syncedModels` 与 `customModels` 分离保存互不覆盖；`save_provider_profile` 按 `preferredModel -> 原 activeModel -> 首个可用模型 -> None` 收敛激活态；`set_active_model` 校验模型属于目标 Profile；`delete_provider_profile` 先校验 `profileId` 存在再删 `provider-profile:<id>` 钥匙串并顺延激活项）；`send_message` 单次读取配置快照同步前置校验 `activeProfileId`/`activeModel`（缺失报 `INVALID_INPUT`）与对应密钥（缺失报 `MISSING_API_KEY`），再用同一快照启动三协议之一运行，进行中旧 run 保持启动快照不变。
    - 实现 `sync_provider_models` 安全边界：传 `Some(apiKey)` 时须 `trim()` 非空且无控制字符（否则 `INVALID_INPUT`），并用内存 `SingleSecretCredentialStore` 即用即丢；传 `None` 时必须传已存在 `profileId`、请求 `(protocol, 归一化 baseUrl)` 与已存配置一致且缺失钥匙串密钥时报 `MISSING_API_KEY`。
  - **持久化安全策略（`src-tauri/`）**：
    - 在 `app_config_dir/policy.json` 原子落盘 `PersistentPolicyConfig`（解析不匹配回退默认），为 `ChatRuntime::with_components` 按 `config_path` 同目录推导 `policy.json` 并提供 `with_policy_path` 供测试隔离。
    - 在 `src-tauri/src/approval.rs` 构建 `PolicyConfig` 时显式设 `inspect_default_command_keys = false`，且 `SessionApprovalStore::matches_for_platform` 仅在 `call.tool_name == "terminal_exec"` 时匹配终端豁免分支，杜绝文件工具携带多余 `"command"` 字段绕过审批。
    - 5 个内置工具工作区内默认动作（`file_read`/`file_list` 默认 `allow`，`file_write`/`file_edit`/`terminal_exec` 默认 `ask`）：`allow` 生成放行规则（文件工具 `InsideWorkspace`，`terminal_exec` `Any` 配合越界 `cwd` 升 `Ask(High)`）；`ask` **不生成规则**以保持 `T-023` 流内“始终允许”生效；`deny` 生成 `Any -> Deny`。
    - 支持自定义 `allow / ask / deny` 规则增删改与防绕过校验（`id` 唯一且禁 `default-`/`baseline-` 前缀、`ask` 必填 `riskLevel`、三项可选匹配条件至少一项 `Some(...)` 且非空无控制字符/`\0`，其中 `toolName` 禁任何空白而 `pathPattern`/`commandPattern` 允许内部普通空格 `' '`；`allow` 强制要求 `toolName` 为 5 个内置受控工具之一且禁 `outside_workspace`；含 `commandPattern` 强制要求 `toolName == "terminal_exec"`）；支持 `deniedPathPatterns`（默认 9 条 `DEFAULT_DENIED_PATH_PATTERNS`）增删及恢复默认并同步注入 `FsSandboxConfig`/`TerminalConfig`/`PolicyConfig`；高危命令基线恒强制为 `true`（输入 DTO 拒收）；保存策略成功立即调用 `SessionApprovalStore::clear_all()`。
  - **IPC 契约与权限同步（`src-tauri/` 与 `src/`）**：
    - 同步 `commands.rs`、`lib.rs`、`build.rs`、`capabilities/default.json`（仅 16 命令与 `dialog:allow-open`）、`tests/config_contract.rs`、`tests/ipc_contract.rs`、`src/types/chat.ts`、`src/services/chat.ts`、`src/test/fixtures/session-ipc-golden.json`、`src/test/ipc-golden-contract.test.ts` 与 `e2e/tauri-mock.ts`。
  - **前端设置页与输入舱模型切换（`src/` 与 `e2e/`）**：
    - 升级 `src/features/settings/SettingsView.tsx`（可按需拆分子组件于 `src/features/settings/`）：遵守 [patterns.md](../design/patterns.md) 第 7 节与 [tokens.md](../design/tokens.md)，复用 `SettingsGroup`/`SettingsRow`，单列分组管理“外观 / 连接配置（列表 + 单编辑表单 + 同步/自定义模型 + 关键字筛选限高滚动）/ 安全策略（5 工具默认权限 + 自定义规则 + 禁用路径 + 只读高危基线说明）/ 关于”；禁止卡片套卡片与 `localStorage` 存密钥。
    - 新增 `src/features/chat/ModelSwitcher.tsx` 并接入 `ChatWorkspace.tsx` 输入舱左下角：弹出 `shadow-popover` 按 Profile 分组切换全局激活 `(profileId, model)`，底部“管理连接与模型...”直达设置页；更新 `ChatEmptyState` 覆盖无配置、无选中模型与未配置密钥三态且不硬编码 `Anthropic`。更新前端单测与 Playwright E2E。
- **不做**：
  - 不修改 `crates/agent-core/` 或 SQLite Schema v3；不写旧单配置/旧钥匙串迁移或兼容别名；不做按会话独立覆盖模型设置与上下文预算裁剪（`T-025`）。

## 行为规格
- 给定三个协议 mock server 响应合法 `/v1/models`（含首尾空白与超长 129 字符模型项、Anthropic `has_more` 分页与 `A -> B -> A` 循环游标/超 20 页保护、超过 `2 MiB` 恶意成功体、超过 `4096 B` 非 2xx 错误体并含密钥回显、慢响应超时与取消），当调用各自 `list_models`，那么正确返回经 `trim()` 且 `<= 128` 字符的去重列表（全部可直接通过宿主 `validate_model` 与保存校验）、分页循环与超大响应安全终止、错误消息无密钥明文且取消不发起多余网络请求。
- 给定同时配置多个连接（如 2 个 Anthropic、1 个 OpenAI Chat、1 个 OpenAI Responses），当保存配置（含编辑激活配置移除当前模型时的自动收敛）、设置激活模型（拒绝不属于该配置的模型）、同步模型（传合法临时 `apiKey`、传空串 `apiKey` 拒登 `INVALID_INPUT`、对已存有密钥配置不传 `apiKey` 同步、对未存密钥配置报 `MISSING_API_KEY`、改写 `baseUrl` 后不传 `apiKey` 拒登）与删除配置（先检存在性再删钥匙串并顺延激活项），那么各自使用独立 `provider-profile:<id>` 钥匙串互不串用、重同步保留全部 `customModels`、无激活配置或无激活模型调用 `send_message` 在建会话前即返回 `INVALID_INPUT`。
- 给定正在流式运行 Profile A 的会话与另一个新消息，当在运行中途切换激活为 Profile B（如 `openai_chat_completions`），那么旧运行继续使用启动期快照完成，后续新 `send_message` 按单次快照的新协议、新模型及协议专属参数发起请求，跨协议推理块由适配器安全降级。
- 给定通过设置页把 `file_write` 默认动作设为 `allow`、把 `terminal_exec` 保留 `ask`、把 `file_edit` 设为 `deny`、新增显式 `Ask(Medium)` 规则与合法含空格命令/路径模式（如 `"git status*"`、`"My Docs/**"`）及新增禁用路径 `**/*.secret` 并保存，当启动绑定工作区的会话执行工具，那么工作区内 `file_write` 自动放行、工作区外 `file_write` 仍弹高风险审批、`file_edit` 直接拒绝、`terminal_exec` 仍可通过流内审批卡“始终允许”放行安全命令、命中显式 `Ask` 规则不被“始终允许”覆盖、命中 `**/*.secret` 被 `tool-fs` 与引擎双层拦截；修改并保存策略后既有会话内存“始终允许”记录立即清空；向默认 `ask` 的 `file_write` 注入多余 `"command": "git status"` 或向默认 `ask` 的 `terminal_exec` 传命中工作区内 `pathPattern` 的 `cwd` 均不得改判 `Allow`；尝试以 IPC 禁用高危基线或提交全空 matcher / 非内置单工具 `Allow` / 越界 `Allow` / 非 `terminal_exec` 配 `commandPattern` 均返回 `INVALID_INPUT`。
- 给定在对话工作台点击输入舱左下角模型按钮并切换 `(profileId, model)`，或在浏览器预览态打开设置页与模型切换器，那么桌面态浮层正确分组选中并更新后续请求目标且底部按钮可直达设置页，无配置/无模型/无密钥空态提示准确，浏览器预览态禁用持久化与同步并给出明确提示且零未捕获错误。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 三协议 crate `list_models`（`trim()` + `<= 128` 字符归一化、Anthropic 多页 `HashSet` 防循环、2 MiB 成功体与 4096 B 错误体流式上限、超时、取消与脱敏）单测与 mock server 集成测试通过 | `cargo test -p provider-anthropic && cargo test -p provider-openai-chat && cargo test -p provider-openai-responses` |
| A2 | `src-tauri` 16 命令最小 ACL、黄金 DTO 与 `deny_unknown_fields`、`list_models -> save_provider_profile` 跨层归一化契约、三协议多配置单次快照路由与激活态收敛、草稿同步安全边界、`policy.json` 五工具语义/含空格模式校验/跨工具 `Allow` 防绕过属性矩阵（`file_write` 注入 `command` 与 `terminal_exec` 工作区内 `cwd` 均不放行）/高危锁定与缓存清理测试通过 | `cargo test -p zach-agent` |
| A3 | 全工作区 Rust 门禁、前端单测（`SettingsView`、`ModelSwitcher`、`ChatWorkspace`、`App`、黄金 DTO）、lint、类型检查、无样板构建、Playwright E2E 与机械检查通过 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && bun run lint && bun run typecheck && bun run test && bun run build && ! grep -rl "data-design-specimen" dist && bun run test:e2e && python harness/bin/hx.py check slop && python harness/bin/hx.py check tests && python harness/bin/hx.py check docs` |
| A4 | 内置浏览器亮/暗双模式截图核验设置页（外观、连接配置列表与编辑态、模型同步/筛选态、安全策略各分组）与输入舱 `ModelSwitcher` 浮层，逐条核对 [anti-patterns.md](../design/anti-patterns.md) 第 2 节；样式只用 [tokens.md](../design/tokens.md) 语义类，`design-guard` 零未豁免报错 | 1. 无运行时浏览器预览：起 `bun run dev` 核验不可保存/不可切换/不可同步提示；2. 亮/暗双模式各态：运行挂载 `e2e/tauri-mock.ts` 的 Playwright 截图并核对 |

## 设计要点
- 完整跨模块契约、16 项 IPC 命令与 DTO 定义见 [ADR-0013](../architecture/adr/0013-multi-profile-providers-and-persistent-policy.md)，验收通过后将 ADR-0013 状态升为 `accepted`。
- 涉及安全策略持久化、多钥匙串凭据隔离与 IPC 权限扩充（`risk: high`），门禁全绿后须调用 `reviewer` 静态审查与 `evaluator` 双模式视觉验收。
- **测试防净减约束（`hx check tests`）**：升级既有 `save_connection_config` 与单配置测试用例时，以不少于原有断言数的新契约断言替换并扩充（`tests/config_contract.rs`、`tests/ipc_contract.rs`、`tests/chat_bridge.rs`、`tests/approval_workspace.rs`、`src/services/chat.test.ts`、`src/features/settings/SettingsView.test.tsx`、`src/app/App.test.tsx`），不净减既有会话与审批断言。
- **Diff 规模提示**：T-024 涵盖 Rust 三协议/宿主配置策略改造与前端多组件重构，实施时按前后端内聚模块拆分文件（如独立 `src-tauri/src/policy_config.rs`、`src/features/settings/` 子面板与 `src/features/chat/ModelSwitcher.tsx`），必要时在实现分支按清晰模块序提交，保持单文件职责单一、可评审。

## 待澄清
无。
