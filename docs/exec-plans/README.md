---
status: active
updated: 2026-12-15
---

# 执行计划

- active/：进行中的跨任务计划，建议同时不超过 3 个。模板在 harness/templates/exec-plan.md。
- completed/：完成的计划，保留决策日志供以后查。
- [tech-debt.md](tech-debt.md)：已知技术债，每个里程碑结束时整理，择机排成任务。
- [harness-backlog.md](harness-backlog.md)：代理对 harness 的改进建议，实施时单独开 PR。
- [completed/harness-changelog.md](completed/harness-changelog.md)：已修复或已作废的 harness 改进归档。

当前进行中的计划：
- [M1 日常主力使用的极简多模型桌面助手](active/M1-desktop-assistant.md)
- [执行韧性、可恢复回合与统一 RunControl](active/resilience-and-run-control.md)

待启动的计划：
- [Harness v4 迁移计划](active/harness-v4-migration.md)（H-074，当前里程碑收尾后启动，先验证操作级并发再替换 Python）

已完成的计划：
- [统一提示词与技能（Prompt & Skill）体系（ADR-0032）](completed/prompt-and-skill-system.md)
- [极简 SHA-256 单轨去重图片链路重构](completed/minimal-image-pipeline.md)
- [M1.5 全仓架构边界重组与去债重构](completed/M1.5-architecture-refactor.md)
- [受控终端 shell 可选择](completed/terminal-shell-selection.md)
- [对话消息时间戳、用户消息复制与会话回退](completed/message-timestamps-and-rewind.md)
- [全仓代码结构与 Harness 体系完整治理](completed/arch-and-harness-remediation.md)
- [独立上下文管理与检查点压缩（M2 前置）](completed/context-management.md)
- [左中右三栏工作台、可扩展右侧面板与真 PTY 内置终端](completed/three-column-workbench-and-pty-terminal.md)
- [审批机制全面重构（Mode × Guardrails × Trust × Hook）](completed/approval-redesign.md)
- [运行时子 crate 拆分、前端领域状态机下沉与 `ts-rs` 契约代码生成](completed/architecture-layering-and-codegen.md)
- [全仓测试体系治理、性能缺陷修复与高风险补盲](completed/test-governance-and-perf.md)
- [多张图片精确指代、统一外置存储与工具读图全链路](completed/multimodal-image-attachments.md)
