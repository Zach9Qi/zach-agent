---
status: active
updated: 2026-11-29
task: T-002
---

# T-002 把架构分层规则做成机械检查

## 目标
docs/architecture/overview.md 里的分层规则从文档约定变成 `pnpm lint` 会失败的规则，错误信息直接告诉代理怎么改。

## 范围
- 做：前端用 eslint-plugin-boundaries 或 dependency-cruiser 实现单向依赖；结构测试故意构造违规样例并断言被拦截；Rust 侧用模块可见性（`pub(crate)`），再加一个检查 `domain` 不依赖 `tauri` 的测试。
- 不做：业务代码。

## 行为规格
- 给定 features/a 导入 features/b，当运行 `pnpm lint`，那么失败，且信息包含“features 之间不能互相依赖，把共享逻辑移到 services 或 lib”。
- 给定 domain 模块里写了 `use tauri::...`，当运行 `cargo test`，那么结构测试失败。

## 验收项
见 tasks.json 中 T-002 的 acceptance。

## 待澄清
（无）
