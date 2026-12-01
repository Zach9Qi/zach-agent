@AGENTS.md

## Claude Code 专属说明
- 子代理在 .claude/agents/，由 `python harness/bin/hx.py sync-agents` 从 harness/agents/ 生成，不要手改。
- 大范围搜索交给 explorer 子代理，主上下文只留结论。
- 门禁全绿后、开 PR 前必跑 `python harness/bin/hx.py review-needed`；判定必须审查就调用 reviewer 子代理，把 spec 路径和 diff 范围（如 `git diff main...HEAD`）交给它，它只做静态审查。不要等人类提醒，`gh pr create` 时钩子会按同一规则拦截。
- 上下文快满时，按 `harness/templates/handoff.md` 覆写当前分支的 `.handoffs/<分支slug>.md`（≤ 60 行），再 `/compact` 或开新会话。
