---
status: active
updated: 2026-12-13
---

# 可程序化架构与代码质量约束清单（Harness 接入指南）

本文档沉淀 M1 收尾代码审计中**可通过程序机械拦截**的架构与质量规则，供接入 `harness/`（`hx.py`、ESLint、Cargo 结构测试、`clippy.toml`）。遵循 [ADR-0016](../architecture/adr/0016-harness-v3.md) 轻量化原则：只收编确定性强、误报低、可配正反样例验证的规则；依赖语义判断的问题留给 `reviewer`。

## 一、依赖方向与边界守卫（优先级最高，零误报）

| 规则 ID | 拦截问题 | 机械实现方案 | 载体 |
|---|---|---|---|
| `G-01` | Crate 依赖倒置（如 `tool-* -> approval-policy`、`src-tauri` 业务层直引 `storage-sqlite`、`security-redact` 引入 DB/HTTP） | 1) 解析各内部 crate `Cargo.toml` 的全部生产依赖（同时采集 `[dependencies]` 与 `[target.*.dependencies]`，仅排除 `[dev-dependencies]` 与 `[build-dependencies]`，与 `crates/agent-core/tests/manifest.rs` 口径一致）计算传递闭包，按显式白名单矩阵断言：`agent-core` 保持 `Cargo.lock` 全闭包零运行时/IO；`security-redact`/`workspace-sandbox`/`command-guard` 零 `agent-core`/DB/HTTP/Tauri；`tool-fs`/`tool-terminal` 生产依赖闭包不含 `approval-policy`；`src-tauri` 允许依赖 `provider-common` 复用常量；2) 复用 `layering.rs` 的 `code_only` 分词器先去除注释与字符串字面量，再断言 `src-tauri/src/` 除 `lib.rs` 外禁止出现 `storage_sqlite::`（避免误报 `runtime.rs:291` 文档注释） | `crates/agent-core/tests/layering.rs`、`src-tauri/tests/{layering,workspace_layering}.rs` |
| `G-02` | 前端同层模块循环依赖（如 `trace-steps.ts ↔ tool-presenters.tsx`） | 在 `src/test/layering.test.ts` 中解析 `src/` 静态运行时 `import`（忽略 `import type`）建有向图做 DFS 判环，零新增 npm 依赖；报出完整环路径 `A -> B -> A` 并附正反样例自检 | `src/test/layering.test.ts` |
| `G-03` | `src/types/` 混入前端运行态或窗口导航枚举，导致非关联 feature 反向耦合 | 拆分为 `src/types/ipc-*.ts`（纯后端 DTO，禁引用 React/UI/导航类型）与 `src/types/ui-*.ts`；在 `eslint.config.js` 的 `boundaries/elements` 拆分 `types-ipc`/`types-ui` 并约束 `services` 仅依赖 `types-ipc` | `eslint.config.js` + `src/test/layering.test.ts` |

## 二、模块体量与复杂度棘轮（防上帝文件 / 超级函数）

采用**棘轮（Ratchet）机制**：存量未拆完文件在 `harness/arch-baseline.json` 登记当前上限，只允许下降、禁止反弹，新文件走默认阈值。

| 规则 ID | 拦截问题 | 机械实现方案与推荐阈值 | 载体 |
|---|---|---|---|
| `G-04` | 单文件职责过重（如 1400–2400 行上帝模块）与超长内联测试 | `hx check arch` 扫描 `src/`、`crates/*/src/`、`src-tauri/src/` 生产有效行数（Rust 遇 `#[cfg(test)]` 屏蔽对应项，排除测试文件）：新文件硬上限 **650 行**（软告警 500 行），单文件内联 `#[cfg(test)]` 上限 **250 行**（`H-049`），存量超标文件按 `arch-baseline.json` 棘轮只减不增 | `harness/bin/lib/arch.py` + `harness/policy.json` |
| `G-05` | 单函数过度膨胀（如 988 行 `execute_turn`）与超长参数列表 | 根目录 `clippy.toml` 声明 `too-many-lines-threshold = 150`，并在根 `Cargo.toml` `[workspace.lints.clippy]` 启用 `too_many_lines = "warn"`，随单遍 `cargo clippy --workspace --all-targets -- -D warnings` 强制执行；生产源码禁止新增 `#[allow(clippy::too_many_lines)]`（由 `hx check arch` + `arch-baseline.json` 棘轮锁死），仅存量长测试模块按测试域放行 | `Cargo.toml` + `clippy.toml` + `harness/bin/hx.py` |
| `G-06` | React 组件状态与 Props 爆炸（如 `App.tsx` 27 `useState` + 15 `useRef` + 28 props） | 自定义 ESLint 规则扫描 TSX 组件函数体与 `*Props` 接口：单组件 `useState <= 8`、`useRef <= 8`（兼容现有 `Dialog` 7 个 ref）、`Props` 字段 `<= 15`；超限强制下沉至自定义 hook 或分组对象，存量登记至 `arch-baseline.json` | `harness/eslint/arch-guard.js` + `eslint.config.js` |

## 三、唯一真相源与反复制守卫（防多套实现漂移）

| 规则 ID | 拦截问题 | 机械实现方案 | 载体 |
|---|---|---|---|
| `G-07` | 多套脱敏/路径沙箱/命令分析实现各自演化（全仓曾有 5 套脱敏、3 套 `denied_path_patterns`、2 套词法器） | Rust 结构测试（先去注释/字符串）按**底层扫描原语函数名**实施禁令：除 `crates/security-redact` 外禁止定义 `fn redact_sk_tokens`/`fn redact_prefixed_secret`/`fn redact_sensitive_text`/`fn is_secret_token_char`（允许 `storage-sqlite`/`dto` 写委托给 `security_redact` 的字段遍历薄包装）；除 `crates/workspace-sandbox` 外禁止定义 `fn strip_display_path`/`fn matches_inside_path_pattern`/`fn is_windows_drive_absolute`；除 `crates/command-guard` 外禁止定义 `fn has_unquoted_redirection_or_wildcard` | `src-tauri/tests/workspace_layering.rs` |
| `G-08` | 多协议 Provider 复制 HTTP 重试/SSE 切行导致行为漂移（如 Anthropic 中文吞字、501 重试分歧） | 结构测试断言所有 `crates/provider-*`（除 `provider-common`）的 `Cargo.toml` `[dependencies]` 必含 `provider-common`，且 `src/` 去注释源码中不得重定义 `fn is_retryable_status`/`fn parse_retry_after`/`fn backoff_delay`/`fn read_bounded_body`/`fn cancellable_sleep`/`fn normalize_model_id` | `src-tauri/tests/workspace_layering.rs` |
| `G-09` | 双端枚举/错误码失步与 CSS 暗色变量/渐变漏防（含 `H-040`） | 1) 扩展 `ipc-golden-contract.test.ts`：遍历 `crates/agent-runtime/src/dto/**/*.rs` 以及 `src/types/**/*.ts`、`src/services/chat.ts`，全量映射全部 24 个 DTO 枚举与 `IPC_ERROR_CODES` 运行时集合并断言变体 100% 相等（含新增未登记枚举兜底）；2) 在 Python 门禁 `harness/bin/lib/css_guard.py`（由 `hx check arch` 调用，不走 JS ESLint）扫描 `src/**/*.css`，除白名单 `src/styles.css` `@utility composer-fade` 块内单条 `linear-gradient(` 外禁止出现渐变（覆盖 `H-040`） | `src/test/ipc-golden-contract.test.ts` + `harness/bin/lib/css_guard.py` |

## 四、反补丁（Anti-Band-Aid）与正确性守卫

| 规则 ID | 拦截问题 | 机械实现方案 | 载体 |
|---|---|---|---|
| `G-10` | React render 期无守卫同步 `setState` 与基础 UI 越界查业务 DOM | 1) 依托已接入的 `eslint-plugin-react-hooks` 官方规则拦截渲染期无条件/非派生 `setState`（不粗暴拦截 React 官方文档认可的 `if (prop !== prevProp)` 派生重置模式）；2) `arch-guard.js` 仅禁止 `src/lib/ui/` 中调用 `document.querySelector*` 查询除 `label[for=...]` 外（`select.tsx:116` 无障碍关联白名单）的外部全局 DOM（允许在组件自身 `ref.current.querySelector*` 内查询，兼容 `select.tsx:229` 与 `dialog.tsx:47`） | `eslint.config.js` + `harness/eslint/arch-guard.js` |
| `G-11` | 审批引擎与运行期豁免按内置工具名硬编码分支，阻断 M2 插件/MCP | 去注释源码结构测试同时扫描字面量（`"file_read"`/`"terminal_exec"` 等）与常量（`TOOL_FILE_*`/`TOOL_TERMINAL_EXEC`），精准限定作用域：`crates/approval-policy/src/` 全部生产代码，以及 `crates/agent-runtime/src/approval/` 中的运行期决策与会话豁免模块（`SessionApprovalStore`/`SessionApprovalHook`/`validate_always_upgrade`/`is_eligible_for_session_always`）；将读取冻结 IPC `BuiltinToolDefaultsDto` 构造默认规则的映射层隔离到独立装配函数作为唯一白名单位置 | `src-tauri/tests/{layering,workspace_layering}.rs` |
| `G-12` | 生产代码静默吞错（`let _ = fallible()`）与零散锁中毒忽略 | 各 workspace crate 根入口（`lib.rs`/`main.rs`）声明 `#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]`（由 `workspace_layering.rs` 锁死全覆盖），随单遍 `cargo clippy --workspace --all-targets -- -D warnings` 仅对生产目标生效（`src-tauri/src/commands.rs` 仅豁免 Tauri 宏展开并由 `layering.rs` 锁死零手写 `let _ =`）；最佳努力资源清理改为显式具名 `agent_core::ignore_cleanup_err(res)`；`unwrap_or_else(\|p\| p.into_inner())` 收敛为 `agent_core::{lock,read,write}_unpoisoned` 并由 `workspace_layering.rs` 禁止散落写法 | `crates/agent-core/src/sync.rs` + 各 crate 入口 + `src-tauri/tests/{layering,workspace_layering}.rs` |

## 五、接入顺序与 `hx gate` 集成方式

所有新增守卫均须附带正/负向样例测试（符合 `ADR-0003` 先证明拦得住再断言真仓干净）：

1. **随重构批次直接落地的结构测试（零 harness 脚本改动，随 `cargo test`/`bun run test` 生效）**：`G-01`、`G-02`、`G-07`、`G-08`、`G-11` 分别在 `T-045`～`T-049` 中落地。
2. **独立 harness PR 接入静态门禁**：
   - 在 `harness/bin/lib/checks.py` 新增 `check_arch(policy)`（落地 `G-04` 文件行数棘轮与 `G-09` CSS 渐变检查），暴露 `hx check arch` 并接入 `hx gate --fast`。
   - 新增 `harness/eslint/arch-guard.js` 并配 `src/test/arch-guard.test.ts` 正反用例，落地 `G-03`、`G-06`、`G-10`。
   - 新增根目录 `clippy.toml` 与各 crate 根入口 `#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]`，随单遍 `rs-clippy` 落地 `G-05`、`G-12`。
3. **里程碑复盘校准**：每个里程碑结束收缩 `arch-baseline.json` 棘轮基线；连续两个里程碑零命中的规则评估精简。新增结构守卫须遵循 [测试策略](testing-strategy.md)——优先复用 Cargo 元数据、Clippy、ESLint 或单份共享入口，禁止跨 crate 复制词法器与元测试，也不以文本扫描锁死内部私有函数名。

## 六、边界：不适合程序化、保留给 `reviewer` 的审查项

以下问题强依赖领域语义，程序化会带来高误报或高维护成本，保留给 `reviewer`：
- **业务状态机伪造与哨兵设计**：如内核写空 Trace 哨兵供投影过滤、半途失败伪造 `ToolResult`、流式事件截胡改序等。
- **跨平台命令安全语义完备性**：Shell 词法绕过、PowerShell 与 POSIX 语义分歧、危险参数组合推理。
- **UI 启发式与测试约束力**：`use-stick-to-bottom` 滚动时序推演、跨组件像素耦合是否合理、删行变异后断言是否真实失败（按 `H-039` 评估定向变异测试）。
- **静默配置降级的业务合理性**：配置文件损坏时拒绝启动还是回退默认值取决于具体业务契约。
