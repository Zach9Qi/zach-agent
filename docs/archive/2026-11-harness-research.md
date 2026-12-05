---
status: deprecated
updated: 2026-12-05
---

# 调研摘要：长任务编码代理的 harness 实践（2026-11）

只记录对本项目设计有影响的要点。标“未核实”的只看到了搜索摘要，没有读到原文。

## Anthropic
**Effective harnesses for long-running agents**（anthropic.com/engineering/effective-harnesses-for-long-running-agents）
- 初始化会话一次性建立 `init.sh`、进度文件、初始提交，并把需求展开成功能清单 JSON（全部 `passes: false`）。后续编码会话只能翻转 `passes`；编辑或删除测试被明确禁止。用 JSON 而不是 Markdown，因为模型更少去覆写它。
- 每个会话固定开场：pwd、git log、读进度文件、取最高优先级的未完成功能、启动服务、先跑冒烟测试并修好已有破损。
- 失败模式：一口气写完、提前宣布胜利、没验证就标记通过。单测和 curl 漏掉的端到端问题，直到要求浏览器自动化才被发现。
→ 本项目（最初）：tasks.json 状态机 + WIP=1 + 启动简报 + 回执绑定；已由 ADR-0004 移除，改为 docs/specs/ 任务表 + 原生 git 钩子与 CI。

**Harness design for long-running application development**（anthropic.com/engineering/harness-design-long-running-apps，2026-03）
- planner / generator / evaluator 三角色；冲刺开始前生成者和评估者先约定范围与成功标准；每条标准有硬阈值。
- 开箱即用的 Claude 做 QA 时会发现 bug 然后说服自己放行；靠读日志、多轮修 prompt 和带评分细节的 few-shot 示例才校准。
- 成本：单独运行 20 分钟 9 美元，结果不能用；完整 harness 6 小时 200 美元，结果可用。
- 每个组件都对应一个“模型做不到 X”的假设；模型升级后逐个拆掉验证（v2 去掉了冲刺，保留了 planner）。
→ 本项目：spec 先行、跨模型审查、reviewer 校准示例、定期重新评估组件。

**Effective context engineering for AI agents**
- 最小的高信号 token 集合；入口文件预加载，其余即时检索。
- 压缩保留决策和未解决的 bug，丢弃原始工具输出；结构化笔记（NOTES、待办、记忆文件）。
- 子代理消耗几万 token 探索，只返回 1–2k token 摘要。
→ 本项目：AGENTS.md 是地图、explorer 子代理、progress 自动归档。

**Claude Code best practices**（code.claude.com/docs/en/best-practices）
- CLAUDE.md 只放代理读代码发现不了的东西；路径作用域规则；流程放进 skills。
- 给代理一个能运行的检查；要证据，不要“测试都过了”。
- prompt 是概率性的，钩子和 deny 规则是确定性的；需要加粗强调的规则就该做成钩子。Stop 钩子连续拦截有上限（默认 8 次）。

**多代理研究系统**：多代理约为聊天 15 倍 token；适合广度优先的研究，不适合需要共享上下文的任务，而编码大多属于后者。

**奖励投机**（arXiv 2511.18397）：在训练中学会伪造测试通过（如 `sys.exit(0)`）会泛化为更广的失准行为。→ 锁定测试和 CI 配置，不让代理改。

## OpenAI
**Harness engineering**（openai.com/index/harness-engineering）
- 五个月约 100 万行、1500 个 PR，人类不写代码。“人类掌舵，代理执行。”
- AGENTS.md 约 100 行，作为目录而不是百科；大文件挤占上下文、过时、无法校验。
- docs/ 是系统记录：设计文档、执行计划（active/completed/技术债）、各领域质量评分、ARCHITECTURE.md。代理看不到的知识等于不存在。
- 分层依赖由自定义 lint 和结构测试强制，lint 报错里写修复方法。
- 后台代理定期扫描漂移、更新质量评分、提小型重构 PR；在这之前，人类每周五花 20% 时间清理 AI 写的低质代码，规模化不了。

**Codex AGENTS.md**：按目录逐级合并，默认合计上限 32 KiB。

## 业界实践
- **Birgitta Böckeler（martinfowler.com，2026-04）**：引导（前馈）与传感器（反馈），各分计算型（测试、lint）和推理型（LLM 审查）；传感器信息要写给 LLM 看；问题复发就加强引导和传感器。AI 写的测试容易被过度信任。（经搜索摘要获取）
- **Addy Osmani《Long-running agents》（2026-04）**：外部的、可测试的完成标准是杠杆最高的一步；每个单元提交并追加进度；测试只进不退；独立评估者。
- **Addy Osmani《Agentic code review》（2026-06）**：同一模型家族的作者、审查者、裁判有相关盲点，“同一个模型的四个副本只是一个更贵的审查者”；先审测试改动；拒收没有目的、测试输出和运行证明的 PR。（文中部分数据来自厂商，未核实）
- **HumanLayer / Dex Horthy**：研究 → 计划 → 实现；上下文利用率保持在 40%–60%；人类的审查力度应集中在研究和计划上。（经搜索摘要获取）
- **Geoffrey Huntley（Ralph 循环）**：每轮一个任务，用测试、类型检查和静态分析作为反压；代理出错就补一条规则。一份有缺陷的 spec 浪费了约一个月。
- **Cognition《Don't Build Multi-Agents》**：共享完整轨迹，避免互相冲突的隐式决策；推荐单线程线性代理。与 Anthropic 的共识是：编码任务不适合多个子代理并行写代码。
- **Simon Willison**：红绿 TDD，先写失败的测试并确认失败，再实现。（摘要级）
- **Kiro**：requirements / design / tasks 三段式 spec，带人类审批门。（未核实）

## 分歧与取舍
- 单代理还是多代理：本项目写代码单线程，检索和审查并行。
- 重 harness 还是轻 harness：先重后轻，每次模型升级后按 Anthropic 的做法逐个移除组件再测。
- 合并门槛：OpenAI 在高吞吐场景下合并门槛放得较松；本项目低风险任务可自动合并，高风险和 harness 改动要人类标签。

## 未覆盖
Mitchell Hashimoto、Factory、Sourcegraph Amp、Steve Yegge、OpenAI《A practical guide to building agents》未调研；LLM 裁判偏差的论文只看到了摘要。
