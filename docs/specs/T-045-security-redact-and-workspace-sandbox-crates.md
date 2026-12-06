---
status: todo
updated: 2026-12-06
task: T-045
---

# T-045 抽离安全脱敏与工作区沙箱原语 crate

## 目标

将通用脱敏引擎与工作区路径沙箱下沉为独立的零存储/零策略依赖基础 crate，彻底切断桌面壳对 SQLite 存储插件及内置工具对审批策略引擎的反向依赖，并收口全仓多份重复实现，保持现有功能零回归。

## 范围

- 做：
  - 新增 `crates/security-redact/`（仅依赖 `serde`/`serde_json`）：迁入 `crates/storage-sqlite/src/redact.rs` 全部脱敏能力与 `src-tauri/src/stream_redact.rs` 的跨行流式脱敏状态机 `ToolOutputLineRedactor`（含 `MAX_STREAM_LINE_BYTES` / `OVERLONG_LINE_PLACEHOLDER`）。
  - `storage-sqlite` 改为依赖 `security-redact`（对内直接使用，保留供外部既有测试编译的最小 re-export 或同步切换 `src-tauri` 全部业务引用）；`src-tauri/src/{dto,stream_redact,session_projection}.rs` 全部切换至 `security_redact`，删除 `src-tauri/src/dto.rs` 中重复的 255 行手写 `redact_sensitive_text`（由 `security_redact::redact_text` 统一覆盖并保留对缺失模式的补全）。
  - 新增 `crates/workspace-sandbox/`（零 `approval-policy`/DB/Tauri 依赖）：迁入 `crates/approval-policy/src/{path,matcher}.rs` 的跨平台路径分类、Windows `\\?\` 剥离、`WorkspacePathValidator`、glob 匹配以及统一的 `denied_path_patterns` 校验器与 `strip_display_path`；统一 `workspace.rs` 与 `path.rs` 对纯空白与控制字符的拦截口径。
  - `approval-policy`、`tool-fs`、`tool-terminal`、`src-tauri/src/workspace.rs` 统一切换至 `workspace-sandbox`，删除 `tool-fs/src/sandbox.rs`、`tool-terminal/src/config.rs`、`src-tauri/src/workspace.rs` 中复制的路径分类与 `denied_path_patterns` 匹配代码；切断 `tool-fs` 对 `approval-policy` 的 Cargo 依赖。
  - 新增结构测试（对应 [mechanical-guards.md](../quality/mechanical-guards.md) `G-01`、`G-07`）：锁定 `security-redact` 与 `workspace-sandbox` 依赖闭包干净、`tool-fs` 禁依赖 `approval-policy`、`src-tauri` 业务文件不直接引用 `storage_sqlite::redact*`。
  - 同步更新 `docs/architecture/overview.md` 中的 workspace 目录与依赖约束说明。
- 不做：
  - 不修改 SQLite Schema v4、`Storage` SPI、IPC 黄金契约或任何前端代码。
  - 不修改三个模型协议 crate（留待 `T-046` 统一接入 `security-redact`）。
  - 不修改 `approval-policy/src/command.rs` 与 `tool-terminal` 对 `CommandAnalyzer` 的引用（留待 `T-047`）。

## 行为规格

- 给定任意含 API 密钥（`sk-`、Bearer、`x-api-key`、JSON/KV/URL 凭据、多行 PEM、跨分片未闭合引号）的文本或工具增量流，当经 `security_redact` 处理时，脱敏结果覆盖原 `storage_sqlite::redact_*`、`stream_redact` 与 `dto::redact_sensitive_text` 全部测试样例，且无二次叠跑与占位符破坏。
- 给定合法或越界的工作区路径（含 Windows `\\?\` 前缀、驱动器相对路径、UNC、符号链接、空串、纯空白、控制字符、命中 `denied_path_patterns`），当经 `workspace_sandbox` 与 `tool-fs`/`tool-terminal`/`approval-policy`/`src-tauri::workspace` 校验时，结果完全一致。
- 给定 `crates/tool-fs/Cargo.toml`，当运行依赖闭包结构测试时，其传递依赖中不包含 `approval-policy`；给定 `src-tauri/src/{dto,session_projection,stream_redact}.rs`，源码中不出现 `storage_sqlite`。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `security-redact` 与 `workspace-sandbox` 单元测试及依赖/防复制结构测试通过，原全工作区单测/集成测试零断言减少且全绿 | `cargo fmt --all -- --check; cargo clippy --workspace --all-targets -- -D warnings; cargo test --workspace` |
| A2 | 全量门禁（含 slop、tests 完整性、docs）通过 | `python harness/bin/hx.py gate` |

## 设计要点

- 架构依据：[ADR-0020](../architecture/adr/0020-architecture-boundaries-and-primitives-extraction.md) 第 1 节。
- `crates/security-redact` 不依赖 `agent-core`（流通道键用泛型 `K: Eq + Hash` 或调用方传入通道标签），使其可被 `storage-sqlite`、`provider-common`、`src-tauri` 任意层零耦合复用。
- `crates/workspace-sandbox` 不依赖 `agent-core`，提供独立错误类型 `SandboxError`（由 `approval-policy::PolicyError` 与 `tool-fs`/`tool-terminal` 经 `From` 转换），保证既有错误码与报错语义完全不变。

## 待澄清

无。
