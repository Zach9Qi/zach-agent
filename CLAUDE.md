@AGENTS.md

## Claude Code 专属说明
- 子代理在 `.claude/agents/`，由 `python harness/bin/hx.py sync-agents` 从 `harness/agents/` 生成，不要手改。
- 只读检索用内置 `Explore`；需低成本子代理实现时在 Agent 调用传 `model: sonnet`。
