---
name: hx-garden
description: 文档园艺与漂移巡检：核对文档与代码一致、归档完成的计划、把重复出现的问题整理成 harness 改进建议。每周或每个里程碑结束时使用。
---

# 文档园艺

最好交给 gardener 子代理（便宜模型）在独立上下文里做。

## 步骤
1. `hx check docs` 与 `hx check slop --all`：修复所有报错。超预算的文档要拆分，不要删信息。
2. 架构对账：对照 docs/architecture/overview.md 和每个 accepted 的 ADR，抽查代码是否仍然符合。不符合的，要么改文档（代码是对的），要么记进 docs/exec-plans/tech-debt.md（代码偏离了决策）。
3. 计划归档：docs/exec-plans/active/ 里任务全部 done 的计划，status 改为 done，移到 completed/，更新 docs/exec-plans/README.md。
4. 复盘信号：读 harness/state/events.log 和 harness/state/progress.md 的最近记录，统计：
   - 被钩子 deny 的命令类型和次数
   - 反复失败的门禁
   - 同类审查意见（看 harness/state/reviews/）
   - 熔断的任务
   同一现象出现两次以上，写进 docs/exec-plans/harness-backlog.md，附证据和机械化方案（新 lint、新检查、新模板段落）。
5. 更新 docs/quality/scorecard.md 的评分和依据。
6. 一个小 PR 提交：`docs: 文档巡检 YYYY-MM-DD`。

## 不要做
- 不改受保护文件。
- 不为了通过检查而删除有用的内容。
- 不写空泛的“改进建议”。每条建议都要有证据和可执行的方案。
