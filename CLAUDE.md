@AGENTS.md

## Claude Code 专属说明
- 子代理在 .claude/agents/，由 `hx sync-agents` 从 harness/agents/ 生成，不要手改。
- 大范围搜索交给 explorer 子代理，主上下文只留结论。
- 交互式会话里要审查时，优先用 `hx review run T-xxx --cli agy`（跨模型）。Antigravity 不可用时，让 reviewer 子代理把 JSON 写到草稿文件，再运行 `hx review record T-xxx --cli claude --file <文件>`。medium/high 风险的任务会因为同模型审查被拒收。
- Skills 在 .claude/skills/：hx-session、hx-plan、hx-implement、hx-review、hx-garden、hx-release。
- 上下文用到约 50% 时先 `hx log`，再 /compact。
