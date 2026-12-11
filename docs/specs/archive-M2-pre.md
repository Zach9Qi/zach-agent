---
status: done
updated: 2026-12-11
---

# 任务规格归档：M2 前置（终端 shell 选择、会话回退、全仓治理、上下文管理与三栏内置终端）

收录 `T-067`～`T-092`（共 26 项，均已 `done`）。原 spec 文件保留在 `docs/specs/` 根目录以维持 ADR 与跨文档链接稳定；活跃任务表见 [docs/specs/README.md](README.md)。

| 任务 | 规格 | 风险 | 依赖 |
|---|---|---|---|
| T-067 | [受控终端移除 cmd.exe、Windows 自动选用 PowerShell 并按 shell 语法授权](T-067-terminal-powershell-and-syntax-scoped-approval.md) | high | - |
| T-068 | [受控终端 shell 偏好持久化、Git Bash 与 Unix bash/zsh 支持及双端 IPC 契约](T-068-terminal-shell-preference-and-ipc.md) | high | T-067 |
| T-069 | [设置页受控终端 shell 选择与不可用提示](T-069-terminal-shell-settings-ui.md) | medium | T-068 |
| T-070 | [内核锚点事件、存储 SPI、SQLite Schema v5 文件快照与安全还原原语](T-070-storage-snapshot-and-fs-restore-base.md) | high | - |
| T-071 | [会话回退运行时、快照钩子、消息时间戳投影与双端 IPC 契约](T-071-rewind-runtime-timestamps-and-ipc.md) | high | T-070 |
| T-072 | [前端消息时间戳、用户消息复制与回退确认交互 UI](T-072-message-timestamps-copy-and-rewind-ui.md) | medium | T-071 |
| T-073 | [输入舱下方会话级指标信息带（总耗时、Token 速率、缓存命中）](T-073-session-metrics-bar-ui.md) | medium | - |
| T-074 | [后端底层原语与三协议 Provider 去重、超大生产文件拆解与内联测试迁出](T-074-backend-primitives-dedup-and-split.md) | high | - |
| T-075 | [抽离无头 `crates/agent-runtime` 与 `src-tauri` 薄壳回归](T-075-extract-headless-agent-runtime.md) | high | T-074 |
| T-076 | [SQLite Schema v6 显式回合终态记录与移除 `StepTrace::boundary` 哨兵](T-076-schema-v6-turn-outcomes-and-remove-boundary-sentinel.md) | high | T-075 |
| T-077 | [前端 `shared`/`dev-only` 分层落地、`ipc-app-info` 与运行态分离、样板页迁出及死代码清零](T-077-fe-layering-and-dead-exports.md) | high | - |
| T-078 | [后端共享 HTTP/SSE Mock 夹具、5 个巨型集成测试拆解与移除测试入口 `too_many_lines` 豁免](T-078-rust-integration-tests-split.md) | medium | T-076 |
| T-079 | [前端 hooks 状态网解耦、超限组件拆解与 chat 子域目录化](T-079-fe-hooks-and-components-split.md) | medium | T-077 |
| T-080 | [前端测试收敛：Tauri Mock 单核合并、脆测改写与巨型测试拆分](T-080-fe-mock-unification-and-test-split.md) | medium | T-079 |
| T-081 | [全仓代码结构与 Harness 体系治理收尾与双模式验收](T-081-arch-remediation-closure.md) | medium | T-078, T-080 |
| T-082 | [模型窗口元数据下沉、`agent-core` 上下文压缩 SPI 与 SQLite Schema v7](T-082-context-spi-and-schema-v7.md) | high | - |
| T-083 | [`crates/context-manager` 四层递进管线与 `agent-core` 自动/应急压缩闭环](T-083-context-manager-and-runtime-compaction.md) | high | T-082 |
| T-084 | [无头 `agent-runtime` 压缩编排、配置持久化与双端 IPC 契约](T-084-headless-compaction-orchestration-and-ipc.md) | high | T-083 |
| T-085 | [对话侧上下文状态、`/compact` 快捷命令与压缩分界线 UI](T-085-chat-compaction-ui.md) | medium | T-084 |
| T-086 | [设置页上下文压缩配置与服务商模型窗口覆写 UI](T-086-settings-compaction-ui.md) | medium | T-084 |
| T-087 | [三栏工作台布局壳层与设置页隐藏保活](T-087-three-column-workbench-shell.md) | medium | - |
| T-088 | [独立 PTY 引擎与抗伪造 OSC 633](T-088-terminal-pty-engine.md) | high | - |
| T-089 | [无头运行时终端编排、状态通道与双端 IPC 契约](T-089-terminal-runtime-ipc-contract.md) | high | T-088 |
| T-090 | [前端右栏真终端 UI 与亮/暗双模式 macOS Zsh 风格主题](T-090-terminal-pane-ui.md) | medium | T-087、T-089 |
| T-091 | [Agent 读写与操控内置终端闭环](T-091-agent-terminal-tools.md) | high | T-089 |
| T-092 | [时间轴终端块双向联动、文档同步与收尾](T-092-terminal-timeline-link-and-docs.md) | medium | T-090、T-091 |
