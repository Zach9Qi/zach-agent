---
status: todo
updated: 2026-12-12
task: T-114
---

# T-114 基于 `crates/runtime-dto` 引入 `ts-rs` 自动生成跨端 TS 契约并退役手写正则解析器

## 目标
以 `crates/runtime-dto` 为唯一跨端类型真相源，通过 `ts-rs` 自动生成 `src/types/ipc-*.generated.ts` 并在门禁与 CI 中强制零漂移，彻底退役 `src/test/ipc-golden-contract.test.ts` 中数百行手写 Rust 词法与结构体正则解析器（见 [ADR-0029](../architecture/adr/0029-runtime-crate-split-frontend-state-and-ts-codegen.md) 第 3 节）。

## 范围
- 前置依赖：须在 [T-112](T-112-runtime-dto-and-config-crate-split.md)（已隐含依赖 `T-108`）合并入 `main` 后实施（Wave 2）。
- 做：
  1. **`crates/runtime-dto` 可选 `ts-export` feature**：
     - 在 `crates/runtime-dto/Cargo.toml` 新增默认关闭的可选 feature `ts-export` 依赖 `ts-rs`（严禁进入生产默认依赖，严禁向 `crates/agent-core` 添加任何 `ts-rs` 依赖）；
     - 为 `crates/runtime-dto/src/**/*.rs` 全部公开跨端 `struct` 与 `enum` 补齐 `#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]` 及精确线协议注解；
     - 在 `crates/runtime-dto/src/ts_export.rs`（仅 `#[cfg(feature = "ts-export")]`）为嵌入 DTO 的 `agent-core` 共享类型（`ADR-0028` 引入的 `ShellKind`、`ApprovalMode`、`RememberScope`、`RememberPayload`、`RememberOption`、`PathAccessKind` 等）建立导出代理类型，并用编译期穷举 `From` 转换锁死与 `agent-core` 原型永不漂移；`Option<SecretString>` 映射为 `string | null`，`serde_json::Value` 映射为 `unknown`，`i64`/`u64`/`usize` 显式映射为 `number`（零 `bigint`），`PathBuf` 映射为 `string`，`BTreeMap<String, V>` 映射为 `Record<string, V>`。
  2. **同步脚本与生成产物**：
     - 新增 `scripts/sync-ipc-types.ts` 与 `package.json` 命令 `bun run ipc:sync` / `bun run ipc:check`，调用 `cargo test -p runtime-dto --features ts-export export_bindings` 导出并按域归并生成 `src/types/ipc-{common,app-info,chat,policy,provider,terminal}.generated.ts`（带自动生成文件头、确定性排序、格式化及零 `bigint` 断言）；
     - 手写 `src/types/ipc-*.ts` 瘦身为薄重导出层，仅保留少量纯前端窄化别名（如 `BuiltInProviderPresetId`、`ToolCallStatus`、`TraceStepStatus`、`Platform`），保持全仓消费方 import 路径 100% 兼容。
  3. **退役手写 Rust 正则解析器并接入 `hx gate` / CI**：
     - 精简 `src/test/ipc-golden-contract.test.ts`：删除手写 Rust 注释剥离、枚举解析、结构体字段正则提取器与手工 66 结构体登记表，保留黄金 JSON 夹具真实运行期线协议校验、命令名/错误码集合校验与前端文件命名校验；
     - 将 `bun run ipc:check` 接入 `harness/bin/hx.py`（当 `crates/runtime-dto/`、`crates/agent-core/src/` 或 `src/types/` 变更时执行）与 `.github/workflows/ci.yml`；更新 `harness/bin/lib/arch.py` 确保生成文件不误触发手写代码体量告警或清晰纳管。
- 不做：
  - 不改变任何既有 IPC 线协议 JSON 字段名、tag 值或可选/可空语义。
  - 不向 `crates/agent-core` 引入任何新依赖。
  - 不修改业务 UI 组件与前端交互逻辑。

## 行为规格
1. **确定性生成与漂移拦截**：
   - 给定 `crates/runtime-dto` 任意字段名、类型、枚举变体或 `skip_serializing_if` 属性发生变更但未重新运行 `bun run ipc:sync`，当执行 `bun run ipc:check` 时，那么必须以非零退出码失败并指出漂移文件与修复命令 `bun run ipc:sync`。
2. **线协议零偏差与零 `bigint`**：
   - 给定全部生成的 `src/types/ipc-*.generated.ts`，当检查产物并通过 `tsc --noEmit` 校验真实 `session-ipc-golden.json` 黄金样本时，那么产物中零 `bigint`、零 `any`，`skip_serializing_if = "Option::is_none"` 字段为 `?: T`、必填可空字段为 `: T | null`，`ChatStreamEnvelope` 与 `StopReasonDto` 等 7+ 个 tagged/flattened 类型全部严格通过类型检查。
3. **微内核与生产构建零污染**：
   - 给定默认特性构建 `cargo check --workspace` 与 `crates/agent-core/tests/{manifest,layering}.rs`，当检查依赖闭包时，那么 `agent-core` 零 `ts-rs` 依赖且 `zach-agent` 默认生产依赖树不包含 `ts-rs`。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `ipc:sync` 生成幂等且 `ipc:check` 通过，产物零 `bigint`、通过 `fe-typecheck` 与 `fe-lint` | `bun run ipc:check`、`bun run typecheck`、`bun run lint` |
| A2 | `agent-core` 与生产默认依赖零 `ts-rs` 污染，Rust 导出与全量测试通过 | `cargo test -p runtime-dto --features ts-export`、`cargo test --workspace` |
| A3 | 精简后的 `ipc-golden-contract.test.ts` 与全量前端单测全绿 | `bun run test` |
| A4 | 完整本地门禁全绿（含 `hx gate` 集成的 `ipc:check`） | `python harness/bin/hx.py gate` |

## 设计要点
- `ts-rs` 在 `Cargo.toml` 声明于 `[workspace.dependencies]`，仅被 `crates/runtime-dto/Cargo.toml` 作为 `optional = true` 引用，并由 `src-tauri/tests/workspace_layering/dep_closures.rs` 锁住默认构建闭包不含 `ts-rs`。
- `scripts/sync-ipc-types.ts` 需控制在 650 行内（受 `arch.py` `scripts/*.ts` 棘轮约束）并补齐漂移检测负向测试。
- 完成后可将 [ADR-0029](../architecture/adr/0029-runtime-crate-split-frontend-state-and-ts-codegen.md) 状态由 `proposed` 升级为 `accepted`（前提 `T-112`/`T-113` 均已合入）。

## 待澄清
无。
