---
name: hx-session
description: 会话开始和结束的固定流程。每次新会话开始、上下文快满需要交接、或准备结束会话时使用。
---

# 会话流程

## 开始
1. 读启动简报（SessionStart 钩子已注入；没看到就运行 `python harness/bin/hx.py boot`）。
2. 确认三件事：当前任务是什么、上次停在哪、上次审查有没有要求修改。
3. 有未提交的改动：先弄清是谁留下的。是上一个会话的半成品，就从进度日志的“下一步”接着做；看不懂就 `git stash` 暂存，并在进度日志里说明。
4. 先跑一次 `hx verify --fast`。基线不是绿的，先修基线，再开始新工作。

## 进行中
- 每完成一个可验证的小步：`hx verify --fast`，通过就提交一次（中文约定式提交，带 `Task: T-xxx`）。
- 需要读很多文件才能回答的问题，交给 explorer 子代理。
- 发现 spec 没覆盖的情况：写进 spec 的“待澄清”。能按 spec 的精神合理处理的，处理掉并记录；涉及产品取舍的，`hx task block`。
- 发现与当前任务无关的问题：记进 docs/exec-plans/tech-debt.md，不要顺手修。

## 交接（上下文约 50% 或准备结束时）
运行：
```
python harness/bin/hx.py log --task T-xxx --did "做了什么" --evidence "`命令` 结果数字" --next "下一步具体做什么，坑在哪"
```
“下一步”要具体到下一个会话不用重新调查就能开工：哪个文件、哪个函数、哪个测试还没过、为什么。

## 结束
- `hx verify --full` 通过，且所有改动已提交。
- 任务完成就 `hx task submit T-xxx`；没完成就留在 in_progress，写好交接。
- Stop 钩子拦下你时，不要争辩，按提示做。
