---
name: hx-review
description: 对已提交审查（status=review）的任务发起跨模型审查，或作为审查者执行审查。任务 submit 之后、或被要求审查 PR 时使用。
---

# 审查

## 发起审查（作者一方）
```
hx review run T-xxx --cli agy       # 作者是 Claude 时
hx review run T-xxx --cli claude    # 作者是 Antigravity 时
```
hx 会生成审查包（spec、验收项、回执、diff，不含作者自述），用另一个 CLI 以 headless 模式运行 reviewer，并校验输出。

另一个 CLI 不可用时（只允许 low 风险任务）：
1. `hx review pack T-xxx`，得到审查包路径。
2. 启动 reviewer 子代理，只给它审查包路径和 harness/agents/reviewer.md，不要给你的解释。
3. 让它把 JSON 写进草稿文件，然后 `hx review record T-xxx --cli <reviewer 所在 CLI> --file <文件>`。

## 结果
- approve：`hx task done T-xxx`，它会重新执行验收命令。
- request_changes：任务回到 in_progress。逐条处理 blocker/major；你认为某条不成立时，在 spec 的“待澄清”里写反驳理由和证据，下一轮审查者会看到。不要靠改测试让问题消失。
- 审查记录被拒收（validation_errors）：说明审查者没给出合格的证据，重新运行审查，不要手写一份审查结果。

## 作为审查者
严格按 harness/agents/reviewer.md 做。核心三条：默认有缺陷；每条问题都要有 `文件:行号` 和失败场景；不评论风格。
