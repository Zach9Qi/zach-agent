---
status: active
updated: 2026-12-12
---

# 任务规格

这张表就是当前活跃任务表。每个任务一份 spec，文件名 `T-xxx-短名.md`，模板在 harness/templates/spec.md，验收项写在 spec 里。

任务状态只写在各 spec 的 frontmatter `status` 中（`todo / doing / blocked / done`）。验收通过准备提 PR 时，在同一 PR 内把对应 spec 的 frontmatter `status` 改为 `done`；卡住时改成 `blocked` 并在 spec 的“待澄清”写明原因。按表中顺序取第一个 frontmatter 为 `todo` 且依赖已完成的任务。

里程碑收尾时只将已完成条目归档至 `archive-M*.md` 子索引，不移动原 `T-xxx-*.md` 文件，以保持 ADR 与跨文档链接稳定（下一可用编号：`T-115`）。

| 任务 | 规格 | 风险 | 依赖 |
|---|---|---|---|
| T-093 | [统一单一 PTY 引擎、一次性 Agent 命令 PTY 与全局用户终端契约](T-093-single-pty-engine-and-global-user-terminals.md) | high | - |
| T-094 | [前端终端面板收口为用户全局终端与对话内嵌终端样式](T-094-inline-terminal-ui-and-user-pane.md) | medium | T-093 |
| T-095 | [下一代内置工具集契约、审批与上下文对齐及协议同步](T-095-builtin-tools-redesign.md) | high | - |
| T-096 | [前端语法高亮、展示一致性收口与响应式 Diff 视图](T-096-syntax-highlight-and-responsive-diff.md) | medium | T-095 |
| T-097 | [前端模型元数据展示与单模型稀疏覆写 UI](T-097-model-metadata-and-overrides-ui.md) | medium | - |
| T-098 | [后端、SQLite v8 存储与会话微美元计费契约闭环](T-098-session-billing-backend.md) | high | - |
| T-099 | [前端会话账单与步骤费用展示 UI](T-099-session-billing-ui.md) | medium | T-098 |
| T-100 | [后端 P0 安全边界加固与脱敏防护补盲](T-100-security-boundary-hardening.md) | high | - |
| T-101 | [终端 PTY Windows 退出性能修复与 Rust 慢测压降](T-101-pty-perf-and-slow-tests.md) | high | - |
| T-102 | [P0 安全基线补盲、跨源凭据快照、原子写与活跃投影修复](T-102-p0-security-and-runtime-hardening.md) | high | - |
| T-103 | [Rust 兼容双轨清理、InMemoryStorage 契约对齐与核心代码收口](T-103-rust-compat-cleanup-and-convergence.md) | high | - |
| T-104 | [前端稳定性修复、过期残留清理与工具元数据收敛](T-104-frontend-stability-and-tool-metadata.md) | medium | - |
| T-105 | [后端过度测试收敛、公共测试基建合并与安全存储补盲](T-105-backend-test-convergence-and-gaps.md) | medium | T-100 |
| T-106 | [Harness 体量门禁收紧、`src/styles.css` 模块拆分与 `ci_scope`/`scripts` 补盲](T-106-harness-arch-css-and-scope-guards.md) | harness | - |
| T-107 | [终端 awaiting_input 事件下沉、watcher/attach 生命周期收口与 display_ansi 单级截断统一](T-107-terminal-event-lifecycle-and-truncation.md) | high | - |
| T-108 | [审批重构后端核心、IPC 黄金契约与前端最小绿灯收敛](T-108-approval-core-and-ipc-redesign.md) | high | - |
| T-109 | [对话输入舱权限模式切换与流内审批卡交互升级](T-109-chat-approval-mode-and-card-ui.md) | medium | T-108 |
| T-110 | [设置页「安全与权限」三分组重构与检索收敛](T-110-settings-security-policy-redesign.md) | medium | T-108 |
| T-111 | [拆分 tauri-mock-core、修复真后端漂移并扩展全量 66 DTO 契约扫描](T-111-mock-convergence-and-dto-contract.md) | medium | - |
| T-112 | [拆解 `agent-runtime` 为 `runtime-dto`、`runtime-config` 与独立 `TerminalOrchestrator`](T-112-runtime-dto-and-config-crate-split.md) | high | T-108 |
| T-113 | [修订前端分层守卫并将 `src/app/hooks/` 领域状态机下沉至 `features/<domain>/state/`](T-113-frontend-feature-state-layering.md) | high | T-108, T-109, T-110 |
| T-114 | [基于 `crates/runtime-dto` 引入 `ts-rs` 自动生成跨端 TS 契约并退役手写正则解析器](T-114-ts-rs-ipc-contract-codegen.md) | high | T-112 |

## 已归档索引
- [M1（含工程骨架与设计系统，T-001～T-034，共 33 项）](archive-M1.md)
- [M1.5（含 M1 体验增强、全仓架构重组与模型广场打磨，T-035～T-066，共 32 项）](archive-M1.5.md)
- [M2 前置（终端 shell 选择、会话回退、全仓治理、上下文管理与三栏内置终端，T-067～T-092，共 26 项）](archive-M2-pre.md)
