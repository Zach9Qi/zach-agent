---
status: active
updated: 2026-11-29
task: T-001
---

# T-001 搭建 Tauri 2 + React + TypeScript 工程骨架并接入全部门禁

## 目标
仓库从只有 harness 变成能 `pnpm tauri dev` 启动的桌面应用，policy.json 里所有工程门禁都从“跳过”变成真实运行并通过。

## 范围
- 做：Tauri 2 + React + TS + Vite 骨架；ESLint（flat config）+ TypeScript strict；Vitest；Rust 侧 clippy/rustfmt 配置；package.json 的 `packageManager` 字段，以及脚本 `lint`、`typecheck`、`test`、`dev`、`tauri`；ADR-0002 记录技术栈与版本选择。
- 不做：任何产品功能；e2e（T-003）；分层 lint（T-002）。

## 行为规格
- 给定全新克隆，当执行 `pnpm install && pnpm tauri dev`，那么出现一个窗口，前端通过一个 Tauri command（例如 `app_info`）拿到 Rust 侧返回的版本号并显示。
- 前端单测验证：版本号展示组件在 command 失败时显示错误提示，而不是空白。
- Rust 单测验证：`app_info` 返回的版本与 Cargo.toml 一致。

## 验收项
见 tasks.json 中 T-001 的 acceptance（A1–A4）。

## 设计要点
- TypeScript `strict: true`、`noUncheckedIndexedAccess: true`。
- ESLint 禁止 `any`，`no-console` 设为 error。
- clippy 以 `-D warnings` 运行；`src-tauri/Cargo.toml` 开启 `[lints]` 基线。
- capability 只授权 `app_info` 这一个 command。

## 待澄清
（无）
