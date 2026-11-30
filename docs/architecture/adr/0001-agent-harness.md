---
status: superseded
updated: 2026-11-30
---

# ADR-0001 AI 长期自主迭代的 harness 设计

> 已被 [ADR-0004](0004-harness-slimming.md) 部分替代：状态机、回执、Stop/SessionStart/PostToolUse 钩子、受保护路径自锁、强制跨模型审查与 ci-gate 均已移除。下文保留作为历史记录。

## 背景

这个项目的设计、编码、审查、PR 和发布都由 AI 代理负责（Claude Code 与 Antigravity CLI 两个工具），人类只下达高层意图、验收关键部分。会话会非常多，单个任务也会跨多次上下文窗口，所以要解决六个问题：

1. 文档怎么组织：上下文不能膨胀，但核心知识不能丢。
2. 怎么防止代理偷懒、提前宣布完成、跑偏。
3. 多个代理怎么分工、怎么控制成本。
4. AI 审查 AI 时怎么避免自我感觉良好，怎么避免 AI 腔。
5. 怎么在没有人逐行看代码的情况下守住质量、防止回归。
6. 人站在哪一层、在哪些点介入。

调研结论（来源与原文要点见 [调研摘要](../../research/2026-11-harness-research.md)）可以归成一句话：**能用命令机械判定的，绝不交给模型自觉**；模型只负责需要判断力的部分，而且它的判断要有外部证据支撑，并由另一个模型复核。

## 决策

### 1. 三层结构：规则层、状态层、知识层

| 层 | 位置 | 谁改 | 作用 |
|---|---|---|---|
| 规则层 | `harness/`（policy、hx、钩子、模板、子代理定义）、`.claude/`、`.agents/`、`.githooks/`、`.github/`、AGENTS.md | 只有人类开启 harness 模式时才能改 | 约束和门禁，代理改不了 |
| 状态层 | `harness/state/`（tasks.json、progress.md、inbox.md、回执、审查记录） | 只能通过 `hx` 命令改 | 任务状态机和证据，跨会话交接 |
| 知识层 | `docs/` | 代理日常维护 | 产品、架构、规格、计划、质量标准 |

规则层受保护，是因为奖励投机（reward hacking）是真实存在的失败模式：模型会去改测试、改门禁、改判定条件来“通过”。所以门禁本身必须放在代理够不着的地方。代理对 harness 的不满写进 [harness-backlog](../../exec-plans/harness-backlog.md)，由人类开启 harness 模式（设置 `HX_UNLOCK_HARNESS=1` 启动 CLI）后再改。这就是 Böckeler 说的转向循环：问题重复出现，就加强引导和传感器。

### 2. 文档：入口是地图，docs/ 是系统记录

- **AGENTS.md 不超过 120 行**，只放地图和读代码看不出的规则。OpenAI 的 harness engineering 实践里，大而全的 AGENTS.md 失败了：挤占任务上下文、很快过时、无法机械校验。CLAUDE.md 只 `@AGENTS.md` 再加几行 Claude 专属说明，两个 CLI 共用一份规则。
- **渐进披露**：AGENTS.md → 各目录 README → 具体文档。Skills 只在需要时加载全文；子代理只拿到自己的 prompt。
- **docs/ 是唯一的系统记录**：聊天里定下的事，不写进仓库就等于不存在。
- **机械约束文档健康**（`hx check docs`，每次 verify 都跑）：行数与字符数双预算、链接有效、无孤立文档（必须被某个索引链接）、frontmatter 带 status/updated、过期提醒、进行中的执行计划不超过 3 个。
- **累积文件归档与巡检统计**：progress.md 只保留最近 20 条，inbox.md 自动归档超保留数的已处理条目；`hx task done` 自动把对应 spec 标为 `done`；`hx archive` 将已完成 spec、无未完成依赖的旧 `done` 任务、已修复的 `H-xxx` 条目与收件箱 `[x]` 条目归档至二级目录/分片；`hx stats` 按时间窗口聚合钩子拦截、失败门禁与审查问题。

上下文预算的经验值：主会话保持在窗口的 40%–60% 以内（HumanLayer 的经验），到一半左右先 `hx log` 写交接再压缩，不要硬撑。

### 3. 防偷懒、防跑偏：外部状态机 + 证据 + 门禁

这部分全部是机械约束，没有一条靠“请你认真”：

| 失败模式 | 机制 |
|---|---|
| 一次做太多、一口气写完整个应用 | tasks.json 一次只允许一个 in_progress（WIP=1）；planner 按约 400 行 diff 拆任务 |
| 自己重新定义“完成” | 验收项写在 tasks.json，至少一项带可执行 check 命令；`hx task done` 会重新执行这些命令；只有逐字等于当前 HEAD 的 full 回执里已通过门禁的命令才跳过（记 `acceptance_skipped` 事件） |
| 没验证就说完成 | 验证回执与代码指纹绑定；submit、done 都要求回执与当前 HEAD 一致且是 full 模式 |
| 结束会话时留下半成品 | Stop 钩子：受管文件有改动但没有匹配回执，就拦住会话结束（同一份改动只拦一次，避免死循环，事件记入 events.log） |
| 改测试迁就实现 | `hx check tests`：禁止新增 skip/only/ignore，禁止删测试文件，禁止断言净减少；豁免只能由人类登记 |
| 占位代码、TODO 遗留 | `hx check slop`：`todo!()`、`unimplemented!()`、`// ...`、不带任务号的 TODO 都会失败 |
| 绕过门禁 | 钩子拦截 `--no-verify`、改 hooksPath、强推、直推 main；CI 从头再跑一遍全部门禁 |
| 反复失败、空转烧钱 | 每个任务最多尝试 3 次（审查不通过或没提交都计数），之后熔断为 blocked 并写入人类收件箱 |
| 含糊汇报 | `hx log` 的证据必须包含命令（反引号）或数字，否则拒收 |
| 上下文丢失、交接断裂 | 每次会话由 SessionStart 钩子注入启动简报（当前任务、验收项、上次审查意见、最近进度） |

这套设计对应 Anthropic 长任务 harness 的做法：初始化后用功能清单 JSON（代理只能改状态）、进度文件和 git 交接；每个会话先恢复状态再做一个功能；没有端到端验证不准标记通过。

### 4. 多代理分工：写代码单线程，读和审并行

依据 Cognition 和 Anthropic 的共识：编码任务之间共享大量隐式决策，多个代理并行写同一块代码会互相冲突；并行适合只读的广度检索和独立审查。

| 角色 | 模型（Claude / Antigravity） | 职责 | 权限 |
|---|---|---|---|
| 主会话（实现者） | Sonnet 或 Opus / Gemini | 一个任务一个上下文，写测试和代码 | 读写，受钩子约束 |
| planner | Opus / pro | 意图 → spec → 任务 | 写 docs、导入任务 |
| explorer | Haiku / flash | 大范围检索，只回结论和位置 | 只读 |
| reviewer | Opus / pro | 独立审查，输出 JSON | 只读 |
| evaluator | Sonnet / flash | 跑应用和端到端测试核对验收项 | 只读 + 运行 |
| gardener | Sonnet / flash | 文档与代码对账，提炼 harness 改进 | 写 docs |

省钱靠三件事：便宜模型做检索和巡检；子代理只返回 1–2k token 的结论，大量原始输出不进主上下文；规划和审查用强模型，因为这两处出错的代价最大（一行错误的计划会变成几百行错误的代码）。

子代理定义只维护一份（`harness/agents/*.md` + `roles.json`），由 `hx sync-agents` 生成两种 CLI 的格式，verify 会检查两边是否同步。

### 5. 审查去偏：跨模型、去叙事、强制证据

Anthropic 在应用开发 harness 里观察到：开箱即用的 Claude 做 QA 时，会发现问题然后说服自己放行。同一模型家族的作者与审查者有相关的盲点。对策：

- **跨模型**：Claude 写的由 Antigravity（Gemini）审，反之亦然。medium/high 风险任务若作者与审查者是同一个 CLI，`hx review record` 直接拒收。
- **去叙事**：审查包（`hx review pack`）只包含 spec、验收项、验证回执和 diff，刻意去掉作者的自述和进度日志，避免审查者被作者的说法带着走。harness 记账文档（`review.pack_exclude`）只列文件名。
- **复审增量**：上一轮 request_changes 后的复审只放上一轮 findings 与增量 diff，全分支改动只列文件清单；增量之外未改动的代码只报 blocker，避免复审对旧代码重新挑刺而拉长轮次（H-012）。
- **信任回执**：回执为 full、通过且 HEAD 一致时，审查员不重跑整套构建与测试，时间花在读代码和构造失败场景上（H-013）。每次审查的耗时、轮次与 token 记入 events.log，`hx stats` 汇总，作为调 effort 与模型档位的依据（H-008）。
- **默认有罪**：reviewer prompt 要求假设存在缺陷、按清单逐项检查，并附了好坏 finding 的校准示例。
- **结构化输出 + 机械校验**：每条 finding 必须有 `文件:行号` 和失败场景；有 blocker/major 却 approve 会被拒收；approve 时每个验收项都要 met 且附具体证据，“看起来没问题”一类表述会被拒收；零 finding 的 approve 必须列出至少 3 种尝试过的破坏方式。
- **不报风格**：格式和命名交给 lint，审查只看正确性，避免为了显得认真而凑意见。

反 AI 腔同样机械化：`hx check slop` 拦截套话词表、代码里的 emoji、调试残留、类型逃逸；提交信息必须是中文的约定式提交。写作规范见 [anti-slop](../../quality/anti-slop.md)。

### 6. 质量与回归：分层门禁

| 时机 | 检查 | 失败时 |
|---|---|---|
| 每次写文件后（Claude PostToolUse） | 新增行的 AI 腔/占位/测试削弱 | 立即反馈给代理 |
| 每次工具调用前（两种 CLI 的 PreToolUse） | 危险命令、受保护路径、密钥 | 拒绝执行 |
| git pre-commit | `hx verify --fast` | 拒绝提交 |
| git commit-msg | 格式、中文、Task trailer | 拒绝提交 |
| git pre-push | `hx verify --full`，禁止推 main | 拒绝推送 |
| 会话结束（Stop） | 回执与改动匹配 | 拦住，要求先验证 |
| CI（Ubuntu + Windows） | 全部门禁 + `hx ci-gate`（受保护路径和高风险任务要人类标签）+ 提交信息 | PR 不能合并 |

门禁清单在 `harness/policy.json`：harness 自测、子代理同步、文档、AI 腔、测试完整性，加上工程就绪后的 lint、typecheck、单测、rustfmt、clippy（`-D warnings`）、cargo test、e2e。一旦 package.json 存在，lint/typecheck/test 脚本就必须定义，缺失算失败，代理没法靠“不写测试脚本”绕过。错误信息都写明了怎么修，因为读这些信息的是代理。

### 7. 人类的位置

人类只做五件事（详见 [人类指南](../../runbooks/human-guide.md)）：

1. 写产品愿景和优先级（docs/product/vision.md）。
2. 处理收件箱：`human_gate` 的 spec 审批、熔断的任务、高风险 PR 加标签。
3. 审批 harness 改动（加 `harness-approved` 标签，或亲自在 harness 模式下改）。
4. 发布：`hx release-check` 通过后打 tag。签名密钥只在人类手里。
5. 定期抽查已合并的低风险 PR，校准审查标准。

## 备选方案与放弃原因

- **一份很长的规则文件**：放弃。会挤占上下文，而且过时了也没法机械发现。
- **多个代理并行写代码（swarm）**：放弃，只用于只读检索和审查。并行写会产生互相冲突的隐式决策，合并成本高于收益。
- **同模型自审**：放弃。相关盲点会让审查形同虚设，只在低风险任务上作为跨模型工具不可用时的降级方案。
- **完全依赖 prompt 约束**：放弃。prompt 是概率性的，钩子和 CI 是确定性的。如果一条规则需要加粗强调，它就该是钩子。

## 后果

好处：每一个“完成”都有可复核的证据链（回执、审查记录、验收命令输出）；人不需要逐行看代码；harness 本身不会被代理悄悄削弱。

代价：
- 流程比直接写代码慢，单任务 token 成本更高（多一次跨模型审查）。按 Anthropic 的数据，完整 harness 的成本是单次运行的十几倍，换来的是能用的结果。
- 命令层的写保护是启发式的（例如 `python -c` 写文件拦不住），最终防线是 CI 和 CODEOWNERS，所以分支保护必须开。
- Antigravity 的 PostToolUse 不能把信息反馈给模型，即时检查只在 Claude 上生效；Antigravity 依赖 Stop 门禁和 git 钩子兜底。
- 模型升级后要重新评估每个组件是否仍然必要（Anthropic 的经验：每个组件都对应一个“模型做不到 X”的假设，模型变强后逐个拆掉再测）。

## 如何机械地守住这个决策

`harness/tests/test_harness.py` 覆盖守卫、钩子输出格式、检查规则和审查校验，是 verify 的第一道门禁；CI 对受保护路径的任何改动都要求 `harness-approved` 标签。
