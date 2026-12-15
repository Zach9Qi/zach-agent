---
status: active
updated: 2026-12-15
---

# 任务规格

这张表就是当前活跃任务表。每个任务一份 spec，文件名 `T-xxx-短名.md`，模板在 harness/templates/spec.md，验收项写在 spec 里。

任务状态只写在各 spec 的 frontmatter `status` 中（`todo / doing / blocked / done`）。验收通过准备提 PR 时，在同一 PR 内把对应 spec 的 frontmatter `status` 改为 `done`；卡住时改成 `blocked` 并在 spec 的“待澄清”写明原因。按表中顺序取第一个 frontmatter 为 `todo` 且依赖已完成的任务。

里程碑收尾时只将已完成条目归档至 `archive-M*.md` 子索引，不移动原 `T-xxx-*.md` 文件，以保持 ADR 与跨文档链接稳定（下一可用编号：`T-172`）。

| 任务 | 规格 | 风险 | 依赖 |
|---|---|---|---|
| T-165 | [PowerShell 专用词法器与按语法高危命令基线复核（D-006）](T-165-powershell-command-guard-lexer.md) | high | - |
| T-166 | [精确错误恢复分类、分阶段超时、Attempt 隔离与单层重试引擎](T-166-error-taxonomy-phased-timeouts-attempts-and-retry-engine.md) | high | - |
| T-167 | [无头运行时 RunControl、通用检查点续跑与流/投影 DTO 契约](T-167-runtime-run-control-resume-session-and-ipc.md) | high | T-166 |
| T-168 | [Tauri `resume_session` / `skip_retry_wait` 命令桥接与最小可运行桌面端闭环](T-168-desktop-retry-attempts-and-resume-ui.md) | high | T-167 |
| T-169 | [Rust 原生操作调度与故障恢复](T-169-harness-operation-runtime.md) | high | - |
| T-170 | [Rust 质量检查与跨宿主切换](T-170-harness-quality-cutover.md) | high | T-169（切换） |
| T-171 | [重试等待每秒倒计时与折叠 `Attempt` 时间轴明细 UI](T-171-retry-countdown-and-attempt-details-ui.md) | medium | T-168 |

## 已归档索引
- [M1（含工程骨架与设计系统，T-001～T-034，共 33 项）](archive-M1.md)
- [M1.5（含 M1 体验增强、全仓架构重组与模型广场打磨，T-035～T-066，共 32 项）](archive-M1.5.md)
- [M2 前置（终端 shell 选择、会话回退、全仓治理、上下文管理与三栏内置终端，T-067～T-092，共 26 项）](archive-M2-pre.md)
- [M2 核心（内置终端、工具集、计费、安全测试治理、审批重构与契约代码生成，T-093～T-114，共 22 项）](archive-M2-core.md)
- [M2 扩展（测试治理、上下文遥测、多模态图片、提示词与技能体系及缓存架构，T-115～T-164，共 50 项）](archive-M2-multimodal-prompt.md)
