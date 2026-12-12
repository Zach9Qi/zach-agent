---
status: accepted
updated: 2026-12-12
---

# ADR-0029 无头运行时子 crate 拆分、前端领域状态机下沉与 `ts-rs` 契约代码生成

演进 [ADR-0003](0003-layering-enforcement.md)、[ADR-0010](0010-tauri-ipc-streaming-and-window-shell.md)、[ADR-0024](0024-headless-agent-runtime-and-turn-outcomes.md)、[ADR-0026](0026-three-column-workbench-and-pty-terminal.md)、[ADR-0027](0027-model-catalog-and-provider-overrides.md) 与 [ADR-0028](0028-approval-mode-guardrails-and-trust-redesign.md)。本决策在 [approval-redesign.md](../../exec-plans/completed/approval-redesign.md)（`T-108`～`T-110`）合并落地后分两波实施，不改变任何既有运行期功能与安全不变量。

## 背景

在完成 `ADR-0024`～`ADR-0028` 与质量专项治理后，全仓仍遗留三类跨层结构债：

1. **`crates/agent-runtime` 职责过载**：该 crate 累计 45+ 生产文件 / 12,000+ 行，同时承载纯 IPC DTO（2,338 行）、静态配置文件读写与内嵌模型目录/预设/计费（2,970 行）、真 PTY 终端编排（`pty_ops.rs` 594 行）与对话运行态编排；修改单个 DTO 或目录常量即触发整包与上层重编。
2. **前端 `src/app/hooks/` 承接了全部领域状态机**：经实测，`eslint.config.js:222-241` 已允许 `features -> services` 与同 feature 子目录互引，但缺少禁止 `app` 直接调用业务 `services` 的反向约束，致使 10+ 个单域状态机与纯转换（`chat` 9 个 + `T-109` 新增 1 个、`terminal` 1 个、`right-pane` 1 个、`settings` 1 个，共 4,200+ 行）长期滞留在 `src/app/hooks/`，其中 `workbench-coordinator.ts`（523 行）的 5 个 Port 100% 仅服务于 `chat` 内部协调。
3. **跨端契约依赖双端手写与正则解析器**：Rust DTO 与 `src/types/ipc-*.ts` 仍靠手工同步，虽由 `T-111` 扩展到 66/66 结构体双向扫描，但 `src/test/ipc-golden-contract.test.ts` 维护着数百行手写 Rust 词法/正则提取器，仍无法在编译期检查嵌套字段精确类型、泛型别名或跨文件重构。

## 决策

### 1. `crates/agent-runtime` 无环拆解：新增 `runtime-dto`、`runtime-config` 与 `TerminalOrchestrator`（`T-112`）

基于实测模块依赖拓扑，在 `T-108`（[ADR-0028](0028-approval-mode-guardrails-and-trust-redesign.md)）落地后，按严格 DAG 拆为两个纯同步无网络内部 crate 与一个运行时独立服务（所有新 crate 强制配置 `[lints] workspace = true` 与 `#![forbid(unsafe_code)]`）：

- **纯协议标识常量下沉至 `crates/agent-core/`**：
  - 将无网络、无异步的模型与路径前缀纯原语（`MAX_MODEL_ID_CHARS`、`normalize_model_id` 来自 `provider-common`；`DEFAULT_API_PATH_PREFIX = "/v1"` 来自 `provider-openai-chat`）下沉至 `agent-core` 并由原 crate 重导出，同时将 `DEFAULT_API_PATH_PREFIX` 纳入 `anti_copy_and_guards.rs` 唯一常量守卫，使 `runtime-config` 彻底无需依赖含 `tokio`/`reqwest` 的 `provider-common` 或任何 `provider-*` crate。
- **新增 `crates/runtime-dto/`（纯跨端传输契约与 `IpcError` 底座）**：
  - 承接 `crates/agent-runtime/src/dto/*` 全部传输结构体与枚举（`common`、`approval`、`compaction`、`model_catalog`、`policy`、`provider`、`session`、`stream`、`terminal`）。
  - **严格轻量依赖闭包**：默认生产依赖仅允许 `agent-core`、`security-redact`、`serde`、`serde_json`；**严禁**依赖 `approval-policy`、`command-guard`、`workspace-sandbox`、`terminal-pty`、`provider-common`、`provider-*`、`tool-*`、`url`、默认激活的 `ts-rs`（仅 `T-114` 在可选 `ts-export` feature 下启用）及全部异步/网络/TLS/DB/桌面壳依赖（`tokio`/`async-io`/`mio`/`reqwest`/`hyper`/`ureq`/`surf`/`isahc`/`awc`/`h2`/`rustls`/`native-tls`/`storage-sqlite`/`rusqlite`/`sqlx`/`diesel`/`sea-orm`/`sled`/`rocksdb`/`keyring`/`tauri*`）。
  - **解耦跨 crate 转换与保留同层投影辅助（规避 orphan rule）**：原 `dto/` 内耦合外部 crate 的转换（`AuthModeDto <-> provider-anthropic::AuthMode`、`command-guard::ShellSyntax`、`terminal-pty::*` 及若 `T-108` 未将 `ShellKind::display_name` 迁入 `agent-core` 时的 `TerminalShellPreferenceDto::display_name`）统一迁入 `crates/agent-runtime/src/dto_convert/` 自由函数；`dto/{compaction,stream}.rs` 自身与 `agent-runtime/src/runtime/progress.rs` 共同调用的 `non_blank_model`、`project_message_start_usage`、`project_partial_usage` 保留在 `crates/runtime-dto` 内并由 `pub(crate)` 放宽为 `pub`。`crates/agent-runtime/src/lib.rs` 同时保留 `pub use runtime_dto as dto;` 与原有顶层符号 `pub use runtime_dto::{...};`，保持 `src-tauri` 与集成测试兼容。
- **新增 `crates/runtime-config/`（静态配置持久化、预设注册表、内嵌模型目录与计费）**：
  - 承接 `config_store.rs`、`model_refs.rs`、`model_overrides.rs`、`model_catalog.rs`（含计费 `calculate_step_cost_micro_usd` 与迁入 `crates/runtime-config/data/model-catalog.generated.json` 的内嵌目录快照）、`provider_config.rs`、`provider_presets.rs`（仅保留预设注册表、URL/前缀规范化与 `ResolvedConnection` 纯数据解析；后端内部非 IPC 枚举 `OpenAiChatSystemRole` 定义于 `crates/runtime-config` 内部而不放入 `runtime-dto`，避免污染跨端契约与 G-09 扫描）、`policy_config/`（`ADR-0028` 极简 `{ defaultMode, protectedPaths, workspaceTrust }` 结构，内置 `DEFAULT_PROTECTED_PATHS` 断开原 `policy_config <-> approval/assembly` 环，并复用零外部依赖纯同步原语 `command-guard::extract_safe_command_prefix` 对持久化命令前缀执行二次防绕过核验，零 `tool-*` 依赖）、`settings_config.rs`。
  - **严格零网络零异步边界**：生产依赖仅允许 `runtime-dto`、`agent-core`、`workspace-sandbox`、`command-guard`、`url`、`serde`、`serde_json`（其中 `command-guard` 为零外部依赖的纯同步底层原语，与 `workspace-sandbox` 同层；`runtime-dto` 仍严禁依赖 `command-guard`）；**严禁**依赖 `provider-common`、`provider-*`、`terminal-pty`、`approval-policy`、`tool-*` 及全部异步/网络/TLS/DB/桌面壳依赖（`tokio`/`async-io`/`mio`/`reqwest`/`hyper`/`ureq`/`surf`/`isahc`/`awc`/`h2`/`rustls`/`native-tls`/`storage-sqlite`/`rusqlite`/`sqlx`/`diesel`/`sea-orm`/`sled`/`rocksdb`/`keyring`/`tauri*`）。
  - **适配器构造器归属 `agent-runtime`**：将 `ResolvedConnection::to_{anthropic,openai_chat,openai_responses}_config` 3 个依赖 HTTP 协议适配器的构造器收口至 `crates/agent-runtime/src/runtime/provider_builders.rs`（同步完成 `runtime_config::OpenAiChatSystemRole -> provider_openai_chat::SystemRole` 与 `dto_convert` 映射，彻底消除 orphan rule 与跨 crate 依赖），并同步更新 `src-tauri/tests/layering.rs:757-905` 指向该模块与 `crates/agent-runtime/src/runtime/`。
- **独立 `TerminalOrchestrator` 服务收口（留在 `crates/agent-runtime` 内部）**：
  - 将 `runtime/pty_ops.rs` 与 `runtime/state.rs` 中终端专属状态（`shell_probe`、`pty: Arc<PtyManager>`、`TerminalWatchCancellation`）收口为可独立构造的 `pub struct TerminalOrchestrator`；`ChatRuntime` 组合持有并薄转发，`set_terminal_shell` 在组合层协调 `settings` 写锁与 `SessionTrust` 失效（`ADR-0028` 第 4 节）。

### 2. 前端领域状态机下沉与 `app` 薄装配壳守卫（演进 ADR-0003，`T-113`）

在 `T-108`～`T-110` 合并后，将前端 6 层架构正式同步至 [ADR-0003](0003-layering-enforcement.md) 与 [overview.md](../overview.md)：`types → lib → shared / services → features（含 features/<domain>/state/）→ app` + `dev-only`。

- **领域状态机迁回各自 `features/<domain>/state/`**：
  - `src/shared/platform.ts`：迁出 `detectFallbackPlatform` 解除 `settings` 对 `chat` helper 的跨引。
  - `src/features/chat/state/`：迁入 `session-helpers.ts`、`chat-coordinator.ts`（原 `workbench-coordinator.ts`）、`use-session-transcript-actions.ts`、`use-chat-sessions.ts`、`use-chat-stream-runner.ts`、`use-session-approvals.ts`、`use-session-approval-mode.ts`（`T-109` 新增）、`use-session-workspace.ts`、`use-session-rewind.ts`、`use-session-compaction.ts` 及同级 hook 单测，提供组合入口 `use-chat-domain.ts`（同时收口 `parseCompactSlashCommand` 提交分发，消除 `use-workbench-controller.ts` 对 `features/chat/compaction/` 深层 helper 的直引）。
  - `src/features/settings/state/`：迁入 `use-runtime-settings.ts`（含 `T-108` 新增 `refreshSecurityPolicy`、`revokeWorkspaceTrust`）。
  - `src/features/terminal/state/`：迁入 `use-terminal-sessions.ts`。
  - `src/features/right-pane/state/`：迁入 `use-right-pane.ts`（同步迁移 `src/app/App.window-resize.test.tsx:6` 的导入路径，并在 `harness/bin/ci_scope.py` 删除已由 `E2E_SMOKE_PREFIXES` 覆盖的旧单文件条目 `src/app/hooks/use-right-pane.ts`）。
  - `src/app/` 回归极薄装配壳：仅保留 `src/app/App.tsx` 与 `src/app/hooks/use-workbench-controller.ts`（仅编排 4 个领域状态入口间的极少量跨面板联动：`onApiKeyReady`、提交 `Workspace` 信任后 `refreshSecurityPolicy`、切模型后 `refreshSessionContextStatus`、窄屏侧栏/右栏互斥及窗口壳层状态）。
- **新增反回流机械守卫（`eslint.config.js`）**：
  - 在 `boundaries/files` 中将 `src/services/window.ts` 细分为 `services-shell` 类别；在 `boundaries/dependencies` 的 `app` 规则中先禁止 `app` 导入 `services`（报错信息明确指引迁入 `src/features/<domain>/state/`），再在其后显式放行 `services-shell`（利用 `boundaries` 后匹配生效语义，见 `eslint.config.js:143`）；
  - **维持核心红线不变**：不同 `features/<A>` 与 `features/<B>` 仍严禁互相 import；`services` 仍是唯一允许 `@tauri-apps/*` 的层；`src/dev/` 仍仅允许 `App.tsx` 条件懒加载。

### 3. 基于 `crates/runtime-dto` 的 `ts-rs` 跨端类型自动生成（`T-114`，依赖 `T-112`）

- **零污染 `agent-core` 与默认生产构建**：
  - `crates/agent-core` **严禁引入 `ts-rs`**（不增加微内核依赖也不污染 `Cargo.lock` 闭包）。
  - 仅在 `crates/runtime-dto/Cargo.toml` 通过默认关闭的可选 feature `ts-export` 引入 `ts-rs`（同步扩展 `src-tauri/tests/workspace_layering/support.rs` 的 `parse_prod_deps` 区分默认激活依赖与 `optional = true` 依赖，确保默认闭包零 `ts-rs` 且不误报）。
  - 对嵌入 DTO 的 `agent-core` 类型（`ADR-0028` 引入的 `ShellKind`、`ApprovalMode`、`RememberScope`、`RememberPayload`、`RememberOption`、`PathAccessKind` 等），在 `crates/runtime-dto/src/ts_export.rs`（仅 `#[cfg(feature = "ts-export")]`）声明导出代理类型，除编译期穷举 `From` 转换外，**强制要求全变体 `serde_json::to_value(&core_val) == serde_json::to_value(&Proxy::from(core_val))` 线协议等价单测**，封死代理层与 `agent-core` serde 属性静默失步。
- **线协议与前端调用精确映射契约**：
  1. 标量/集合映射：全部 `i64`/`u64`/`usize` 显式映射为 TS `number`（零 `bigint`）；`serde_json::Value` → `unknown`；`PathBuf` → `string`；`BTreeMap<String, V>` → `Record<string, V>`；
  2. **严格区分输出 DTO 与输入 `*Input` 的可选/可空语义**：
     - **输出 DTO**：带 `skip_serializing_if = "Option::is_none"` / `"Vec::is_empty"` 标 `#[ts(optional)]` 产出 `field?: T`（不可为 `null`）；无 `skip_serializing_if` 的 `Option<T>` 产出必填可空 `field: T | null`；
     - **输入 `*Input`**：非 `strictRequiredInputs` 的 `#[serde(default)]` `Option<T>`（含 `Option<SecretString>` 如 `api_key`、`session_id`、`workspace_root`、`cwd` 等前端既可省略又可显式传 `null` 的入参）必须标 `#[ts(optional = nullable)]` 产出 `field?: T | null`；非 `Option` 的 `#[serde(default)]` 字段（如 `clear_api_key: bool`）标 `#[ts(optional)]` 产出 `field?: boolean`；`strictRequiredInputs` 维持必填；
  3. **嵌套窄化与命名对齐**：对 Rust 宽枚举字段在生成侧显式窄化覆写（`ProviderPresetDto.id` → `BuiltInProviderPresetId`、`TraceToolCallDto.status` → `ToolCallStatus`、`TraceStepDto.status` → `TraceStepStatus`），对命名差异（如 `PartialUsageDto` → `#[ts(rename = "PartialTokenUsageDto")]`）统一在生成侧对齐，保持全仓 TS 消费方零破坏；
  4. **分域生成文件与 `frontend-hygiene` 协同**：`bun run ipc:sync` 产出 6 份分域文件 `src/types/ipc-{common,app-info,chat,policy,provider,terminal}.generated.ts`（每份均 ≤ 500 行，无需放宽 `policy.json` 任何体量上限），由极薄的手写 `src/types/ipc-*.ts` 重导出并仅保留少量纯前端窄化别名；同步扩展 `src/test/frontend-hygiene.test.ts` 将 `src/types/ipc-*.ts` 对同域 `*.generated.ts` 的契约重导出识别为合法类型契约门面（零放宽非 `types/` 目录的死导出/死重导出拦截）；
  5. **双工具链 CI 闭环与退役手写正则解析器**：在 `.github/workflows/ci.yml` 设立独立轻量 `ipc-contract` job（配齐 `setup-bun` + `rust-toolchain@stable` + `rust-cache`，纳入 `verify` job `needs` 与结果汇总循环），与 `hx gate` 一并运行未过滤全量 `cargo test -p runtime-dto --features ts-export`（确保 `ts_export.rs` 代理线协议等价单测不被跳过）、`cargo clippy -p runtime-dto --all-targets --features ts-export -- -D warnings` 及 `bun run ipc:check`；并在 `harness/bin/ci_scope.py`（含 `FULL_SCOPE`）中对根 `Cargo.toml`/`Cargo.lock`、`crates/runtime-dto/`、`crates/agent-core/src/`、`src/types/ipc-*`、`scripts/sync-ipc-types.ts`、`package.json` 全量联动触发；同步删除 `src/test/ipc-golden-contract.test.ts` 中手写 Rust 词法与结构体正则解析器，保留真实 `serde_json` 黄金夹具校验与命令/错误码对齐校验。

## 备选方案与放弃原因

- **让 `runtime-config` 直接依赖 `provider-*` 并放宽 `tokio`/`reqwest` 限制**：会令静态配置层携带完整 HTTP/TLS/异步运行时闭包，违背拆 crate 降编译与清晰隔离 IO 的初衷；改将 `MAX_MODEL_ID_CHARS`/`normalize_model_id`/`DEFAULT_API_PATH_PREFIX` 下沉 `agent-core`、适配器构造器收口至 `agent-runtime/src/runtime/provider_builders.rs`，即可实现 `runtime-config` 彻底零网络零异步。
- **同时再拆 `crates/runtime-terminal` 单文件 crate**：`pty_ops.rs` 仅单文件且 `terminal_ops.rs` 需协同 `settings` 写锁与 `SessionTrust` 清理；拆成 `TerminalOrchestrator` 结构体即可达成职责隔离与独立构造复用。
- **在 `crates/agent-core` 直接启用可选 `ts-rs` feature**：`crates/agent-core/tests/layering.rs:26-74` 遍历全量 `Cargo.lock` 闭包且不区分 feature/dev 依赖，违背微内核极简依赖边界；改在 `runtime-dto` 的 `ts-export` 代理层隔离并用线协议等价单测锁死更安全。
- **放开 `features` 互相 import 来消除 `app/hooks` 膨胀**：会直接破坏前端特性隔离（ADR-0003 核心底线）；改由“状态机下沉各 feature `state/` + 禁止 `app` 直调业务 `services`”既解放 `app` 又守住特性隔离。

## 后果（好的和坏的）

- **好的**：`runtime-dto` 与 `runtime-config` 均做到纯同步零异步零网络 IO；`src/app/` 体积缩减约 80% 回归薄装配壳且被 ESLint 机械锁住防回流；跨端契约升级为编译期单一真相源，彻底删除数百行手写 Rust 正则解析器。
- **坏的**：Workspace 新增 2 个 crate（`runtime-dto`、`runtime-config`）与 1 个仅 `ts-export` 可选 feature 下启用的编译期宏依赖 `ts-rs`；CI 新增独立轻量 `ipc-contract` job；前端需执行一次批量 hook 与测试文件迁移。

## 如何机械地守住这个决策

- **Rust crate 依赖闭包（`src-tauri/tests/workspace_layering/{dep_closures,support,anti_copy_and_guards}.rs`）**：对 `runtime-dto`（仅允许 `agent-core`/`security-redact`/`serde`/`serde-json`）与 `runtime-config`（仅允许 `runtime-dto`/`agent-core`/`workspace-sandbox`/`command-guard`/`url`/`serde`/`serde-json`）强制执行严格生产依赖白名单，并结合共享全量无 IO 禁用集合（覆盖全部异步/HTTP/TLS/DB/钥匙串/桌面壳）与 `Cargo.lock` 传递闭包锁死边界（`runtime-dto` 显式禁止 `command-guard`/`url`/默认激活 `ts-rs`，`runtime-config` 仅允许零外部依赖的 `command-guard` 且双双严禁 `provider-*`/`terminal-pty`/`approval-policy`/`tool-*`）；`T-114` 进一步扩展 `parse_prod_deps` 区分默认依赖与 `optional = true` 依赖并附正反自检；`crates/agent-core/tests/{manifest,layering}.rs` 断言 `agent-core` 零 `ts-rs` 依赖；`src-tauri/tests/layering.rs` 锁定 `provider_builders.rs` 为适配器配置唯一构造源。
- **前端 `app` 薄壳守卫（`eslint.config.js` + `src/test/layering.test.ts`）**：`boundaries/dependencies` 禁止 `app` 导入非 `services-shell` 的业务 `services`，保持 `features` 间互引禁用与同 feature 内部（含 `state/`）放行；`layering.test.ts` 补齐正反用例。
- **跨端契约与双工具链守卫（`package.json` + `hx gate` + `ci_scope.py` + `.github/workflows/ci.yml`）**：独立 `ipc-contract` CI job（纳入 `verify.needs`）与 `hx gate` 同步运行未过滤 `cargo test -p runtime-dto --features ts-export`、`cargo clippy -p runtime-dto --all-targets --features ts-export -- -D warnings` 与 `bun run ipc:check`（校验 6 份 `ipc-*.generated.ts` 逐字节一致、零 `bigint`）；`test_ci_scope.py` 断言 `ci_scope.py` 输出键与 `.github/workflows/ci.yml` `verify.needs` 对齐、`ipc-contract` 包含未过滤 `cargo test` 且根 `Cargo.toml`/`Cargo.lock`/`crates/runtime-dto/Cargo.toml`/`src/types/ipc-*.generated.ts`/`scripts/sync-ipc-types.ts` 均必触发；`runtime-dto` 契约单测断言全部 `agent-core` 代理类型 `serde_json::to_value` 线协议等价。
