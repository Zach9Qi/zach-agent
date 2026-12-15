# AGENTS.md

Tauri 2 桌面 AI agent：前端 TS + React（Vite + Bun），后端 Rust（`crates/*` 与 `src-tauri/`）。文档用中文，标识符与文件名用英文。

## 常用命令
- 前端：`bun run lint`、`bun run typecheck`、`bun run test`、`bun run test:e2e`
- Rust：`cargo fmt --all`、`cargo clippy --workspace --lib --bins -- -D warnings`、`cargo test --workspace`
- IPC 类型：`bun run ipc:sync`（改 `crates/runtime-dto` 后重新生成）
