---
status: todo
updated: 2026-12-06
task: T-045
---

# T-045 抽离安全脱敏与工作区沙箱原语 crate

## 目标

将通用脱敏引擎与工作区路径沙箱下沉为独立的零存储/零策略依赖基础 crate，彻底切断桌面壳对 SQLite 存储插件及 `tool-fs` 生产代码对审批策略引擎的反向依赖，并收口全仓多份重复实现，保持现有功能与全部测试断言零回归。

## 范围

- 做：
  - 新增 `crates/security-redact/`（仅依赖 `serde`/`serde_json`，零 `agent-core`/DB/Tauri 依赖）：
    - 迁入 `crates/storage-sqlite/src/redact.rs` 的全部通用文本/URL/JSON/PEM/多行引号脱敏原语，并补齐含内嵌 `.` 的 `sk-` 令牌识别（仅前后均为令牌字符时视作令牌一部分，不吞句末英文句号，与三协议口径对齐）；
    - 迁入跨行流式脱敏状态机 `ToolOutputLineRedactor<K: Eq + Hash>`（含 `MAX_STREAM_LINE_BYTES` / `OVERLONG_LINE_PLACEHOLDER`）。
  - 接入 `security-redact`：
    - `storage-sqlite` 改为依赖 `security-redact`，保留面向 `agent-core` 结构（`TraceToolRecord`/`ToolOutput`）的薄字段遍历包装（`redact_tool_records`/`redact_tool_output`）供数据库落盘与既有 `storage_sqlite.rs` 测试使用；
    - `src-tauri/src/stream_redact.rs` 改为绑定 `agent_core::ToolOutputChannel` 的薄适配封装（委托 `security_redact::ToolOutputLineRedactor`），`src-tauri/tests/stream_redact.rs` 同步更新对 `security_redact` 的结构断言（断言只增不减），同时在 `crates/security-redact/tests/` 新增核心结构测试；
    - `src-tauri/src/dto.rs` 直接遍历 `ToolOutput.content` 调用 `security_redact::{redact_text, redact_url}`，彻底删除 `dto.rs` 中重复的 255 行手写 `fn redact_sensitive_text` 与辅助扫描器定义，改为 `pub use security_redact::redact_text as redact_sensitive_text;` 保持对外符号重导出（并确保所有既有测试模式由 `security_redact` 完整覆盖）；`src-tauri/src/session_projection.rs` 切换至 `security_redact`。
  - 新增 `crates/workspace-sandbox/`（零 `agent-core`/`approval-policy`/DB/Tauri 依赖）：
    - 迁入 `crates/approval-policy/src/{path,matcher}.rs` 的跨平台路径分类、Windows `\\?\` 剥离、`WorkspacePathValidator`、glob `matcher`、`strip_display_path` 与统一的 `denied_path_patterns` 校验器；
    - 提供独立错误类型 `SandboxError`（由 `approval-policy::PolicyError` 经 `From` 转换）；
    - 统一 `workspace.rs` 与 `path.rs` 的校验口径：纯空白路径归入 `PathViolation::EmptyPath`，含控制字符路径归入新增 `PathViolation::ControlChar` 且 `is_hard_deny() == true`。
  - 接入 `workspace-sandbox`：
    - `approval-policy`、`tool-fs`、`tool-terminal`、`src-tauri/src/workspace.rs` 统一切换至 `workspace-sandbox`，删除 `tool-fs/src/sandbox.rs`、`tool-terminal/src/config.rs`、`src-tauri/src/workspace.rs` 中重复的路径分类与 `denied_path_patterns` 匹配代码；
    - `crates/tool-fs` 错误类型切换为 `SandboxError`（同步更新 `src-tauri/src/approval.rs` 调用点）；将 `fs_path_tool_specs()` 的构造临时迁入 `src-tauri/src/approval.rs`（直到 `T-047` 由 `Tool::policy_metadata()` 替代；`crates/tool-fs/tests/runtime_integration.rs` 内联测试用 spec 保持断言不变）；从 `crates/tool-fs/Cargo.toml` 的 `[dependencies]` 移除 `approval-policy`（仅在 `[dev-dependencies]` 保留供既有联合集成测试 `runtime_integration.rs` 编译，确保零断言删减）。
  - 新增带正/负向样例自检（`ADR-0003`）的结构测试（对应 [mechanical-guards.md](../quality/mechanical-guards.md) `G-01`、`G-07`）：
    - 锁定 `security-redact` 与 `workspace-sandbox` 的生产依赖（`[dependencies]` 含 `[target.*.dependencies]`，排除 `[dev-dependencies]`/`[build-dependencies]`）闭包零 `agent-core`/DB/HTTP/Tauri/审批策略；
    - 锁定 `tool-fs` 生产依赖（含 `[target.*.dependencies]`）闭包与 `src/` 去注释源码零 `approval-policy`；
    - 锁定 `src-tauri/src/` 除 `lib.rs` 外（去注释源码）不出现 `storage_sqlite::`；
    - 锁定除 `security-redact` / `workspace-sandbox` 外不再重定义底层字符脱敏扫描器与路径分类/禁用模式匹配函数。
  - 同步更新 `docs/architecture/overview.md` 的 workspace 目录与依赖约束说明。
- 不做：
  - 不修改 SQLite Schema v4、`Storage` SPI、IPC 黄金契约或任何前端代码。
  - 不修改三个模型协议 crate（留待 `T-046` 接入 `security-redact`）。
  - 不修改 `approval-policy/src/command.rs` 与 `tool-terminal` 的命令校验依赖（留待 `T-047` 抽离 `command-guard`）。

## 行为规格

- 给定含 API 密钥（含 `sk-proj.secret123` 内嵌点号、句末 `sk-123456.` 保留句号、Bearer、`x-api-key`、JSON/KV/URL 凭据、多行 PEM、跨分片未闭合引号）的文本或增量流，当经 `security_redact` 处理时，密钥全部被擦除为 `[REDACTED]` 且不破坏正常标点与周边中文。
- 给定空串、纯空白 `"   "`、含 `\n`/`\x1b` 控制字符、Windows `\\?\`、驱动器相对路径、UNC、设备路径、符号链接逃逸或命中 `denied_path_patterns` 的路径，当经 `workspace_sandbox` 与所有调用方校验时，纯空白返回 `EmptyPath`、控制字符返回 `ControlChar`（均为 `is_hard_deny() == true`），各调用方判定一致。
- 给定任意违规样例（如向 `tool-fs` 生产依赖添加 `approval-policy`、在 `src-tauri/src/dto.rs` 写入 `storage_sqlite::`、在 `security-redact` 外定义 `fn redact_sk_tokens`），结构测试先证明违规样例必败，再断言当前真仓全部通过。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `security-redact`、`workspace-sandbox` 单元测试（含内嵌点号 `sk-`、纯空白/控制字符硬拒绝）及 `G-01`/`G-07` 正反样例结构测试通过，全工作区既有测试零断言减少且全绿 | `cargo fmt --all -- --check; cargo clippy --workspace --all-targets -- -D warnings; cargo test --workspace` |
| A2 | 全量门禁（含 slop、tests 完整性、docs）通过 | `python harness/bin/hx.py gate` |

## 设计要点

- 架构依据：[ADR-0020](../architecture/adr/0020-architecture-boundaries-and-primitives-extraction.md) 第 1 节。
- `crates/workspace-sandbox` 统一提供 `check_denied_path_patterns` 与 `strip_display_path`；`terminal_exec` 缺省 `cwd` 时与 `approval-policy` 对 `workspace_root` 本身的禁用模式检查保持一致且由单测锁定。

## 待澄清

无。
