---
status: active
updated: 2026-12-11
---

# 任务规格

这张表就是当前活跃任务表。每个任务一份 spec，文件名 `T-xxx-短名.md`，模板在 harness/templates/spec.md，验收项写在 spec 里。

任务状态只写在各 spec 的 frontmatter `status` 中（`todo / doing / blocked / done`）。验收通过准备提 PR 时，在同一 PR 内把对应 spec 的 frontmatter `status` 改为 `done`；卡住时改成 `blocked` 并在 spec 的“待澄清”写明原因。按表中顺序取第一个 frontmatter 为 `todo` 且依赖已完成的任务。

里程碑收尾时只将已完成条目归档至 `archive-M*.md` 子索引，不移动原 `T-xxx-*.md` 文件，以保持 ADR 与跨文档链接稳定（下一可用编号：`T-093`）。

| 任务 | 规格 | 风险 | 依赖 |
|---|---|---|---|

当前 M2 前置批次（`T-067`～`T-092`）已全部完成并归档，待 M2（TypeScript 插件宿主与扩展体系）立项后按批次登记新任务。

## 已归档索引
- [M1（含工程骨架与设计系统，T-001～T-034，共 33 项）](archive-M1.md)
- [M1.5（含 M1 体验增强、全仓架构重组与模型广场打磨，T-035～T-066，共 32 项）](archive-M1.5.md)
- [M2 前置（终端 shell 选择、会话回退、全仓治理、上下文管理与三栏内置终端，T-067～T-092，共 26 项）](archive-M2-pre.md)
