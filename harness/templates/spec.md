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
用“给定/当/那么”描述，每条都能变成测试。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 |  |  |

UI 任务另加一条：亮/暗双模式截图核验（默认由 `e2e/*.spec.ts` 产出亮/暗 PNG 并逐图核对 `docs/design/anti-patterns.md` 第 2 节；复杂交互或桌面壳层另用内置浏览器验收）；样式只用 `docs/design/tokens.md` 语义类，`design-guard` 零未豁免报错。

## 设计要点
涉及的模块、IPC 命令、数据结构。有取舍就链接 ADR。

## 待澄清
代理遇到歧义写在这里，把本 spec frontmatter `status` 标为 `blocked`，并告诉人类。
