---
status: done
updated: 2026-12-12
---

# 执行计划：运行时子 crate 拆分、前端领域状态机下沉与 `ts-rs` 契约代码生成

## 目标与完成标准

按 [ADR-0029](../../architecture/adr/0029-runtime-crate-split-frontend-state-and-ts-codegen.md) 分两波落盘剩余三项中长期架构演进，彻底消除 `crates/agent-runtime` 职责过载、`src/app/hooks/` 领域状态机堆积与跨端手写 DTO 正则解析器。本计划严格排在 [approval-redesign.md](approval-redesign.md)（`T-108`～`T-110`）合并之后启动，避免与审批重构产生跨层冲突。

完成标准：
- **Wave 1 并行完成（`T-112` + `T-113`）**：`crates/runtime-dto` 与 `crates/runtime-config` 成为纯同步零网络零异步的严格无环独立 crate（含依赖闭包与防复制机械守卫），`TerminalOrchestrator` 独立收口；前端 10+ 个领域状态机迁回 `src/features/<domain>/state/`，`src/app/` 回归薄装配壳并由 ESLint 禁止直调业务 `services`。
- **Wave 2 收口完成（`T-114`）**：基于独立的 `crates/runtime-dto` 接入可选 `ts-export`（`ts-rs`）自动生成 6 份分域 `src/types/ipc-*.generated.ts`，独立双工具链 `ipc-contract` CI job 与 `hx gate` 强制 `bun run ipc:check` 零漂移，退役 `ipc-golden-contract.test.ts` 手写 Rust 正则解析器，同时保持 `agent-core` 与默认生产构建零 `ts-rs` 依赖。

## 任务拆分与并行边界

| 波次 | 任务 | 风险 | 依赖 | 文件所有权摘要 |
|---|---|---|---|---|
| 前置阻塞 | `T-108`～`T-110`（见 [approval-redesign.md](approval-redesign.md)） | high / medium | - | 冻结 `ADR-0028` 新版审批 DTO、`policy.json` 与 `App.tsx`/`hooks` 结构 |
| Wave 1（并行左支） | [T-112](../../specs/T-112-runtime-dto-and-config-crate-split.md)：拆出 `runtime-dto`、`runtime-config` 与 `TerminalOrchestrator` | high | T-108 | `Cargo.toml`、`Cargo.lock`、`crates/{agent-core,provider-common,provider-openai-chat,runtime-dto,runtime-config,agent-runtime}/**`、`crates/runtime-config/data/model-catalog.generated.json`、`src-tauri/tests/**`、`scripts/sync-model-catalog.{ts,test.ts}`、`src/test/ipc-golden-contract.test.ts`、`harness/bin/ci_scope.py`（Rust 路径段）、`harness/tests/test_ci_scope.py`、`docs/architecture/overview.md`（Rust 章节）（禁碰前端生产目录与 `eslint.config.js`） |
| Wave 1（并行右支） | [T-113](../../specs/T-113-frontend-feature-state-layering.md)：前端领域状态机下沉 `features/<domain>/state/` 与 `ADR-0003` 守卫升级 | high | T-108, T-109, T-110 | `eslint.config.js`、`src/shared/platform.ts`、`src/app/**`（含 `App.window-resize.test.tsx`）、`src/features/{chat,settings,terminal,right-pane}/state/**`、`src/test/layering.test.ts`、`harness/bin/ci_scope.py`（删旧 `use-right-pane.ts` 条目）、`harness/tests/test_ci_scope.py`、`docs/architecture/{overview.md（前端章节）,adr/0003-layering-enforcement.md}`（禁碰 `crates/**`、`src-tauri/**`、`src/types/**`） |
| Wave 2（单支收口） | [T-114](../../specs/T-114-ts-rs-ipc-contract-codegen.md)：`crates/runtime-dto` 接入 `ts-rs` 生成 `ipc-*.generated.ts` 并退役正则解析器 | high | T-112 | `Cargo.toml`、`Cargo.lock`、`crates/runtime-dto/**`、`src-tauri/tests/workspace_layering/{dep_closures,support}.rs`、`scripts/sync-ipc-types.ts`、`package.json`、`src/types/ipc-*.ts`、`src/test/{ipc-golden-contract,frontend-hygiene}.test.ts`、`harness/bin/{hx.py,ci_scope.py}`、`harness/tests/test_ci_scope.py`、`.github/workflows/ci.yml`（严禁向 `crates/agent-core` 添加依赖或放宽 `harness/policy.json`） |

## 决策日志
- 2026-12-12：因 `T-112`（搬迁 `dto/` 为独立 crate）与 `T-114`（对 DTO 标注 `ts-rs`）强冲突，且三项均与进行中的 `T-108`～`T-110` 正面重叠，冻结为“等待 `T-108`～`T-110` 合入 → Wave 1 双 worktree 并行（`T-112` + `T-113`，两者生产代码 0 重叠，仅在 `ci_scope.py`/`test_ci_scope.py`/`overview.md` 存在互不相交的局部行更新）→ Wave 2 收口（`T-114`）”两波排期。
- 2026-12-12（两轮文档审查修正）：将 `MAX_MODEL_ID_CHARS`/`normalize_model_id`/`DEFAULT_API_PATH_PREFIX` 下沉 `agent-core`、保留 `non_blank_model`/`project_*_usage` 于 `runtime-dto` 并公开、将 `OpenAiChatSystemRole` 留在 `runtime-config` 内部、`to_*_config` 适配器构造器收口至 `agent-runtime/src/runtime/provider_builders.rs`，使 `runtime-config` 彻底零 `provider-*`/`tokio`/`reqwest` 依赖且零污染 G-09；补齐 `T-114` 的输入 `#[ts(optional = nullable)]`、宽枚举窄化、代理全变体 `serde_json::to_value` 等价断言、`support.rs` 对 `optional = true` 解析及纳入 `verify.needs` 且执行未过滤 `cargo test -p runtime-dto --features ts-export` 的独立 `ipc-contract` CI job。

## 进展
- 2026-12-12：完成 Rust crate 依赖拓扑、前端 `src/app/hooks/` 耦合图与 `ts-rs` 边界调研，落盘并经独立审查修正 [ADR-0029](../../architecture/adr/0029-runtime-crate-split-frontend-state-and-ts-codegen.md)、[T-112](../../specs/T-112-runtime-dto-and-config-crate-split.md)～[T-114](../../specs/T-114-ts-rs-ipc-contract-codegen.md) 规格草案与本执行计划（PR #210）。
- 2026-12-12：Wave 1 并行合入 [T-113](../../specs/T-113-frontend-feature-state-layering.md)（PR #214，前端领域状态机下沉至 `features/<domain>/state/` 并升级分层守卫）与 [T-112](../../specs/T-112-runtime-dto-and-config-crate-split.md)（PR #215，拆解 `runtime-dto`、`runtime-config` 与 `TerminalOrchestrator`）。
- 2026-12-12：Wave 2 [T-114](../../specs/T-114-ts-rs-ipc-contract-codegen.md) 合入 `main`（PR #216），完成 `ts-rs` 跨端 TS 契约自动生成、独立 `ipc-contract` 门禁与手写正则解析器退役，本计划全部完成并归档。
