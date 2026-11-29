---
status: active
updated: 2026-11-30
task: T-002
---

# T-002 把架构分层规则做成机械检查

## 目标
[overview.md](../architecture/overview.md) 里的前后端分层与微内核独立性规则从文档约定变成门禁失败项，报错信息直接告诉代理修复方法。

## 范围
- **做**：
  - 前端用 `eslint-plugin-boundaries` 或 `dependency-cruiser` 实现 `types → lib → services → features → app` 单向依赖与 `services` 独占 Tauri IPC 调用约束；
  - 前端结构测试故意构造违规样例（如跨 feature 导入、feature 直接调 `@tauri-apps/api`）并断言被拦截；
  - Rust 侧增加结构测试：解析 `cargo metadata` 或源码树，断言 `crates/agent-core` 不依赖 `tauri` 及具体 UI 层，且 `src-tauri` 内 `commands` 模块遵循可见性约束。
- **不做**：产品业务功能代码。

## 行为规格
- 给定 `features/a` 导入 `features/b`，当运行 `bun run lint`，那么失败，且报错信息包含“features 之间不能互相依赖，把共享逻辑移到 services 或 lib”。
- 给定 `crates/agent-core` 引入 `tauri` 依赖或 `use tauri::...`，当运行 `cargo test --workspace`，那么结构测试失败并指明微内核不得依赖桌面壳。

## 验收项
见 `harness/state/tasks.json` 中 T-002 的 acceptance。

## 待澄清
（无）
