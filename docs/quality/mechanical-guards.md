---
status: active
updated: 2026-12-15
---

# 可程序化架构与代码质量约束清单（Harness 接入指南）

本文档沉淀 M1 收尾代码审计中**可通过程序机械拦截**的架构与质量规则，供接入 `harness/`（`hx.py`、ESLint、Cargo 结构测试、`clippy.toml`）。遵循 [ADR-0016](../architecture/adr/0016-harness-v3.md) 轻量化原则：只收编确定性强、误报低、可配正反样例验证的规则；依赖语义判断的问题留给 `reviewer`。

## 一、依赖方向与边界守卫（优先级最高，零误报）

| 规则 ID | 拦截问题 | 机械实现方案 | 载体 |
|---|---|---|---|
| `G-01` | Crate 依赖倒置（如 `tool-* -> approval-policy`、`security-redact` 引入 DB/HTTP、默认构建泄漏 `ts-rs`/`wdio`） | 由 Python `harness/bin/lib/rust_deps.py`（通过标准库 `tomllib` 解析全仓 `Cargo.toml` 与 `Cargo.lock`，零编译开销）计算默认生产依赖传递闭包并校验禁用矩阵、`[lints] workspace = true`、可选依赖隔离与核心 crate `#![forbid(unsafe_code)]`，随 `hx check arch` 在 `pre-commit` 与 CI `scope` 秒级执行；`agent-core` 零运行时/IO 另保留于 `crates/agent-core/tests/{manifest,layering}.rs` | `harness/bin/lib/rust_deps.py` + `hx check arch` |
| `G-02` | 前端同层模块循环依赖（如 `trace-steps.ts ↔ tool-presenters.tsx`） | 在 `src/test/layering.test.ts` 中解析 `src/` 静态运行时 `import`（忽略 `import type`）建有向图做 DFS 判环，零新增 npm 依赖；报出完整环路径 `A -> B -> A` 并附正反样例自检 | `src/test/layering.test.ts` |
| `G-03` | `src/types/` 混入前端运行态或窗口导航枚举，导致非关联 feature 反向耦合 | 拆分为 `src/types/ipc-*.ts`（纯后端 DTO，禁引用 React/UI/导航类型）与 `src/types/ui-*.ts`；在 `eslint.config.js` 的 `boundaries/elements` 拆分 `types-ipc`/`types-ui` 并约束 `services` 仅依赖 `types-ipc` | `eslint.config.js` + `src/test/layering.test.ts` |

## 二、模块体量与复杂度棘轮（防上帝文件 / 超级函数）

采用**棘轮（Ratchet）机制**：存量未拆完文件在 `harness/arch-baseline.json` 登记当前上限，只允许下降、禁止反弹，新文件走默认阈值。

| 规则 ID | 拦截问题 | 机械实现方案与推荐阈值 | 载体 |
|---|---|---|---|
| `G-04` | 单文件职责过重（如 1400–2400 行上帝模块）与超长内联测试 | `hx check arch` 扫描 `src/`、`crates/*/src/`、`src-tauri/src/` 生产有效行数（Rust 遇 `#[cfg(test)]` 屏蔽对应项，排除测试文件）：新文件硬上限 **650 行**（软告警 500 行），单文件内联 `#[cfg(test)]` 上限 **250 行**（`H-049`），存量超标文件按 `arch-baseline.json` 棘轮只减不增 | `harness/bin/lib/arch.py` + `harness/policy.json` |
| `G-05` | 单函数过度膨胀（如 988 行 `execute_turn`）与超长参数列表 | 根目录 `clippy.toml` 声明 `too-many-lines-threshold = 150`，并在根 `Cargo.toml` `[workspace.lints.clippy]` 启用 `too_many_lines = "warn"`，随日常 PR/本地 `cargo clippy --workspace --lib --bins -- -D warnings` 强制执行（全目标 `--all-targets` 由每日定时 CI 巡检兜底）；生产源码禁止新增 `#[allow(clippy::too_many_lines)]`（由 `hx check arch` + `arch-baseline.json` 棘轮锁死） | `Cargo.toml` + `clippy.toml` + `harness/bin/hx.py` |
| `G-06` | React 组件状态与 Props 爆炸（如 `App.tsx` 27 `useState` + 15 `useRef` + 28 props） | 自定义 ESLint 规则扫描 TSX 组件函数体与 `*Props` 接口：单组件 `useState <= 8`、`useRef <= 8`（兼容现有 `Dialog` 7 个 ref）、`Props` 字段 `<= 15`；超限强制下沉至自定义 hook 或分组对象，存量登记至 `arch-baseline.json` | `harness/eslint/arch-guard.js` + `eslint.config.js` |

## 三、唯一真相源与反复制守卫（防多套实现漂移）

| 规则 ID | 拦截问题 | 机械实现方案 | 载体 |
|---|---|---|---|
| `G-07` | 多套脱敏/路径沙箱/命令分析实现各自演化（全仓曾有 5 套脱敏、3 套 `denied_path_patterns`、2 套词法器） | Rust 结构测试（先去注释/字符串）按**底层扫描原语函数名**实施禁令：除 `crates/security-redact` 外禁止定义 `fn redact_sk_tokens`/`fn redact_prefixed_secret`/`fn redact_sensitive_text`/`fn is_secret_token_char`（允许 `storage-sqlite`/`dto` 写委托给 `security_redact` 的字段遍历薄包装）；除 `crates/workspace-sandbox` 外禁止定义 `fn strip_display_path`/`fn matches_inside_path_pattern`/`fn is_windows_drive_absolute`；除 `crates/command-guard` 外禁止定义 `fn has_unquoted_redirection_or_wildcard` | `src-tauri/tests/workspace_layering.rs` |
| `G-08` | 多协议 Provider 复制 HTTP 重试/SSE 切行导致行为漂移（如 Anthropic 中文吞字、501 重试分歧） | 结构测试断言所有 `crates/provider-*`（除 `provider-common`）的 `Cargo.toml` `[dependencies]` 必含 `provider-common`，且 `src/` 去注释源码中不得重定义 `fn is_retryable_status`/`fn parse_retry_after`/`fn backoff_delay`/`fn read_bounded_body`/`fn cancellable_sleep`/`fn normalize_model_id` | `src-tauri/tests/workspace_layering.rs` |
| `G-09` | 双端枚举/错误码失步、CSS 暗色变量/渐变漏防（`H-040`）与未声明语义颜色/字号类静默失效（`H-071`） | 1) 扩展 `ipc-golden-contract.test.ts`：遍历 `crates/agent-runtime/src/dto/**/*.rs` 以及 `src/types/**/*.ts`、`src/services/chat.ts`，全量映射全部 DTO 枚举与 `IPC_ERROR_CODES` 运行时集合并断言变体 100% 相等（含新增未登记枚举兜底）；2) 在 Python 门禁 `harness/bin/lib/css_guard.py`（由 `hx check arch` 调用，不走 JS ESLint）扫描 `src/**/*.css`，除白名单 `src/styles.css` `@utility composer-fade` 块内单条 `linear-gradient(` 外禁止出现渐变（覆盖 `H-040`）；3) `harness/eslint/unknown-color-guard.js` 接入 `design-guard.js`，动态提取 `src/styles.css` `@theme` 声明的 `--color-*` 与 `--text-*`，在明确类名上下文中拦截未声明颜色/字号类（如 `bg-surface-muted`、`border-border`、`text-sm`，覆盖 `H-071`） | `src/test/ipc-golden-contract.test.ts` + `harness/bin/lib/css_guard.py` + `harness/eslint/unknown-color-guard.js` |

## 四、反补丁（Anti-Band-Aid）与正确性守卫

| 规则 ID | 拦截问题 | 机械实现方案 | 载体 |
|---|---|---|---|
| `G-10` | React render 期无守卫同步 `setState` 与基础 UI 越界查业务 DOM | 1) 依托已接入的 `eslint-plugin-react-hooks` 官方规则拦截渲染期无条件/非派生 `setState`（不粗暴拦截 React 官方文档认可的 `if (prop !== prevProp)` 派生重置模式）；2) `arch-guard.js` 仅禁止 `src/lib/ui/` 中调用 `document.querySelector*` 查询除 `label[for=...]` 外（`select.tsx:116` 无障碍关联白名单）的外部全局 DOM（允许在组件自身 `ref.current.querySelector*` 内查询，兼容 `select.tsx:229` 与 `dialog.tsx:47`） | `eslint.config.js` + `harness/eslint/arch-guard.js` |
| `G-11` | 审批引擎与运行期豁免按内置工具名硬编码分支，阻断 M2 插件/MCP | 去注释源码结构测试同时扫描字面量（`"file_read"`/`"terminal_exec"` 等）与常量（`TOOL_FILE_*`/`TOOL_TERMINAL_EXEC`），精准限定作用域：`crates/approval-policy/src/` 全部生产代码，以及 `crates/agent-runtime/src/approval/` 中的运行期决策与会话豁免模块（`SessionApprovalStore`/`SessionApprovalHook`/`validate_always_upgrade`/`is_eligible_for_session_always`）；将读取冻结 IPC `BuiltinToolDefaultsDto` 构造默认规则的映射层隔离到独立装配函数作为唯一白名单位置 | `src-tauri/tests/{layering,workspace_layering}.rs` |
| `G-12` | 生产代码静默吞错（`let _ = fallible()`）与零散锁中毒忽略 | 各 workspace crate 根入口（`lib.rs`/`main.rs`）声明 `#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]`，随日常 `cargo clippy --workspace --lib --bins -- -D warnings` 对全部生产目标生效；最佳努力资源清理用显式具名 `agent_core::ignore_cleanup_err(res)`，锁中毒恢复用 `agent_core::{lock,read,write}_unpoisoned` | `crates/agent-core/src/sync.rs` + 各 crate 入口 + `Cargo.toml` |
| `G-13` | 测试体量失控、`tauri-mock` 双维护税与 `crates/` 重复 `Cargo.toml`/`forbid(unsafe_code)` 单测 | `harness/policy.json` `tests.budgets` 锁定 `*.test.tsx`（≤ 450 行及 3 项显式棘轮白名单）、`App*.test.tsx`（≤ 4 文件 / 450 行）、`src/test/tauri-mock/**`（≤ 2000 行且禁 `*tauri-mock*.test.*`）、`src-tauri/tests/**`（≤ 2953 行）、`e2e/*.spec.ts`（≤ 6 文件 / 单文件 ≤ 720 行 / 总计 ≤ 2950 行）；同检 `crates/` 非白名单手工读 `Cargo.toml` 或扫 `forbid(unsafe_code)` 测试，并将 `tool-fs`/`tool-terminal` 纳入 `rust_deps.py` `_FORBID_UNSAFE_CRATES` | `harness/bin/lib/test_guards.py` + `rust_deps.py` + `harness/policy.json` |
| `G-14` | 测试代码耦合 CSS 类名/非白名单 `data-*`、新增 `src/test/` `?raw` 文本扫源码及 E2E 琐碎样式断言 | ESLint 插件按测试域分别启用 `no-brittle-selectors`（`src/**/*.test.tsx`）、`no-raw-glob-source-scan`（`src/test/**/*.{ts,tsx}` 仅放行白名单 CSS 扫描）与 `no-trivial-e2e-css`（`e2e/**/*.ts` 禁 `cursor` 等非物理布局属性），正反样例锁在 `src/test/test-guard.test.ts` | `harness/eslint/test-guard.js` + `eslint.config.js` |
| `G-15` | 按钮绕过 `Button size` 档位手写高度/字号、受控输入外包魔法宽度（如 `max-w-[260px]`）、同横向条并排按钮高度混用、设置分组头实框按钮非 `md` / 标题间距漂移及跨区控件高矮错位（`H-069` / `H-070`） | 1) 共享分组壳原语 `src/shared/settings-group.tsx`（`SettingsGroup` / `SettingsSection`）锁定标题区 8px（`space-y-2`）间距与横向 `action` 槽；2) ESLint `design/control-rhythm`（`harness/eslint/control-rhythm-guard.js`）拦截 `<Button>` 省略 `size`（`rounded-full`/`rounded-none` 除外）、已设 `size` 的 `<Button>`/`<SegmentedControl>` 用 `className` 覆写高度/纵向内边距/字号、`SearchField`/`Select`/`TextField`/`DefaultModelPicker` 单子父容器非档位宽度、同横向 `flex` 容器或 `SettingsGroup`/`SettingsSection` `action` 槽并排按钮跨高度桶混用（20/24/28/32px）、以及分组头 `action` 槽内实框/实心按钮（`outline`/`ink`/`destructive`）非 `size="md"`，存量经 `arch-baseline.json#control_rhythm`、`hx check arch` 与 `design-guard.test.ts` 精确零僵尸棘轮锁紧；3) `e2e/layout-invariants.ts` 覆盖 `[data-settings-row]` 之外的全部可见输入/搜索/下拉框（高度、限宽档位与同行紧邻按钮等高），并新增设置页跨区实框按钮等高与分组头 8px 间距几何守卫（双向精确基线防反弹与防僵尸） | `src/shared/settings-group.tsx` + `harness/eslint/control-rhythm-guard.js` + `harness/bin/lib/arch.py` + `e2e/layout-invariants.ts` |

## 五、接入顺序与 `hx gate` 集成方式

新增守卫优先复用标准工具（`tomllib`/Clippy/ESLint）在真实仓库直接跑绿，**不再强制为每条规则或 CI 配置堆砌上百行正反合成元测试**，仅对核心通用解析器保留精简代表性用例：

1. **随重构批次直接落地的结构测试（零 harness 脚本改动，随 `cargo test`/`bun run test` 生效）**：`G-01`、`G-02`、`G-07`、`G-08`、`G-11` 分别在 `T-045`～`T-049` 中落地。
2. **独立 harness PR 接入静态门禁**：
   - 在 `harness/bin/lib/checks.py` 新增 `check_arch(policy)`（落地 `G-04` 文件行数棘轮与 `G-09` CSS 渐变检查），暴露 `hx check arch` 并接入 `hx gate --fast`。
   - 新增 `harness/eslint/arch-guard.js`（配 `src/test/arch-guard.test.ts` 正反用例）落地 `G-03`、`G-06`、`G-10`；新增 `harness/eslint/test-guard.js`（配 `src/test/test-guard.test.ts`）与 `harness/bin/lib/test_guards.py`（接入 `hx check tests`）落地 `G-13`、`G-14`。
   - 新增根目录 `clippy.toml` 与各 crate 根入口 `#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]`，随单遍 `rs-clippy` 落地 `G-05`、`G-12`。
3. **里程碑复盘校准**：每个里程碑结束收缩 `arch-baseline.json` 棘轮基线；连续两个里程碑零命中的规则评估精简。新增结构守卫须遵循 [测试策略](testing-strategy.md)——优先复用 Cargo 元数据、Clippy、ESLint 或单份共享入口，禁止跨 crate 复制词法器与元测试，也不以文本扫描锁死内部私有函数名。

## 六、边界：不适合程序化、保留给 `reviewer` 的审查项

以下问题强依赖领域语义，程序化会带来高误报或高维护成本，保留给 `reviewer`：
- **业务状态机伪造与哨兵设计**：如内核写空 Trace 哨兵供投影过滤、半途失败伪造 `ToolResult`、流式事件截胡改序等。
- **跨平台命令安全语义完备性**：Shell 词法绕过、PowerShell 与 POSIX 语义分歧、危险参数组合推理。
- **UI 启发式与测试约束力**：`use-stick-to-bottom` 滚动时序推演、跨组件像素耦合是否合理、删行变异后断言是否真实失败（按 `H-039` 评估定向变异测试）。
- **静默配置降级的业务合理性**：配置文件损坏时拒绝启动还是回退默认值取决于具体业务契约。
