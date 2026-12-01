---
status: active
updated: 2026-12-01
---

# 多代理分工

原则：**写代码单线程，读和审可以并行**。

## 角色与模型
子代理定义的唯一来源是 harness/agents/（`roles.json` + 各角色 prompt），`python harness/bin/hx.py sync-agents` 生成 `.claude/agents/` 和 `.agents/agents/`，CI 检查两边是否同步。

| 角色 | Claude Code | Antigravity | 什么时候用 |
|---|---|---|---|
| 实现者（主会话） | Sonnet；疑难任务用 Opus | Gemini（Orchestrator 或默认） | 每个任务 |
| planner | Opus | pro | 新功能、需求变更、任务过大 |
| explorer | Haiku | flash | 要读超过约 5 个文件才能回答的问题 |
| reviewer | Opus（effort: high） | pro | 门禁全绿后由 `hx.py review-needed` 判定：任务 risk 为 medium/high，或改到 `review.required_paths`（harness、CI、钩子、内核 src、IPC、ADR）时必须审；普通文档改动不审 |
| evaluator | Sonnet | flash | UI 或跨前后端功能完成后 |
| gardener | Sonnet | flash | 每周或每个里程碑结束 |

## 审查
- 何时必须审不由代理自行判断：门禁全绿后跑 `python harness/bin/hx.py review-needed`，判定依据在 `harness/policy.json` 的 `review` 段（[ADR-0008](../architecture/adr/0008-mechanical-review-trigger.md)）。`gh pr create` 时 PreToolUse 钩子按同一规则核对正文，CI 的 `pr-body` 工作流再复核一次。
- 审查结论写在 PR 正文“证据”的“- 审查：”行：先写各轮结论，行尾固定写“最终结论：approve”。三轮仍未通过写“最终结论：交人类决定”，由人类决定是否加 `review-waived` 标签。
- 先让门禁全绿（pre-push 或 CI），再调用 reviewer。能用代码查出来的错误不应该留到审查里才发现。
- 调用 reviewer 时给它 spec 路径、验收项和 diff 范围（如 `git diff main...HEAD`），不要给作者自述。reviewer 只做静态审查，不构建、不跑测试。
- **纯文档改动的边界**：不是所有纯文档 PR 都要审查。README、操作手册、勘误、交接或低风险局部 spec 微调只走 `hx check docs` 与 `hx check slop`，不调用 reviewer；仅当纯文档新建或修改跨模块公共契约（如 IR / SPI / IPC / 存储 Schema 的 ADR）、安全边界或里程碑首批基础 spec 时，才调用 reviewer 对照 `vision.md`、`overview.md` 与既有结构测试核查契约自洽性与验收约束力。
- 带 `gate_gap` 的 finding：修代码的同时补上对应的机械检查，下次在提交时就拦住。
- 跨模型审查（Claude 写的交给 Antigravity 审，反之亦然）是可选手段，适合高风险改动；不再是合并前置条件。
- reviewer 输出遵循 harness/templates/review-schema.json；有 blocker 或 major 就先修再合并。

## 子代理委托要写清楚的四件事
1. 目标：要回答的问题或要完成的检查。
2. 输出格式：结论 + `文件:行号`，或指定的 JSON。
3. 边界：只读 / 能跑哪些命令 / 不要碰哪些目录。
4. 已知信息：已经排除了什么，避免重复劳动。

## 成本控制
- 检索、巡检用便宜模型；规划和审查用强模型，审查默认 high effort。审查本身不跑构建和测试，成本靠“门禁全绿后才审、按 `review-needed` 判定调用”控制，不靠降低推理深度。
- 子代理只返回 1–2k token 的结论，原始输出留在它自己的上下文里。
- 一个改动的审查最多 3 轮，之后交给人类决定，不继续烧钱。

## 不要做
- 不要让两个代理同时改同一组文件。
- 不要把“写代码”拆给多个子代理并行再合并。
- 不要让实现者审自己的代码，哪怕换个 prompt 也不行。
