---
status: todo
updated: 2026-12-06
task: T-047
---

# T-047 Tool 策略元数据与 approval-policy 拆分

## 目标

让 `agent_core::Tool` 声明式暴露参数策略元数据，解除审批策略与桌面壳对 5 个内置工具名和参数键的硬编码锁死，将 2,420 行生产代码的 `approval-policy/src/command.rs` 拆分为清晰子模块，并收编宿主层的 Windows 词法防绕过补丁。

## 范围

- 做：
  - 在 `crates/agent-core/src/spi.rs` 为 `Tool` trait 新增带默认实现的方法 `fn policy_metadata(&self) -> ToolPolicyMetadata`（及数据结构 `ToolPolicyMetadata`、`PathArgSpec`、`PathArgAccess`、`CommandArgSpec`、`SessionAlwaysScope`），零运行时依赖且默认返回空元数据（保持现有 mock/自定义 `Tool` 实现兼容编译）。
  - `tool-fs`（4 个文件工具）与 `tool-terminal`（`terminal_exec`）实现 `policy_metadata()`，直接声明路径参数、命令参数与会话“始终允许”作用域。
  - `approval-policy` 新增从 `&[Arc<dyn Tool>]` 或 `ToolPolicyMetadata` 注册工具的能力（优先读取工具自声明元数据，不再依赖默认猜键补丁），移除 `src-tauri/src/approval.rs` 中 `inspect_default_command_keys = false` 补丁及对 `TOOL_FILE_*`/`TOOL_TERMINAL_EXEC` 硬编码二分的“始终允许”判断；放开 `policy_config.rs` 中自定义规则工具名校验以支持合法插件工具名（同时保持内置 5 工具默认策略与既有测试行为不变）。
  - 将 `crates/approval-policy/src/command.rs` 拆分为 `command/mod.rs`、`command/lexer.rs`（语句/管道/引号词法切分）、`command/unwrap.rs`（包装器与内联脚本解包）、`command/baseline.rs`（7 类高危基线规则引擎），并将 `src-tauri/src/approval.rs` 中的跨平台 `has_unquoted_redirection_or_wildcard_for` 与 `SafeCommandPrefix` 分类收编进 `approval-policy::command` 统一维护。
  - 修复 `command.rs` 中已确认的局部缺陷：`chmod --reference=x /` 误跳目标路径、危险删除目录表与系统根目录表不同步、`check_windows_del_command` 与 `check_windows_rd_command` 代码重复。
  - 切断 `crates/tool-terminal` 对 `approval-policy` 的反向依赖（`tool-terminal` 仅依赖 `agent-core` 与 `workspace-sandbox`，若其内部需复用平台校验逻辑均从 `workspace-sandbox` 获取）。
  - 新增结构测试（对应 [mechanical-guards.md](../quality/mechanical-guards.md) `G-01`、`G-11`）：锁定 `tool-terminal` 不依赖 `approval-policy`，`approval-policy/src/` 与 `src-tauri/src/approval.rs` 核心审批判断不按具体内置工具名硬编码分支。
- 不做：
  - 不改动 IPC 黄金契约、SQLite Schema v4 或前端代码。
  - 不削弱任何现有高危命令基线、工作区越界或 Windows 防绕过测试。

## 行为规格

- 给定任意自定义工具实现 `Tool::policy_metadata()` 声明路径参数 `file`（或无路径参数的纯计算/API 工具声明 `SessionAlwaysScope::ToolName`），当注册到 `ApprovalPolicyEngine` 与 `SessionApprovalStore` 时，策略引擎按声明校验 `file` 路径边界，且支持在非高危场景下通过“会话始终允许”放行，无需修改 `approval-policy` 或 `src-tauri` 源码。
- 给定 `chmod --reference=ref.txt /`，当经高危命令基线分析时，正确识别目标 `/` 并拦截。
- 给定 Windows 与 POSIX 下的重定向、通配符、反斜杠转义、引号闭合命令，当经 `approval_policy::command` 分析与安全前缀白名单分类时，与原宿主行为完全一致且双侧共享同一词法实现。
- 给定 `crates/tool-terminal/Cargo.toml`，当运行依赖闭包结构测试时，其传递依赖中不包含 `approval-policy`。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `agent-core`、`approval-policy`、`tool-fs`、`tool-terminal`、`src-tauri` 全部原有与新增测试（含自定义元数据工具审批、`chmod --reference` 拦截与依赖结构测试）全绿 | `cargo fmt --all -- --check; cargo clippy --workspace --all-targets -- -D warnings; cargo test --workspace` |
| A2 | 全量门禁通过 | `python harness/bin/hx.py gate` |

## 设计要点

- 架构依据：[ADR-0020](../architecture/adr/0020-architecture-boundaries-and-primitives-extraction.md) 第 3 节。
- `crates/tool-terminal/src/lib.rs` 此前引用 `approval_policy::CommandToolSpec` 与 `CommandAnalyzer` 的路径须提前核查：终端执行期若需二次防御校验，需评估是否仅保留在 `approval-policy` Hook 还是把最小安全命令结构放进独立层，避免引入新的循环依赖。

## 待澄清

无。
