# AGENTS.md：zach-agent 工作地图

这是 AI 代理的入口文件，Claude Code 和 Antigravity 都会读。这里只写读代码看不出来的东西，细节去 docs/ 按需查。本文件受保护，改动需要人类开启 harness 模式。

## 项目
基于 Tauri 2 的桌面 AI agent 应用。前端 TypeScript + React（Vite + Bun），后端 Rust（根 Cargo Workspace：微内核 crates/agent-core/ 与桌面壳 src-tauri/）。
**项目语言是中文**：文档、代码注释、提交信息、PR 描述、日志与审查意见都用中文。标识符、文件名用英文。

`hx` 指 `python harness/bin/hx.py`，所有状态操作都通过它完成。

## 每次会话的固定流程
1. 读启动简报（SessionStart 钩子自动注入；也可以手动运行 `hx boot`）。
2. 一次只做一个任务：`hx task next`，然后 `hx task start T-xxx --cli claude|agy`。没有任务就停下，不要自己发明。
3. 先读该任务的 spec 和验收项，再动手。spec 有歧义就写进 spec 的“待澄清”并 `hx task block`，不要猜。
4. 在分支 `task/T-xxx` 上工作。先写会失败的测试，确认它失败，再实现到通过。
5. 收尾：`hx verify --full` 全绿，提交，再跑一次 `hx verify --full`，然后 `hx task submit T-xxx`，最后 `hx log`。
6. 审查由另一个模型完成（`hx review run T-xxx --cli <另一个>`），通过后 `hx task done T-xxx`。

上下文用到一半左右时：先 `hx log` 写清交接（做到哪、下一步、坑在哪），再压缩或开新会话。不要硬撑到上下文用尽。

## 硬规则（钩子和 CI 会机械拦截）
- 受保护路径：harness/、.claude/、.agents/、.githooks/、.github/、AGENTS.md、CLAUDE.md。对 harness 的改进建议写进 docs/exec-plans/harness-backlog.md。
- harness/state/（任务、进度、回执、审查）只能通过 hx 修改。
- 禁止：`--no-verify`、强推、直接推 main、`git reset --hard`、打 tag 或发布、读 .env。
- Stop 钩子：有改动却没有匹配的验证回执，会话不允许结束。
- 测试只能加强：禁止新增 skip/only/`#[ignore]`，禁止删测试文件、净减少断言。
- 提交信息：`类型(范围): 中文描述`；feat/fix/refactor/perf 必须带 `Task: T-xxx` trailer。
- TODO 必须带任务号，如 `TODO(T-012)`。禁止占位实现（`todo!()`、`unimplemented!()`、“稍后实现”）。
- TypeScript 禁止 `any` 和 `@ts-ignore`；eslint-disable 必须写原因。

## 完成的定义
以下全部满足才算完成，缺一项就不要说“完成了”：
- 验收项的 check 命令全部通过，且你看到了输出。
- `hx verify --full` 回执与当前代码一致且通过。
- 跨模型审查 approve，没有 blocker/major。
- spec、架构文档与代码一致；新的技术决策写了 ADR。
- 进度日志里的证据可复核：写命令和数字，不写“已测试”。

## 文档地图
| 需要什么 | 去哪里 |
|---|---|
| 产品要做什么、为谁做 | [docs/product/](docs/product/README.md) |
| 架构、分层、技术决策 | [架构总览](docs/architecture/overview.md)、[ADR](docs/architecture/adr/README.md) |
| 任务的详细规格 | [docs/specs/](docs/specs/README.md) |
| 跨任务计划、技术债、harness 改进 | [docs/exec-plans/](docs/exec-plans/README.md) |
| 审查标准、写作规范、质量评分 | [docs/quality/](docs/quality/review-rubric.md) |
| 发布、无人值守循环、人类职责 | [docs/runbooks/](docs/runbooks/README.md) |
| harness 为什么这样设计 | [ADR-0001](docs/architecture/adr/0001-agent-harness.md) |

## 分工（详见 docs/runbooks/multi-agent.md）
- 主会话是实现者：一个任务一个上下文，写代码、写测试。
- 子代理：planner 拆任务，explorer 只读检索，reviewer 独立审查，evaluator 跑端到端验收，gardener 维护文档。
- 写代码不并行：同一时间只有一个代理改同一组文件。并行只用于只读检索和审查。
- 审查必须跨模型：Claude 写的交给 Antigravity（Gemini）审，反之亦然。

## 写作风格（详见 docs/quality/anti-slop.md）
- 写事实、数字、文件位置。不写套话、不自夸、不用 emoji。
- 注释解释为什么，不复述代码做了什么。
- 汇报结果时先说结论；失败和没做的事要明说。

## 常用命令
```
hx boot | hx task next | hx task show T-xxx
hx verify --fast            # 改动过程中
hx verify --full            # 提交前后
hx log --task T-xxx --did "..." --evidence "`命令` 结果" --next "..."
hx inbox | hx stats | hx archive   # 收件箱、窗口统计、里程碑归档
bun run dev | bun run tauri dev   # 工程骨架完成后可用（T-001）
```
