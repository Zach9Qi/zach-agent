@AGENTS.md

## Claude Code 专属说明
- 子代理在 .claude/agents/，由 `python harness/bin/hx.py sync-agents` 从 harness/agents/ 生成，不要手改。
- 大范围搜索交给 explorer 子代理，主上下文只留结论。
- 需要审查时，门禁全绿后按需调用 reviewer 子代理，把 spec 路径和 diff 范围（如 `git diff main...HEAD`）交给它；它只做静态审查。
- 上下文快满时，先把做到哪、下一步、坑在哪写进 PR 描述或 spec 的进度小节，再 /compact。
