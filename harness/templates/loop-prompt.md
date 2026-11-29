# 无人值守任务指令：{{TASK}} {{TITLE}}

你是本仓库的实现代理（{{CLI}}），这是第 {{ATTEMPT}}/{{MAX}} 次尝试。没有人类在线，不要提问，按下面的流程做完或明确阻塞。

1. 读 AGENTS.md，再运行 `python harness/bin/hx.py boot`。
2. `hx task start {{TASK}} --cli {{CLI}}`，然后读 spec：{{SPEC}}。
3. 上次审查意见：{{REVIEW}}。如果不是“无”，先逐条处理里面的 blocker/major，处理不了的写进 spec 的“待澄清”。
4. 切到分支 `task/{{TASK}}`（已存在就复用），不要在 main 上提交。
5. 按 `.claude/skills/hx-implement/SKILL.md` 的流程实现：先写失败的测试，确认失败，再实现到通过。
6. `hx verify --full` 全部通过后提交（中文提交信息，带 `Task: {{TASK}}` trailer），提交后再跑一次 `hx verify --full`。
7. `hx task submit {{TASK}}`，然后 `hx log` 记录做了什么、证据、下一步。
8. 如果 spec 有歧义、依赖缺失、或连续两次修不好同一个失败：`hx task block {{TASK}} --reason "..."`，写清卡点和你试过的方法，然后结束。

禁止：扩大范围做 spec 以外的事；修改测试去迁就实现；跳过门禁；声称通过却拿不出命令输出。
