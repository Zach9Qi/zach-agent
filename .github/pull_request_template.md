## 任务
T-xxx 标题（spec：docs/specs/T-xxx-xxx.md）

## 改了什么
用两三句话说明行为变化，不复述 diff。

## 证据
- 本地门禁：pre-commit / pre-push 结果（或相关命令与数字）
- 验收项：A1 …，A2 …
- 任务状态同步：若为任务 PR，已将 `docs/specs/README.md` 与对应 spec frontmatter 同步为 `done`
- 审查：<review-needed 判定必须审查时写 reviewer 各轮结论，行尾固定写“最终结论：”加 approve 或交人类决定；不强制时写“未调用 reviewer”>

## 风险与人类关注点
高风险或改动 harness（AGENTS.md、harness/、.githooks/、.github/ 等）时，说明需要人类看哪里；没有就写“无”。
