---
status: active
updated: 2026-12-14
---

# 文档索引

docs/ 是项目的系统记录：没写进这里的决定等于没做过。入口地图见仓库根目录的 AGENTS.md。

| 目录 | 内容 | 主要维护者 |
|---|---|---|
| [product/](product/README.md) | 产品愿景、需求、优先级 | 人类 |
| [design/](design/README.md) | 苹果风 UI 设计基线、Token、交互原型与视觉去 AI 味黑名单 | 人类、实现者、reviewer |
| [architecture/](architecture/overview.md) | 架构总览、[ADR](architecture/adr/README.md) 与[提示词与技能体系设计方案](architecture/prompt-and-skill-system-design.md) | planner、实现者 |
| [specs/](specs/README.md) | 每个任务的规格与验收项 | planner |
| [exec-plans/](exec-plans/README.md) | 跨任务计划与技术债 | planner、代理 |
| archive/ | 历史调研与归档文档（[模型目录与计费方案](archive/2026-12-model-catalog-and-pricing-research.md)、[主流 Agent 提示词与 Skill 体系调研](archive/2026-12-prompt-and-skill-ecosystem-research.md)） | 历史参考 |

## 规则
- 每个文档开头要有 frontmatter（status: draft/active/accepted/done/deprecated，updated: YYYY-MM-DD）。
- 每个文档都要被某个 README 或索引链接。
- 写事实、位置、数字。
