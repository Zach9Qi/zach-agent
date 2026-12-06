---
status: active
updated: 2026-12-06
---

# 可程序化架构与代码质量约束清单（Harness 接入指南）

本文档沉淀 M1 收尾代码审计中**可通过程序机械拦截**的架构与质量规则，供直接接入 `harness/`（`hx.py`、ESLint、Cargo 结构测试、`clippy.toml`）。设计遵循 [ADR-0016](../architecture/adr/0016-harness-v3.md) 轻量化原则：只收编确定性强、误报低、修错成本可测的规则；无法机械化的语义问题留给 `reviewer`。

## 一、依赖方向与边界守卫（优先级最高，零误报）

| 规则 ID | 拦截问题 | 机械实现方案 | 载体 |
|---|---|---|---|
| `G-01` | Crate 依赖倒置（如 `tool-* -> approval-policy`、`src-tauri` 业务层直引 `storage-sqlite` 脱敏、`security-redact` 引入 DB/HTTP） | 在工作区集成测试中解析 `Cargo.toml` 与 `Cargo.lock`，按**显式允许依赖矩阵**断言每个内部 crate 的直接与传递依赖闭包；源码 token 扫描锁定 `src-tauri/src/` 除装配入口 `lib.rs` 外禁止出现 `storage_sqlite::` | `crates/agent-core/tests/layering.rs` 与 `src-tauri/tests/layering.rs` |
| `G-02` | 前端同层模块循环依赖（如 `trace-steps.ts ↔ tool-presenters.tsx`） | 在 `src/test/layering.test.ts` 中基于 TypeScript 静态 `import`（忽略 `import type`）构建 `src/` 有向图做 DFS 判环，零新增 npm 依赖；报出完整环路径 `A -> B -> A` | `src/test/layering.test.ts` |
| `G-03` | `src/types/` 混入前端运行态或窗口导航枚举，导致非关联 feature 反向耦合 | 细分 `src/types/ipc-*.ts`（仅允许纯后端 DTO 声明，禁止 import React/视图类型）与 `src/types/ui-*.ts`；在 `eslint.config.js` 的 `boundaries/elements` 拆分两类 element 并约束 `services` 仅依赖 `types-ipc` | `eslint.config.js` + `src/test/layering.test.ts` |

## 二、模块体量与复杂度棘轮（防上帝文件 / 超级函数）

采用**棘轮（Ratchet）机制**：对存量尚未拆完的文件在 `harness/arch-baseline.json` 登记当前上限，只允许下降、禁止反弹，新文件一律走默认阈值。

| 规则 ID | 拦截问题 | 机械实现方案与推荐阈值 | 载体 |
|---|---|---|---|
| `G-04` | 单文件职责过重（如 1400–2400 行上帝模块） | `hx check arch` 扫描 `src/`、`crates/*/src/`、`src-tauri/src/` 生产代码有效行数（Rust 遇到顶层 `#[cfg(test)]` 停止计行，排除测试文件）：新文件硬上限 **650 行**（软告警 500 行），存量超标文件按基线棘轮只减不增 | `harness/bin/lib/checks.py` + `harness/policy.json` |
| `G-05` | 单函数过度膨胀（如 988 行 `execute_turn`）与超长参数列表 | 根目录新增 `clippy.toml`：设 `too-many-lines-threshold = 150`、`too-many-arguments-threshold = 7`、`cognitive-complexity-threshold = 30`，并在 workspace lint 启用 `too_many_lines = "warn"`（CI 下 `-D warnings` 转报错）；禁止未经登记的 `#[allow(clippy::too_many_*)]` | `clippy.toml` + `Cargo.toml` |
| `G-06` | React 组件状态与 Props 爆炸（如 `App.tsx` 27 `useState` + 15 `useRef` + 28 props） | 自定义 ESLint 规则扫描 TSX 组件函数体与 `*Props` 接口：单组件 `useState <= 8`、`useRef <= 6`、`Props` 字段 `<= 15`；超限强制下沉至自定义 hook 或分组对象 | `harness/eslint/arch-guard.js` + `eslint.config.js` |

## 三、唯一真相源与反复制守卫（防多套实现漂移）

| 规则 ID | 拦截问题 | 机械实现方案 | 载体 |
|---|---|---|---|
| `G-07` | 多套脱敏/路径沙箱实现各自演化（全仓曾出现 5 套脱敏、3 套 `denied_path_patterns`） | Rust 结构测试对非归属 crate 的源码做函数名与关键模式禁令扫描：除 `crates/security-redact` 外禁止定义 `fn redact_*` 脱敏扫描器；除 `crates/workspace-sandbox` 外禁止定义 `strip_display_path`、`matches_inside_path_pattern`、`is_windows_drive_absolute` | `crates/security-redact/tests/` + `crates/workspace-sandbox/tests/` |
| `G-08` | 多协议 Provider 复制 HTTP 重试/SSE 切行导致行为漂移（如 Anthropic 中文吞字、501 重试分歧） | 结构测试断言所有 `crates/provider-*`（除 `provider-common`）的 `Cargo.toml` 必须依赖 `provider-common`，且各自 `src/` 内不得重定义 `fn is_retryable_status`、`fn parse_retry_after`、`fn backoff_delay`、`fn read_bounded_body`、`fn cancellable_sleep`、`fn normalize_model_id` | `crates/provider-common/tests/layering.rs` |
| `G-09` | 双端枚举/错误码/工具表手写失步与 CSS 暗色变量/渐变漏防（含 `H-040`） | 1) 扩展 `session-ipc-golden` 结构测试：从 Rust `dto.rs` 与 TS `types/chat.ts`、`services/chat.ts` 静态抽取 `IpcErrorCode`、`ProtocolKind`、`ReasoningEffort` 变体集合断言 100% 相等；2) `design-guard` 增补 CSS 检查，拦截 `src/**/*.css` 中除白名单 `@utility` 外的所有 `gradient(`（解决 `H-040`） | `src/test/ipc-golden-contract.test.ts` + `harness/eslint/design-guard.js` |

## 四、反补丁（Anti-Band-Aid）与正确性守卫

| 规则 ID | 拦截问题 | 机械实现方案 | 载体 |
|---|---|---|---|
| `G-10` | React render 期同步 `setState` 补丁、基础 UI 越界查 DOM | 1) 启用 `eslint-plugin-react-hooks` 渲染期 `setState` 规则（或在 `arch-guard.js` 拦截组件顶层分支直接调用 `set[A-Z]*`）；2) `arch-guard.js` 禁止 `src/lib/ui/` 内调用 `document.querySelector` / `querySelectorAll` 查询外部业务 DOM | `eslint.config.js` + `harness/eslint/arch-guard.js` |
| `G-11` | 策略/审批层按内置工具名字符串硬编码分支，阻断插件扩展 | 结构测试扫描 `crates/approval-policy/src/` 与 `src-tauri/src/approval.rs` 生产代码，禁止出现 `"file_read"`、`"file_write"`、`"file_edit"`、`"file_list"`、`"terminal_exec"` 字面量分支（改为读取 `Tool::policy_metadata()`）；前端 `tool-presenters` 除外（仅做展示注册表） | `crates/approval-policy/tests/` + `src-tauri/tests/layering.rs` |
| `G-12` | 生产代码静默吞错（`let _ = ...`）与无边界 `unwrap_or_default` 回退 | `Cargo.toml` workspace clippy 启用 `let_underscore_must_use = "deny"`，封死 `let _ = append_messages(...)` 等忽略 `Result` 写法；`hx check slop` 增规则：生产 Rust 代码中 `unwrap_or_else(|p| p.into_inner())` 需封装为统一 helper（`lock_unpoisoned`）便于审计 | `Cargo.toml` + `harness/policy.json` |

## 五、接入顺序与 `hx gate` 集成方式

建议按以下 3 步将上述规则分批并入 harness（每次新增规则均配正反用例，符合 `ADR-0003` 先证明拦得住再断言仓库干净的惯例）：

1. **随重构同步落地的结构测试（零外部工具改动，立刻生效）**：`G-01`、`G-02`、`G-07`、`G-08`、`G-11` 直接写在对应 crate 的 `tests/layering.rs` 与 `src/test/layering.test.ts`，自动随 `cargo test` 和 `bun run test` 执行。
2. **独立 harness PR 接入静态门禁**：
   - 在 `harness/bin/lib/checks.py` 新增 `check_arch(policy)`，在 `hx.py` 暴露 `hx check arch` 并加入 `cmd_gate` 的 `--fast` 序列，落地 `G-04`（配 `harness/arch-baseline.json` 棘轮）。
   - 新增 `harness/eslint/arch-guard.js` 并配 `src/test/arch-guard.test.ts` 正反测试，落地 `G-03`、`G-06`、`G-09(CSS)`、`G-10`。
   - 新增根目录 `clippy.toml` 与 workspace clippy lints，落地 `G-05`、`G-12`。
3. **里程碑复盘校准**：每个里程碑结束检查 `arch-baseline.json` 与豁免清单，清理已收敛条目；连续两个里程碑零命中的规则评估精简，防止规则膨胀。

## 六、边界：不适合程序化、保留给 `reviewer` 的审查项

以下问题依赖领域语义，强行写正则或 AST 规则会产生高误报与高维护成本，仍交由 `reviewer` 静态审查把关：

- **业务语义伪造与哨兵设计**：例如内核写空 Trace 哨兵供投影过滤、半途失败伪造 `ToolResult`、流式事件截胡改序等状态机设计取舍。
- **跨平台命令安全语义完备性**：Shell 词法绕过、Windows `cmd.exe` vs POSIX 语义分歧、危险命令参数组合推理。
- **UI 启发式与测试约束力**：`use-stick-to-bottom` 滚动时序推演、布局像素跨组件耦合是否合理、删除关键分支后断言是否真实失败（按 `H-039` 评估定向变异测试）。
- **静默配置降级的业务合理性**：配置文件损坏时该拒绝启动还是回退默认值，取决于具体业务契约。
