---
name: hx-plan
description: 把人类的需求或产品愿景拆成 spec 和任务。人类提出新功能、修改 vision.md、或某个任务太大需要拆分时使用。
---

# 规划：意图 → spec → 任务

最好交给 planner 子代理在独立上下文里做，主会话只看结果。

## 步骤
1. 读 docs/product/vision.md、docs/architecture/overview.md、`hx task list`（默认仅显示未完成任务；需要核对已完成与归档任务时加 `--all`）。
2. 需求在 vision 里找不到依据，或者有多种产品取舍：先写 spec 草稿，把问题写进“待澄清”，任务设为 `human_gate: true`，然后 `hx inbox` 会提示人类。不要替人类做产品决定。
3. 技术方案自己决定。有取舍的写 ADR（模板 harness/templates/adr.md），并在 docs/architecture/adr/README.md 登记。
4. 每个任务一份 spec：复制 harness/templates/spec.md 到 docs/specs/T-xxx-短名.md，在 docs/specs/README.md 加一行链接。
5. 写任务 JSON（数组），用 `hx task add --file <文件>` 导入。字段：
```
{"id": "T-010", "title": "…", "priority": 2, "risk": "low|medium|high",
 "spec": "docs/specs/T-010-xxx.md", "depends_on": ["T-009"], "human_gate": false,
 "acceptance": [{"id": "A1", "desc": "行为描述", "check": "可执行命令或 null"}]}
```
6. 跨 3 个以上任务的工作：在 docs/exec-plans/active/ 写执行计划（模板 harness/templates/exec-plan.md），并在 docs/exec-plans/README.md 链接。

## 好任务的标准
- 一个 PR 能独立合并，diff 预计 ≤ 400 行。
- 验收项描述用户可观察的行为；至少一个有 check 命令。
- “给定/当/那么”的每一条都能直接翻译成测试。
- 没有“优化”“完善”“提升体验”这类没有完成标准的词。
