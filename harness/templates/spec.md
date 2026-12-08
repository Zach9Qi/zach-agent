---
status: draft
updated: YYYY-MM-DD
task: T-xxx
---

# T-xxx 标题

## 目标
一句话：用户能做到什么以前做不到的事。

## 范围
- 做：
- 不做：

## 行为规格
用“给定/当/那么”描述核心行为与边界（遵循 `docs/quality/testing-strategy.md` 单一归属层：逻辑与契约落在最便宜的一层测试，样式与文案类交 `design-guard`/视觉验收，不强写单测）。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 |  |  |

UI 任务另加一条：样式只用 `docs/design/tokens.md` 语义类，`design-guard` 零未豁免报错；亮/暗双模式核对 `docs/design/anti-patterns.md` 第 2 节（常规 UI 变更用内置浏览器或复用既有 `E2E_SCREENSHOTS=1` 截图验收；仅新增关键页面、复杂布局/滚动物理或主题回归高风险改动才扩充 `e2e/*.spec.ts`）。

## 设计要点
涉及的模块、IPC 命令、数据结构。有取舍就链接 ADR。

## 待澄清
代理遇到歧义写在这里，把本 spec frontmatter `status` 标为 `blocked`，并告诉人类。
