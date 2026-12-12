---
status: done
updated: 2026-12-12
task: T-114
---

# T-114 基于 `crates/runtime-dto` 引入 `ts-rs` 自动生成跨端 TS 契约并退役手写正则解析器

## 目标
以 `crates/runtime-dto` 为唯一跨端类型真相源，通过可选 `ts-export`（`ts-rs`）自动生成分域 `src/types/ipc-*.generated.ts` 并在门禁与双工具链 CI 中强制零漂移，彻底退役 `src/test/ipc-golden-contract.test.ts` 中数百行手写 Rust 词法与结构体正则解析器（见 [ADR-0029](../architecture/adr/0029-runtime-crate-split-frontend-state-and-ts-codegen.md) 第 3 节）。

## 范围
- 前置依赖：须在 [T-112](T-112-runtime-dto-and-config-crate-split.md)（已隐含依赖 `T-108`）合并入 `main` 后实施（Wave 2）。
- 做：
  1. **`crates/runtime-dto` 可选 `ts-export` feature 与精确线协议映射**：
     - 在 `crates/runtime-dto/Cargo.toml` 新增默认关闭的可选 feature `ts-export` 依赖 `ts-rs`（严禁进入默认生产依赖，严禁向 `crates/agent-core` 添加任何 `ts-rs` 依赖）；
     - 在 `crates/runtime-dto/src/ts_export.rs`（仅 `#[cfg(feature = "ts-export")]`）为嵌入 DTO 的 `agent-core` 类型（`ADR-0028` 引入的 `ShellKind`、`ApprovalMode`、`RememberScope`、`RememberPayload`、`RememberOption`、`PathAccessKind` 等）声明导出代理类型，除编译期穷举 `From` 转换外，**必须编写全变体 `serde_json::to_value(&core_val) == serde_json::to_value(&Proxy::from(core_val))` 线协议等价单测**；
     - 标量/集合映射：全部 `i64`/`u64`/`usize` 显式标注为 TS `number`（零 `bigint`），`serde_json::Value` → `unknown`，`PathBuf` → `string`，`BTreeMap<String, V>` → `Record<string, V>`；
     - **区分输出 DTO 与输入 `*Input` 的可选/可空规则**：输出 DTO 中带 `skip_serializing_if = "Option::is_none"` / `"Vec::is_empty"` 标 `#[ts(optional)]` 产出 `field?: T`，无 `skip_serializing_if` 的 `Option<T>` 产出 `field: T | null`；输入 `*Input` 中非 `strictRequiredInputs` 的 `#[serde(default)]` `Option<T>`（含 `Option<SecretString>` 如 `api_key`，以及 `session_id`/`workspace_root`/`cwd` 等既可省略又可传 `null` 的字段）标 `#[ts(optional = nullable)]` 产出 `field?: T | null`，非 `Option` 的 `#[serde(default)]` 字段（如 `clear_api_key: bool`）标 `#[ts(optional)]` 产出 `field?: boolean`，`strictRequiredInputs` 维持必填；
     - **嵌套窄化与命名对齐**：在生成侧对宽枚举字段显式覆写窄化类型（`ProviderPresetDto.id` → `BuiltInProviderPresetId`、`TraceToolCallDto.status` → `ToolCallStatus`、`TraceStepDto.status` → `TraceStepStatus`），并对命名差异（如 `PartialUsageDto` → `#[ts(rename = "PartialTokenUsageDto")]`）做对齐。
  2. **同步脚本、分域产物与 `frontend-hygiene` 协同**：
     - 新增 `scripts/sync-ipc-types.ts` 与 `package.json` 命令 `bun run ipc:sync` / `bun run ipc:check`，调用 `cargo test -p runtime-dto --features ts-export export_bindings` 聚合生成 6 份分域文件 `src/types/ipc-{common,app-info,chat,policy,provider,terminal}.generated.ts`（每份均 ≤ 500 行，无需放宽 `harness/policy.json`）；
     - 手写 `src/types/ipc-*.ts` 瘦身为薄重导出层并仅保留少量纯前端窄化别名（`BuiltInProviderPresetId`、`ToolCallStatus`、`TraceStepStatus`、`Platform`），保持全仓 import 路径 100% 兼容；同步扩展 `src/test/frontend-hygiene.test.ts` 将 `src/types/ipc-*.ts` 对同域 `*.generated.ts` 的契约重导出识别为合法类型门面（不放宽非 `types/` 目录的任何死导出/死重导出拦截）。
  3. **退役手写正则解析器、升级 `support.rs` 与双工具链 CI 闭环**：
     - 精简 `src/test/ipc-golden-contract.test.ts`：删除手写 Rust 注释剥离、枚举解析、结构体正则提取器与手工结构体登记表，保留真实 `serde_json` 黄金夹具线协议校验、命令名/错误码集合校验、零 `bigint` 断言与 `strictRequiredInputs` 回归校验；
     - 升级 `src-tauri/tests/workspace_layering/{support,dep_closures}.rs`：`parse_prod_deps` 区分默认激活依赖与 `optional = true` 依赖（附正反自检单测），锁定 `runtime-dto` 与 `zach-agent` 默认依赖闭包均不含 `ts-rs`；
     - 在 `.github/workflows/ci.yml` 设立独立轻量 `ipc-contract` job（配齐 `setup-bun` + `rust-toolchain@stable` + `rust-cache`，纳入 `verify` job `needs` 与结果汇总循环），与 `harness/bin/hx.py` 同步执行未过滤全量 `cargo test -p runtime-dto --features ts-export`（确保 `ts_export.rs` 代理线协议等价单测不被跳过）、`cargo clippy -p runtime-dto --all-targets --features ts-export -- -D warnings` 与 `bun run ipc:check`；同步更新 `harness/bin/ci_scope.py`（含 `FULL_SCOPE` 与输出字段）及 `harness/tests/test_ci_scope.py`：锁定根 `Cargo.toml`/`Cargo.lock`、`crates/runtime-dto/`、`crates/agent-core/src/`、`src/types/ipc-*`、`scripts/sync-ipc-types.ts`、`package.json` 任一变更均必触发 `ipc-contract`，并增加工作流契约自检断言 `ci_scope.py` 输出键与 `ci.yml` `verify.needs` 对齐且 `ipc-contract` 包含未过滤的 `cargo test -p runtime-dto --features ts-export`。
- 不做：
  - 不改变既有 IPC 线协议 JSON 字段名、tag 值或可选/可空语义。
  - 不向 `crates/agent-core` 引入任何依赖，不放宽 `harness/policy.json`。

## 行为规格
1. **确定性生成、漂移拦截与双工具链防绕过**：
   - 给定修改根 `Cargo.toml`/`Cargo.lock`、`crates/runtime-dto` 任意字段或代理 `serde` 属性、篡改 `src/types/ipc-*.generated.ts` 或修改 `scripts/sync-ipc-types.ts` 但未同步，当执行 `hx gate` / `ipc-contract` CI job 或触发 `ci_scope.py` 时，那么 `ci_scope` 必须激活 `ipc-contract`（且受 `verify` 汇总强制门控），同时全量 `cargo test -p runtime-dto --features ts-export` 与 `bun run ipc:check` 以非零退出码精准报错。
2. **线协议零偏差、前端既有调用零回归与零 `bigint`**：
   - 给定全部生成的 `src/types/ipc-*.generated.ts`，当运行 `tsc --noEmit`、`bun run lint` 与 `bun run test` 时，那么产物零 `bigint`、零 `any`，`sendMessage({ content })` / `sessionId: null` / `cwd: null` / `apiKey?: string | null` 等既有调用全部兼容通过，`ProviderPresetDto.id` / `Trace*Dto.status` 保持窄化语义，且 `frontend-hygiene.test.ts` 全绿。
3. **微内核、默认生产构建零污染与代理线协议等价**：
   - 给定默认构建 `cargo test -p zach-agent --test integration workspace_layering` 与 `cargo test -p runtime-dto --features ts-export`，那么 `agent-core` 与默认生产依赖树零 `ts-rs`，且全部 `agent-core` 代理类型通过全变体 `serde_json::to_value` 等价断言。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `ipc:check` 通过、产物零 `bigint`、全仓 `typecheck` / `lint` / `frontend-hygiene` 全绿 | `bun run ipc:check`、`bun run typecheck`、`bun run lint` |
| A2 | `runtime-dto` 未过滤全量导出/代理等价测试与 Clippy、`optional` 依赖闭包守卫及全量 Rust 测试全绿 | `cargo test -p runtime-dto --features ts-export`、`cargo clippy -p runtime-dto --all-targets --features ts-export -- -D warnings` 与 `cargo test --workspace` |
| A3 | 精简后的 `ipc-golden-contract.test.ts`、全量前端单测与 `test_ci_scope.py` 全绿 | `bun run test` 与 `python -m unittest harness/tests/test_ci_scope.py` |
| A4 | 完整本地门禁全绿（含 `hx gate` 集成的 `ipc:check`） | `python harness/bin/hx.py gate` |

## 设计要点
- `ts-rs` 在根 `Cargo.toml` 声明于 `[workspace.dependencies]`，仅由 `crates/runtime-dto/Cargo.toml` 以 `optional = true` 引入。
- `scripts/sync-ipc-types.ts` 控制在 ≤ 650 行并附漂移负向自测；`T-112`、`T-113` 与本任务全部合入后，将 [ADR-0029](../architecture/adr/0029-runtime-crate-split-frontend-state-and-ts-codegen.md) 状态由 `proposed` 升级为 `accepted`。

## 待澄清
无。
