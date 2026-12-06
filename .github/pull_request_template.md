## 任务
T-xxx 标题（spec：docs/specs/T-xxx-xxx.md，风险：low / medium / high / harness）

## 改了什么
用两三句话说明行为变化，不复述 diff。

## 证据
- 本地门禁：`hx gate` / pre-commit / pre-push 结果（附命令与数字）
- 验收项：A1 …，A2 …
- 任务状态：若为任务 PR，已将对应 spec frontmatter 的 `status` 更新为 `done`
- 审查（按风险分级）：风险等级、审查者、轮次、blocker/major 数量（`low` 写“low 免审，确认无 design-waiver”）
- major 闭环（`medium`/非放宽 `harness` 停审时仍有剩余 `major` 必填；若首轮修复改写有状态生产逻辑或生产改动 > 30 行须先完成第 2 轮增量复审）：逐条写 `finding（文件:行号）→ 修复提交 SHA → 约束它的测试名`
- gate_gap 闭环（如有）：逐条注明已补机械检查路径或已登记 `docs/exec-plans/harness-backlog.md` 编号

## 风险与人类关注点
高风险、放宽门禁/守卫/审查或合并授权（须人类合并）或改动 harness 时，说明需要人类看哪里；没有就写“无”。
