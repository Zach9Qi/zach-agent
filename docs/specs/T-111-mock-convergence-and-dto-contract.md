---
status: done
updated: 2026-12-12
task: T-111
---

# T-111 Tauri Mock 模块拆分、真后端漂移收敛与全量跨端 DTO 结构体扫描

## 目标
消除全仓最后一个体量棘轮基线（2,368 行的 `src/test/tauri-mock-core.ts`），修复模拟内核与 Rust 真后端的行为漂移，并将跨端 DTO 结构体字段与必填/可选/可空契约扫描覆盖到 `crates/agent-runtime/src/dto/` 的全部 `pub struct`。

## 范围
- 做：
  - 将 `src/test/tauri-mock-core.ts` 按领域拆分为 `src/test/tauri-mock/` 下多个 ≤ 500 行子模块，保留 `src/test/tauri-mock-core.ts` 为薄组合/重导出入口，所有既有 Vitest/E2E 调用方零破坏；同步升级 `e2e/tauri-mock.ts` 打包器支持本地 `./tauri-mock/*.ts` 相对模块图并保持零外部运行时导入守卫。
  - 从 `harness/arch-baseline.json#max_prod_lines` 删除 `src/test/tauri-mock-core.ts`，实现全仓体量棘轮基线彻底清零（`{}`）。
  - 对照真后端源码修复 `tauri-mock` 行为漂移并新增 `src/test/tauri-mock-core.test.ts` 锁定：
    1. `save_provider_profile`：对齐 `crates/agent-runtime/src/runtime/profile_ops.rs` 与 `provider_config.rs`，拦截更新已存 `custom` 配置时跨归一化源（`scheme`/`host`/`port`）且未传入新 `apiKey` 或 `clearApiKey: true` 的密钥复用，拦截 `custom` 协议专属字段互斥违规，校验 `maxOutputTokens`（仅 `anthropic_messages` 可设且须为 `1..=1_000_000` 整数，其余协议非空即拒而非静默抹 `null`），并补齐 `validateBaseUrl` 反斜杠/查询/片段拦截。
    2. `save_security_policy`：对齐 `crates/agent-runtime/src/policy_config.rs`，补齐 `customRules` 全套防绕过校验（ID 字符集/长度/唯一性及禁 `default-`/`baseline-` 前缀、`reason` 校验、`Ask` 必带 `riskLevel`、`Allow`/`Deny` 禁带 `riskLevel`、至少一项匹配条件、`commandPattern` 必绑 `exec`、`Allow` 必绑 7 个受控内置工具且禁 `outside_workspace`）与 `deniedPathPatterns` 归一化去重。
    3. `validateModelOverrides`：对照 `crates/agent-runtime/src/model_overrides.rs`、`dto/model_catalog.rs` 与 ADR-0027 核实，`ModelOverrideDto.pricing` 为带 `#[serde(deny_unknown_fields)]` 的 4 字段 `FlatModelPricingDto`（不接受 `contextTiers` 等未知键），补齐未知键拦截（含拒绝 `pricing.contextTiers`）、`model` ≤ 128 字符与 `displayName` ≤ 160 字符限制及 `-0` 归一化为 `0`。
    4. `terminal_create` / `terminal_resize` 与 `resolveAutoShellOption`：对齐 `crates/agent-runtime/src/runtime/pty_ops.rs` 与 `src-tauri/tests/ipc_contract/acl.rs`，`terminal_create` 拒绝相对路径、空白、控制字符或 UNC `cwd`（返回 `INVALID_INPUT`），`terminal_create`/`terminal_resize` 拒绝 0 行列，且按 `terminalShells.effective` 校验可用 shell；对照 ADR-0022 第 1、7 节与 `crates/terminal-pty/src/shell/mod.rs:368-371` 核实，Unix 自动解析恒为 `sh`（`/bin/sh`）且不在用户偏好列表 `options`（`bash`/`zsh`）中，保留该正确契约并用单测锁定。
  - 扩展 `src/test/ipc-golden-contract.test.ts` 的结构体契约扫描，从 6 个结构体扩展至 `crates/agent-runtime/src/dto/**/*.rs` 全部 66 个 `pub struct`，双向拦截未登记结构体、字段名漂移以及 serde `skip_serializing_if`/`default`/`Option` 与 TS `?`/`| null` 的必填/可选/可空失步，并附负向自检用例。
- 不做：
  - 不修改任何 Rust 生产/测试代码或前端生产业务组件（除非 DTO 扫描检出 `src/types/ipc-*.ts` 真实漂移）。
  - 不放宽 `harness/policy.json` 或 `harness/arch-baseline.json` 任何门禁规则。

## 行为规格
- 给定 `src/test/tauri-mock-core.ts` 与 `src/test/tauri-mock/*.ts`，当运行 `python harness/bin/hx.py check arch` 时，那么所有非测试文件均落入 `arch.py` 扫描范围且有效行数 ≤ 500（低于 650 硬上限），且 `harness/arch-baseline.json#max_prod_lines` 为 `{}`。
- 给定 `e2e/tauri-mock.ts` 注入浏览器内核，当打包本地 `./tauri-mock/*.ts` 模块图时，那么自包含 IIFE 正常在 Chromium 运行且继续拦截任何外部或越界运行时 `require(...)`。
- 给定 `save_provider_profile`、`save_security_policy`、`validateModelOverrides`、`terminal_create` 与 `terminal_resize` 收到越界或绕过入参，当调用 `tauri-mock-core` 时，那么返回与真后端一致的 `INVALID_INPUT`（缺失可用 shell 返回 `INTERNAL_ERROR`）；合法入参正常放行且既有前端单测与 E2E 全绿。
- 给定 `crates/agent-runtime/src/dto/**/*.rs` 与 `src/types/ipc-*.ts`，当运行 `src/test/ipc-golden-contract.test.ts` 时，那么全部 66 个 `pub struct` 均受字段名与必填/可选/可空双向校验，任意未登记结构体、漏字段或可选性漂移均被负向自检与真仓断言拦截。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 体量棘轮基线彻底清零且所有拆分子模块受 `arch.py` 监控并 ≤ 500 行 | `python harness/bin/hx.py check arch` |
| A2 | 新增 `tauri-mock-core.test.ts` 与扩展后的 `ipc-golden-contract.test.ts` 全绿 | `bunx vitest run src/test/tauri-mock-core.test.ts src/test/ipc-golden-contract.test.ts` |
| A3 | 全量前端门禁与机械检查全绿 | `python harness/bin/hx.py gate` |
| A4 | 依赖 `tauri-mock-core` 的核心 Playwright E2E 零回归 | `bunx playwright test e2e/smoke.spec.ts e2e/settings-providers-policy.spec.ts` |

## 设计要点
- **模块化分层**：`src/test/tauri-mock/{types,defaults,policy,provider-validation,providers,provider-models,session-stream,sessions,terminal,router}.ts` 单向无环依赖，`src/test/tauri-mock-core.ts` 仅做公开类型与函数转发，确保 `desktop-harness.test.helper.ts` 与 `e2e/tauri-mock.ts` 零破坏。
- **浏览器打包**：`e2e/tauri-mock.ts` 通过 `ts.transpileModule`（CommonJS）递归收集 `src/test/tauri-mock-core.ts` 及 `src/test/tauri-mock/*.ts`，拒绝一切非白名单目录内的 `require(...)`，组装为带本地模块缓存的浏览器 IIFE。
- **全量 DTO 结构体扫描**：解析 Rust `pub struct` 字段属性（`#[serde(default)]`、`skip_serializing_if`、`#[serde(flatten)]`）与类型（`Option<T>`），结合 TS AST `InterfaceDeclaration` / `TypeAliasDeclaration` 比对字段名、`questionToken`（`?`）及 `null` 联合语义；输入端显式严格必填字段（如 `SetMaxStepsInput.maxSteps`）以映射表白名单声明并校验其 Rust 对应项确有 `#[serde(default)]`。
- 关联决策：[ADR-0021](../architecture/adr/0021-config-file-split-and-provider-presets.md)、[ADR-0022](../architecture/adr/0022-terminal-shell-selection-and-syntax-scoped-approval.md)、[ADR-0026](../architecture/adr/0026-three-column-workbench-and-pty-terminal.md)、[ADR-0027](../architecture/adr/0027-model-catalog-and-provider-overrides.md)。

## 待澄清
无。
