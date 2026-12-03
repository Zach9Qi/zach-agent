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
    - Anthropic 支持 `?limit=100` 与 percent-encoded 游标 `after_id` 分页（上限 `20` 页，检测空页/无游标/重复游标防死循环）；三协议均限制响应体上限 `2 MiB`（`Content-Length` 前检 + `bytes_stream()` 有界读取防 OOM）、单页请求 `15s` 超时与整次 `30s` 总超时，过滤空白/控制字符并保序去重。
  - **多 Profile 连接配置、钥匙串隔离与三协议运行时路由（`src-tauri/`）**：
    - 引入 `provider-openai-chat` 与 `provider-openai-responses` workspace 依赖；破坏性替换旧 `connection.json`、`RuntimeStatusDto` 与 `save_connection_config`（不迁移旧格式与旧 `"anthropic"` 钥匙串键，旧文件解析失败回退默认 `anthropic-default` / `claude-sonnet-4-5` 并于首次保存覆写）。
    - 实现 Profile 校验（`id`: `1..=64` ASCII `[a-zA-Z0-9_-]` 唯一、`name`: `1..=80` 非控制字符、`baseUrl`、协议互斥专属参数 `anthropic.authMode` / `openaiChat.{systemRole,maxTokensParam,includeUsage}`、`syncedModels` 与 `customModels` 分离保存互不覆盖）、钥匙串 `provider-profile:<id>` 隔离与删配置清钥匙串、运行期按 `(activeProfileId, activeModel)` 快照构建三协议之一执行，进行中旧 run 保持启动快照不变。
    - 实现 `sync_provider_models` 安全边界：传临时 `apiKey` 时用内存 `SingleSecretCredentialStore` 即用即丢；未传时必须传已存在 `profileId` 且 `(protocol, baseUrl)` 与已存配置一致。
  - **持久化安全策略（`src-tauri/`）**：
    - 在 `app_config_dir/policy.json` 原子落盘 `PersistentPolicyConfig`（解析不匹配回退默认），为 `ChatRuntime::with_components` 按 `config_path` 同目录推导 `policy.json` 并提供 `with_policy_path` 供测试隔离。
    - 5 个内置工具工作区内默认动作（`file_read`/`file_list` 默认 `allow`，`file_write`/`file_edit`/`terminal_exec` 默认 `ask`）：`allow` 生成放行规则（文件工具 `InsideWorkspace`，`terminal_exec` `Any` 配合越界 `cwd` 升 `Ask(High)`）；`ask` **不生成规则**以保持 `T-023` 流内“始终允许”生效；`deny` 生成 `Any -> Deny`。
    - 支持自定义 `allow / ask / deny` 规则增删改与严格校验（`id` 唯一且禁 `default-`/`baseline-` 前缀、`ask` 必填 `riskLevel`、禁全空 matcher、禁 `allow` 配 `outside_workspace`、禁纯文件工具配 `commandPattern`）；支持 `deniedPathPatterns`（默认 9 条 `DEFAULT_DENIED_PATH_PATTERNS`）增删及恢复默认并同步注入 `FsSandboxConfig`/`TerminalConfig`/`PolicyConfig`；高危命令基线恒强制为 `true`（输入 DTO 拒收）；保存策略成功立即调用 `SessionApprovalStore::clear_all()`。
  - **IPC 契约与权限同步（`src-tauri/` 与 `src/`）**：
    - 同步 `commands.rs`、`lib.rs`、`build.rs`、`capabilities/default.json`（仅 16 命令与 `dialog:allow-open`）、`tests/config_contract.rs`、`tests/ipc_contract.rs`、`src/types/chat.ts`、`src/services/chat.ts`、`src/test/fixtures/session-ipc-golden.json`、`src/test/ipc-golden-contract.test.ts` 与 `e2e/tauri-mock.ts`。
  - **前端设置页与输入舱模型切换（`src/` 与 `e2e/`）**：
    - 升级 `src/features/settings/SettingsView.tsx`（可按需拆分子组件于 `src/features/settings/`）：遵守 [patterns.md](../design/patterns.md) 第 7 节与 [tokens.md](../design/tokens.md)，复用 `SettingsGroup`/`SettingsRow`，单列分组管理“外观 / 连接配置（列表 + 单编辑表单 + 同步/自定义模型 + 关键字筛选限高滚动）/ 安全策略（5 工具默认权限 + 自定义规则 + 禁用路径 + 只读高危基线说明）/ 关于”；禁止卡片套卡片与 `localStorage` 存密钥。
    - 新增 `src/features/chat/ModelSwitcher.tsx` 并接入 `ChatWorkspace.tsx` 输入舱左下角：弹出 `shadow-popover` 按 Profile 分组切换全局激活 `(profileId, model)`，底部“管理连接与模型...”直达设置页；更新 `ChatEmptyState` 不硬编码 `Anthropic`。更新前端单测与 Playwright E2E。
- **不做**：
  - 不修改 `crates/agent-core/` 或 SQLite Schema v3；不写旧单配置/旧钥匙串迁移或兼容别名；不做按会话独立覆盖模型设置与上下文预算裁剪（`T-025`）。

## 行为规格
- 给定三个协议 mock server 响应合法 `/v1/models`（含 Anthropic `has_more` 分页与游标卡死/超 20 页保护、超过 `2 MiB` 恶意响应体、HTTP 401 含密钥回显、慢响应超时与取消），当调用各自 `list_models`，那么正确返回去重模型列表、分页死循环与超大响应安全终止、错误消息无密钥明文且取消不发起多余网络请求。
- 给定同时配置多个连接（如 2 个 Anthropic、1 个 OpenAI Chat、1 个 OpenAI Responses），当保存配置、同步模型（先带临时 `apiKey` 测试未保存草稿，再对已存配置不传 `apiKey` 同步，再试图在改写 `baseUrl` 后不传 `apiKey` 同步）与删除配置，那么各自使用独立 `provider-profile:<id>` 钥匙串互不串用、重同步保留全部 `customModels`、改 `baseUrl` 未传新密钥被拒绝防止窃取、删除配置同步清理对应钥匙串。
- 给定正在流式运行 Profile A 的会话与另一个新消息，当在运行中途切换激活为 Profile B（如 `openai_chat_completions`），那么旧运行继续使用启动期快照完成，后续新 `send_message` 按新协议、新模型及协议专属参数发起请求，跨协议推理块由适配器安全降级。
- 给定通过设置页把 `file_write` 默认动作设为 `allow`、把 `terminal_exec` 保留 `ask`、把 `file_edit` 设为 `deny`、新增显式 `Ask(Medium)` 规则与新增禁用路径 `**/*.secret` 并保存，当启动绑定工作区的会话执行工具，那么工作区内 `file_write` 自动放行、工作区外 `file_write` 仍弹高风险审批、`file_edit` 直接拒绝、`terminal_exec` 仍可通过流内审批卡“始终允许”放行安全命令、命中显式 `Ask` 规则不被“始终允许”覆盖、命中 `**/*.secret` 被 `tool-fs` 与引擎双层拦截；修改并保存策略后既有会话内存“始终允许”记录立即清空；尝试以 IPC 禁用高危基线或提交全空 matcher / `allow + outside_workspace` / 文件工具配 `commandPattern` 均返回 `INVALID_INPUT`。
- 给定在对话工作台点击输入舱左下角模型按钮并切换 `(profileId, model)`，或在浏览器预览态打开设置页与模型切换器，那么桌面态浮层正确分组选中并更新后续请求目标且底部按钮可直达设置页，浏览器预览态禁用持久化与同步并给出明确提示且零未捕获错误。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 三协议 crate `list_models`（正常/分页防死循环/2 MiB 上限/超时/取消/脱敏）单测与 mock server 集成测试通过 | `cargo test -p provider-anthropic && cargo test -p provider-openai-chat && cargo test -p provider-openai-responses` |
| A2 | `src-tauri` 16 命令最小 ACL、黄金 DTO 与 `deny_unknown_fields`、三协议多配置隔离路由、草稿同步安全边界、`policy.json` 五工具语义/自定义规则校验/高危锁定与缓存清理测试通过 | `cargo test -p zach-agent` |
| A3 | 全工作区 Rust 门禁、前端单测（`SettingsView`、`ModelSwitcher`、`ChatWorkspace`、`App`、黄金 DTO）、lint、类型检查、无样板构建、Playwright E2E 与机械检查通过 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && bun run lint && bun run typecheck && bun run test && bun run build && ! grep -rl "data-design-specimen" dist && bun run test:e2e && python harness/bin/hx.py check slop && python harness/bin/hx.py check tests && python harness/bin/hx.py check docs` |
| A4 | 内置浏览器亮/暗双模式截图核验设置页（外观、连接配置列表与编辑态、模型同步/筛选态、安全策略各分组）与输入舱 `ModelSwitcher` 浮层，逐条核对 [anti-patterns.md](../design/anti-patterns.md) 第 2 节；样式只用 [tokens.md](../design/tokens.md) 语义类，`design-guard` 零未豁免报错 | 1. 无运行时浏览器预览：起 `bun run dev` 核验不可保存/不可切换/不可同步提示；2. 亮/暗双模式各态：运行挂载 `e2e/tauri-mock.ts` 的 Playwright 截图并核对 |

## 设计要点
- 完整跨模块契约、16 项 IPC 命令与 DTO 定义见 [ADR-0013](../architecture/adr/0013-multi-profile-providers-and-persistent-policy.md)，验收通过后将 ADR-0013 状态升为 `accepted`。
- 涉及安全策略持久化、多钥匙串凭据隔离与 IPC 权限扩充（`risk: high`），门禁全绿后须调用 `reviewer` 静态审查与 `evaluator` 双模式视觉验收。
- **测试防净减约束（`hx check tests`）**：升级既有 `save_connection_config` 与单配置测试用例时，以不少于原有断言数的新契约断言替换并扩充（`tests/config_contract.rs`、`tests/ipc_contract.rs`、`tests/chat_bridge.rs`、`tests/approval_workspace.rs`、`src/services/chat.test.ts`、`src/features/settings/SettingsView.test.tsx`、`src/app/App.test.tsx`），不净减既有会话与审批断言。
- **Diff 规模提示**：T-024 涵盖 Rust 三协议/宿主配置策略改造与前端多组件重构，实施时按前后端内聚模块拆分文件（如独立 `src-tauri/src/policy_config.rs`、`src/features/settings/` 子面板与 `src/features/chat/ModelSwitcher.tsx`），必要时在实现分支按清晰模块序提交，保持单文件职责单一、可评审。

## 待澄清
无。
