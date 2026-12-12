---
status: proposed
updated: 2026-12-12
---

# ADR-0029 无头运行时子 crate 拆分、前端领域状态机下沉与 `ts-rs` 契约代码生成

演进 [ADR-0003](0003-layering-enforcement.md)、[ADR-0010](0010-tauri-ipc-streaming-and-window-shell.md)、[ADR-0024](0024-headless-agent-runtime-and-turn-outcomes.md)、[ADR-0026](0026-three-column-workbench-and-pty-terminal.md)、[ADR-0027](0027-model-catalog-and-provider-overrides.md) 与 [ADR-0028](0028-approval-mode-guardrails-and-trust-redesign.md)。本决策在 [approval-redesign.md](../../exec-plans/active/approval-redesign.md)（`T-108`～`T-110`）合并落地后分两波实施，不改变任何既有运行期功能与安全不变量。

## 背景

在完成 `ADR-0024`～`ADR-0028` 与质量专项治理后，全仓仍遗留三类跨层结构债：

1. **`crates/agent-runtime` 职责过载**：该 crate 累计 45+ 生产文件 / 12,000+ 行，同时承载纯 IPC DTO（2,338 行）、静态配置文件读写与内嵌模型目录/预设/计费（2,970 行）、真 PTY 终端编排（`pty_ops.rs` 594 行）与对话运行态编排；修改单个 DTO 或目录常量即触发整包与上层重编。
2. **前端 `src/app/hooks/` 承接了全部领域状态机**：经实测，`eslint.config.js:222-241` 已允许 `features -> services` 与同 feature 子目录互引，但缺少禁止 `app` 直接调用业务 `services` 的反向约束，致使 10+ 个单域状态机与纯转换（`chat` 9 个 + `T-109` 新增 1 个、`terminal` 1 个、`right-pane` 1 个、`settings` 1 个，共 4,200+ 行）长期滞留在 `src/app/hooks/`，其中 `workbench-coordinator.ts`（523 行）的 5 个 Port 100% 仅服务于 `chat` 内部协调。
3. **跨端契约依赖双端手写与正则解析器**：Rust DTO 与 `src/types/ipc-*.ts` 仍靠手工同步，虽由 `T-111` 扩展到 66/66 结构体双向扫描，但 `src/test/ipc-golden-contract.test.ts` 维护着数百行手写 Rust 词法/正则提取器，仍无法在编译期检查嵌套字段精确类型、泛型别名或跨文件重构。

## 决策

### 1. `crates/agent-runtime` 无环拆解：新增 `runtime-dto`、`runtime-config` 与 `TerminalOrchestrator`（`T-112`）

基于实测模块依赖拓扑，在 `T-108`（[ADR-0028](0028-approval-mode-guardrails-and-trust-redesign.md)）落地后，按严格 DAG 拆为两个新内部 crate 与一个运行时独立服务（所有新 crate 强制配置 `[lints] workspace = true` 与 `#![forbid(unsafe_code)]`）：

- **新增 `crates/runtime-dto/`（纯跨端传输契约与 `IpcError` 底座）**：
  - 承接 `crates/agent-runtime/src/dto/*`（`common`、`approval`、`compaction`、`model_catalog`、`policy`、`provider`、`session`、`stream`、`terminal`）。
  - **严格轻量依赖闭包**：生产依赖仅允许 `agent-core`、`security-redact`、`serde`、`serde_json`；**严禁**依赖 `approval-policy`、`command-guard`、`terminal-pty`、`provider-*`、`tool-*`、`tokio`、`reqwest`、`storage-sqlite`、`tauri*`。
  - **解耦跨 crate 转换（规避 Rust orphan rule）**：原本定义在 `dto/` 内且耦合外部 crate 的转换（`dto/provider.rs` 对 `provider-anthropic::AuthMode`、`dto/terminal.rs` 对 `command-guard::ShellSyntax` 与 `terminal-pty::*`）统一下沉至 `crates/agent-runtime/src/dto_convert/` 自由函数/适配模块（`ADR-0028` 落地后 `CustomPolicyRuleDto` 已删且 `ShellKind` 已归入 `agent-core`）。`crates/agent-runtime` 顶层继续 `pub use runtime_dto::*;` 保持 `src-tauri` 最小变更面。
- **新增 `crates/runtime-config/`（静态配置持久化、预设注册表、内嵌模型目录与计费）**：
  - 承接 `config_store.rs`、`model_refs.rs`、`model_overrides.rs`、`model_catalog.rs`（含微美元计费 `calculate_step_cost_micro_usd` 与编译期 `include_str!` 目录快照）、`provider_config.rs`、`provider_presets.rs`、`policy_config.rs`（`ADR-0028` 极简 `{ defaultMode, protectedPaths, workspaceTrust }` 结构，内置 `DEFAULT_PROTECTED_PATHS` 常量彻底断开原 `policy_config <-> approval/assembly` 循环依赖且零 `tool-fs`/`tool-terminal` 依赖）、`settings_config.rs`。
  - **内部凝聚与外部边界**：`provider_config`/`provider_presets`/`model_refs`/`model_catalog`/`model_overrides` 存在内部强互引，统一留在同一 `runtime-config` crate 不再硬切；生产依赖闭包允许 `runtime-dto`、`agent-core`、`workspace-sandbox`、`provider-common`、`provider-{anthropic,openai-chat,openai-responses}`、`url`、`serde`/`serde_json`，**严禁**依赖 `tokio`、`reqwest`、`terminal-pty`、`approval-policy`、`tool-*`、`storage-sqlite`、`tauri*`（纯同步无网络 IO）。
- **独立 `TerminalOrchestrator` 服务收口（留在 `crates/agent-runtime` 内部）**：
  - 将 `runtime/pty_ops.rs` 与 `runtime/state.rs` 中终端专属状态（`shell_probe`、`pty: Arc<PtyManager>`、`TerminalWatchCancellation`）收口为独立 `pub struct TerminalOrchestrator`，持有自身全部 PTY 生命周期与状态通道方法；`ChatRuntime` 仅组合持有并通过薄转发暴露命令，`set_terminal_shell` 在组合层同步失效 `SessionTrust`（`ADR-0028` 第 4 节）。
- **更新既有结构测试路径**：同步更新 `src-tauri/tests/layering.rs:757-905`（`provider_adapter_config_builders_are_single_source_and_used`）、`src-tauri/tests/workspace_layering/{dep_closures,support}.rs`、`harness/bin/ci_scope.py` 与 `src/test/ipc-golden-contract.test.ts` 的 DTO/配置扫描根路径至 `crates/runtime-dto/src/` 与 `crates/runtime-config/src/`。

### 2. 前端领域状态机下沉与 `app` 薄装配壳守卫（演进 ADR-0003，`T-113`）

在 `T-108`～`T-110` 合并后，将前端 6 层架构正式同步至 [ADR-0003](0003-layering-enforcement.md) 与 [overview.md](../overview.md)：`types → lib → shared / services → features（含 features/<domain>/state/）→ app` + `dev-only`。

- **领域状态机迁回各自 `features/<domain>/state/`**：
  - `src/shared/platform.ts`：迁出 `detectFallbackPlatform` 解除 `settings` 对 `chat` helper 的跨引。
  - `src/features/chat/state/`：迁入 `session-helpers.ts`、`chat-coordinator.ts`（原 `workbench-coordinator.ts`）、`use-session-transcript-actions.ts`、`use-chat-sessions.ts`、`use-chat-stream-runner.ts`、`use-session-approvals.ts`、`use-session-approval-mode.ts`（`T-109` 新增）、`use-session-workspace.ts`、`use-session-rewind.ts`、`use-session-compaction.ts` 及对应 4+ 份 hook 单测，提供组合入口 `use-chat-domain.ts`。
  - `src/features/settings/state/`：迁入 `use-runtime-settings.ts`（含 `T-108` 新增 `refreshSecurityPolicy`、`revokeWorkspaceTrust`）。
  - `src/features/terminal/state/`：迁入 `use-terminal-sessions.ts`。
  - `src/features/right-pane/state/`：迁入 `use-right-pane.ts`。
  - `src/app/` 回归极薄装配壳：仅保留 `src/app/App.tsx` 与 `src/app/hooks/use-workbench-controller.ts`（仅编排 4 个领域状态入口间的极少量跨面板联动：`onApiKeyReady`、提交 `Workspace` 信任后 `refreshSecurityPolicy`、切模型后 `refreshSessionContextStatus`、窄屏侧栏/右栏互斥及窗口壳层状态）。
- **新增反回流机械守卫（`eslint.config.js`）**：
  - 在 `boundaries/files` 中将 `src/services/window.ts` 细分为 `services-shell` 类别（仅暴露桌面环境检测 `isTauriDesktop` 与原生窗口壳控制），其余 `src/services/{chat,settings,terminal,app-info,opener,ipc-error}.ts` 归为业务 `services`；
  - **禁止 `app` 直接导入业务 `services`**（报错信息明确指引：将业务 IPC 调用与状态机归属至对应 `src/features/<domain>/state/`）；`app` 仅允许导入 `types`、`lib`、`shared`、`services-shell`、`features`、`app`（以及 `App.tsx` 条件懒加载 `dev-only`）；
  - **维持核心红线不变**：不同 `features/<A>` 与 `features/<B>` 仍严禁互相 import；`services` 仍是唯一允许 `@tauri-apps/*` 的层。

### 3. 基于 `crates/runtime-dto` 的 `ts-rs` 跨端类型自动生成（`T-114`，依赖 `T-112`）

- **零污染 `agent-core` 与生产构建**：
  - `crates/agent-core` **严禁引入 `ts-rs`**（不增加微内核依赖也不污染 `Cargo.lock` 生产依赖闭包）。
  - 仅在 `crates/runtime-dto` 中通过可选 feature `ts-export`（默认关闭，仅在导出脚本与契约测试启用）引入 `ts-rs`；对嵌入 DTO 的少量 `agent-core` 枚举/结构体（如 `ADR-0028` 引入的 `ShellKind`、`ApprovalMode`、`RememberScope`、`RememberPayload`、`RememberOption`、`PathAccessKind` 及 `Option<SecretString>`），在 `runtime-dto` 的 `#[cfg(feature = "ts-export")]` 模块中以代理类型（`#[ts(as = "...")]` / `#[ts(type = "...")]`）声明导出，并由 Rust 编译期穷举 `From` 转换锁死代理与 `agent-core` 原型永不漂移。
- **线协议精确映射契约**：
  1. 全部 `i64`/`u64`/`usize` 显式映射为 TS `number`（零 `bigint`）；
  2. `serde_json::Value` → `unknown`，`Option<SecretString>` → `string | null`，`PathBuf` → `string`，`BTreeMap<String, V>` → `Record<string, V>`；
  3. 带 `skip_serializing_if = "Option::is_none"` / `"Vec::is_empty"` 字段标 `#[ts(optional)]` 产出 `field?: T`；无 `skip_serializing_if` 的 `Option<T>` 产出必填可空 `field: T | null`；`ChatStreamEnvelope` 的 `#[serde(flatten)]` 与全部 tagged 枚举产出严格可判别联合类型；
  4. **文件组织与门禁**：生成脚本 `bun run ipc:sync`（内部调用 `cargo test -p runtime-dto --features ts-export export_bindings` + 聚合排序 + 格式化）输出分域文件 `src/types/ipc-*.generated.ts`（符合 `eslint.config.js` `types-ipc` 类别），由极薄的手写 `src/types/ipc-*.ts` 重导出并仅保留少量纯前端窄化别名（如 `BuiltInProviderPresetId`、`ToolCallStatus`、`TraceStepStatus`、`Platform`）；
  5. **替换手写正则对账**：新增 `bun run ipc:check` 纳入 `hx gate` 与 CI（校验生成产物与提交文件字节一致且零 `bigint`），删除 `src/test/ipc-golden-contract.test.ts` 中手写的 Rust 词法/结构体正则解析器，仅保留真实 `serde_json` 黄金夹具线协议验证与命令/错误码集合校验。

## 备选方案与放弃原因

- **同时再拆 `crates/runtime-terminal` 单文件 crate**：`pty_ops.rs` 仅单文件且 `terminal_ops.rs` 需协同 `settings` 写锁与 `SessionTrust` 清理；拆成 `TerminalOrchestrator` 结构体即可达成职责隔离与独立构造复用，避免过度碎片化。
- **在 `crates/agent-core` 直接启用可选 `ts-rs` feature**：`crates/agent-core/tests/layering.rs:26-74` 遍历全量 `Cargo.lock` 闭包且不区分 feature/dev 依赖，违背微内核极简依赖边界；改在 `runtime-dto` 的 `ts-export` 代理层隔离更洁净。
- **使用 `schemars` + `json-schema-to-typescript` 替代 `ts-rs`**：引入 JSON Schema 中间层与额外 Node 转译器，对 Rust adjacently tagged 枚举（`StopReasonDto`）与 `#[serde(flatten)]`（`ChatStreamEnvelope`）容易生成冗余索引签名或丢失精确字面量联合；`ts-rs` 直接从 Rust AST/serde 属性产出干净 TS 类型。
- **通过放开 `features` 互相 import 来消除 `app/hooks` 膨胀**：会直接破坏前端特性隔离（ADR-0003 核心底线），引发跨模块网状耦合；改由“状态机下沉各 feature `state/` + `app` 仅作极薄回调桥接 + 禁止 `app` 直调业务 `services`”既解放 `app` 又守住特性隔离。

## 后果（好的和坏的）

- **好的**：`runtime-dto` 成为极薄纯契约底座，修改 DTO 或生成 TS 类型无需重编重型异步/HTTP 栈；`runtime-config` 彻底同步无网络依赖；`src/app/` 体积缩减约 80% 回归薄装配壳且被 ESLint 机械锁住防回流；跨端契约从人工镜像升级为编译期单一真相源，彻底删除数百行手写 Rust 正则解析器。
- **坏的**：Workspace 新增 2 个 crate（`runtime-dto`、`runtime-config`）与 1 个仅 `ts-export` feature 下启用的编译期宏依赖 `ts-rs`；跨 crate DTO 转换因 orphan rule 需由 `From` 调整为 `agent-runtime/src/dto_convert/` 自由函数；前端需执行一次大规模文件路径迁移（10+ 份 hooks 与 4 份 hook 单测）。

## 如何机械地守住这个决策

- **Rust crate 依赖闭包（`src-tauri/tests/workspace_layering/dep_closures.rs` 与 `support.rs`）**：新增 `FORBIDDEN_RUNTIME_DTO_DEPS`（仅允许 `agent-core`/`security-redact`/`serde`/`serde_json`）与 `FORBIDDEN_RUNTIME_CONFIG_DEPS`（严禁 `tokio`/`reqwest`/`terminal-pty`/`approval-policy`/`tool-*`/`storage-sqlite`/`tauri*`）；`crates/agent-core/tests/manifest.rs` 与 `layering.rs` 持续断言 `agent-core` 零 `ts-rs` 依赖。
- **前端 `app` 薄壳守卫（`eslint.config.js` + `src/test/layering.test.ts`）**：`boundaries/dependencies` 禁止 `app` 导入业务 `services`（仅允许 `services-shell`），保持 `features` 间互引禁用与同 feature 内部（含 `state/`）放行；`layering.test.ts` 补齐正反违规用例。
- **契约代码生成漂移守卫（`package.json` + `hx gate` + `.github/workflows/ci.yml` + `src/test/ipc-golden-contract.test.ts`）**：`bun run ipc:check`（纳入 `hx gate` 与 CI）确保 `src/types/ipc-*.generated.ts` 与 `crates/runtime-dto` 逐字节同步且零 `bigint`；`runtime-dto` 内编译期穷举 `From` 测试锁死 `agent-core` 代理映射无遗漏；黄金 JSON 夹具持续锁住运行期真实线协议。
