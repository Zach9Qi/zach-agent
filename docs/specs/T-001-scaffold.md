---
status: done
updated: 2026-11-30
task: T-001
---

# T-001 搭建 Tauri 2 + React + TypeScript + Bun 工程骨架并接入全部门禁

## 目标
仓库从只有 harness 变成能通过 `bun run tauri dev` 启动的微内核桌面应用骨架，[policy.json](../../harness/policy.json) 里所有前后端工程门禁从“跳过”变为真实运行并通过。

## 范围
- **做**：
  - Cargo Workspace 结构：根目录 `Cargo.toml` 管理 `crates/agent-core`（零 Tauri 依赖的独立微内核起始 crate）与 `src-tauri`（Tauri 2 桌面壳，配置无边框沉浸式窗口基线）；
  - 前端工程：Vite + React + TypeScript + **Bun**（生成 `bun.lock`）+ **Tailwind CSS**（配置 Apple 亮/暗双色语义化 CSS 变量基线）+ Radix UI 基础原语封装目录（`src/lib/ui/`）；
  - 质量工具：ESLint（flat config）+ TypeScript strict + Vitest；Rust 侧 workspace 级 clippy/rustfmt 配置；
  - `package.json` 声明 `packageManager`（bun）及脚本 `lint`、`typecheck`、`test`、`dev`、`tauri`；依赖包选用当前最新稳定版；
  - 编写 ADR-0002 记录完整技术栈、UI 原语方案与微内核 Workspace 选型依据。
- **不做**：具体 Agent Loop 业务实现、模型协议接入、e2e 测试（T-003）、分层依赖 lint 规则（T-002）。

## 行为规格
- 给定全新克隆，当执行 `bun install && bun run tauri dev`，那么出现自定义无边框桌面窗口，前端通过 Tauri command `app_info` 拿到 `src-tauri` 从 `agent-core` 读取的内核与壳层版本信息并展示。
- 前端单测验证：版本信息展示组件在 `app_info` 调用失败时显示明确错误提示，而不是空白或未捕获异常。
- Rust 单测验证：`agent-core` 元信息与 `Cargo.toml` 版本一致，且 `agent-core` 的 `Cargo.toml` 不含 `tauri` 依赖。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | bun run lint / typecheck / test 三个脚本存在且通过 | `bun run lint && bun run typecheck && bun run test` |
| A2 | 根 Cargo Workspace（agent-core + src-tauri）fmt、clippy(-D warnings)、test 通过 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` |
| A3 | 技术栈决策记录为 ADR-0002 | docs/architecture/adr/0002-*.md 存在 |
| A4 | 至少一个前端单测和一个 Rust 单测覆盖真实行为（不是 1+1） | 人工核对 |

## 设计要点
- TypeScript 开启 `strict: true`、`noUncheckedIndexedAccess: true`。
- ESLint 禁止 `any`，`no-console` 设为 error。
- Rust workspace 开启 `[workspace.lints]` 基线，clippy 以 `--workspace --all-targets -- -D warnings` 运行。
- Tauri capability 仅最小授权窗口基础控制与 `app_info`。

## 待澄清
（无）
