---
status: active
updated: 2026-11-29
---

# 多代理分工

原则：**写代码单线程，读和审可以并行**。理由见 ADR-0001 第 4 节。

## 角色与模型
子代理定义的唯一来源是 harness/agents/（`roles.json` + 各角色 prompt），`hx sync-agents` 生成 `.claude/agents/` 和 `.agents/agents/`。

| 角色 | Claude Code | Antigravity | 什么时候用 |
|---|---|---|---|
| 实现者（主会话） | Sonnet；疑难任务用 Opus | Gemini（Orchestrator 或默认） | 每个任务 |
| planner | Opus | pro | 新功能、需求变更、任务过大 |
| explorer | Haiku | flash | 要读超过约 5 个文件才能回答的问题 |
| reviewer | Opus | pro | 每次 submit 之后，必须跨模型 |
| evaluator | Sonnet | flash | UI 或跨前后端功能完成后 |
| gardener | Sonnet | flash | 每周或每个里程碑结束 |

## 跨模型审查矩阵
| 作者 | 审查者 | 命令 |
|---|---|---|
| Claude Code | Antigravity | `hx review run T-xxx --cli agy` |
| Antigravity | Claude Code | `hx review run T-xxx --cli claude` |

medium/high 风险任务若作者与审查者相同会被拒收。low 风险在另一个 CLI 不可用时允许同模型审查，但 reviewer 依然拿不到作者自述。

## 子代理委托要写清楚的四件事
1. 目标：要回答的问题或要完成的检查。
2. 输出格式：结论 + `文件:行号`，或指定的 JSON。
3. 边界：只读 / 能跑哪些命令 / 不要碰哪些目录。
4. 已知信息：已经排除了什么，避免重复劳动。

## 成本控制
- 检索、巡检用便宜模型；规划和审查用强模型。这两处出错的代价最大。
- 子代理只返回 1–2k token 的结论，原始输出留在它自己的上下文里。
- 一个任务的审查最多 3 轮，之后熔断交给人类，不继续烧钱。
- 无人值守循环有轮数上限和时间上限（policy.json 的 `loop`）。
- 每个里程碑结束时统计各任务的尝试次数，尝试次数高的任务类型说明 spec 写得不够好。

## 不要做
- 不要让两个代理同时改同一组文件。
- 不要把“写代码”拆给多个子代理并行再合并。
- 不要让实现者审自己的代码，哪怕换个 prompt 也不行。
