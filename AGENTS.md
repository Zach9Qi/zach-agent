# AGENTS.md：zach-agent 工作地图

这是 AI 代理的入口文件，Claude Code 和 Antigravity 都会读。这里只写读代码看不出来的东西，细节去 docs/ 按需查。

## 项目
基于 Tauri 2 的桌面 AI agent 应用。前端 TypeScript + React（Vite + Bun），后端 Rust（根 Cargo Workspace：微内核 crates/agent-core/ 与桌面壳 src-tauri/）。
**项目语言是中文**：文档、代码注释、提交信息、PR 描述与审查意见都用中文。标识符、文件名用英文。

## 工作流程
1. **恢复现场**：新会话开始先核对 `SessionStart` 注入的简报（或跑 `python harness/bin/hx.py handoff`），确认当前分支、最近提交与交接状态再动手。
2. 任务来自 [docs/specs/README.md](docs/specs/README.md) 的任务表。一次只做一个；没有任务就停下问人，不要自己发明。
3. 先读该任务的 spec 和验收项。spec 有歧义就写进 spec 的“待澄清”并告诉人类，不要猜。
4. 从 main 拉分支（如 `task/T-xxx-短名`）。TDD：先写会失败的测试，跑一次确认它失败，再实现到通过。
5. 改动过程中跑相关的快速检查（见下方命令）。提交时 pre-commit 自动跑 lint、typecheck、rs-fmt、slop、tests-integrity、docs；推送时 pre-push 跑全量单测和 clippy。
6. **会话交接**：改动代码、提交后、纯讨论达成关键结论，或上下文快满准备切换前，按 `harness/templates/handoff.md` 覆写当前分支的本机交接 `.handoffs/<分支slug>.md`（≤ 60 行 / 3000 字符，不入库；路径可用 `hx handoff --path` 查）。
7. **审查**：门禁全绿后、开 PR 前跑 `python harness/bin/hx.py review-needed`。输出“必须调用 reviewer”（任务 risk 为 medium/high，或改到 `policy.json` 的 `review.required_paths`）就调用 reviewer，修到 reviewer 给出 `approve` 为止；最多 3 轮，仍未通过就把审查行结尾写成“最终结论：交人类决定”并告诉人类。判定为不强制时，普通纯文档改动不审，定义公共契约的纯文档仍按 [multi-agent](docs/runbooks/multi-agent.md) 调用。`gate_gap` 要连同机械检查一起补上。
8. 验收通过准备提 PR 时，在同一 PR 内把任务表和对应 spec frontmatter 改为 `done`。正文按 `.github/pull_request_template.md` 写进文件，用 `gh pr create --body-file <文件>` 开 PR，CI 绿了再请求合并。

## 硬规则（钩子、git 钩子和 CI 会机械拦截）
- PreToolUse 钩子拦截：读取 `.env`、`secrets/` 等密钥文件；`rm -rf` 根目录/家目录/当前目录、`git reset --hard`、`--no-verify` 或改 hooksPath、强推、直推 main。
- SessionStart / Stop 钩子：新会话自动注入简报；本轮改了文件或非主分支有新提交但未更新 `.handoffs/<分支slug>.md`（或超 60 行预算）时，Stop 钩子会拦一次要求覆写交接。
- PR 正文门禁（钩子拦 `gh pr create/edit`，CI 的 `pr-body` 复核）：正文必须经 `--body-file` 传入，模板四节齐全；需审查的改动，“证据”里的“- 审查：”行须写明 reviewer 各轮结论，并以“最终结论：approve”结尾。`review-waived` 标签只能由人类添加。
- 测试只能加强：禁止新增 skip/only/`#[ignore]`，禁止删测试文件、净减少断言（`hx check tests`）。确需豁免由人类登记在 harness/test-waivers.json。
- 提交信息：`类型(范围): 中文描述`，类型取 feat/fix/refactor/perf/test/docs/build/ci/chore/revert，标题不超过 72 字符。
- TODO 必须带任务号，如 `TODO(T-012)`。禁止占位实现（`todo!()`、`unimplemented!()`、“稍后实现”）。
- TypeScript 禁止 `any` 和 `@ts-ignore`；eslint-disable 必须写原因。
- 不打 tag、不发布，发布由人类执行（见 [release](docs/runbooks/release.md)）。

## 完成的定义
- 验收项的检查命令全部通过，且你看到了输出。
- pre-commit、pre-push 通过，PR 上 CI 全绿。
- spec、架构文档与代码一致；新的技术决策写了 ADR。
- 汇报里的证据可复核：写命令和数字，不写“已测试”。

## 文档地图
| 需要什么 | 去哪里 |
|---|---|
| 产品要做什么、为谁做 | [docs/product/](docs/product/README.md) |
| UI 风格、Token 与防 AI 味视觉规范 | [docs/design/](docs/design/README.md)、[ADR-0006](docs/architecture/adr/0006-ui-design-system-and-harness.md) |
| 架构、分层、技术决策 | [架构总览](docs/architecture/overview.md)、[ADR](docs/architecture/adr/README.md) |
| 任务表与详细规格 | [docs/specs/](docs/specs/README.md) |
| 跨任务计划、技术债、harness 改进 | [docs/exec-plans/](docs/exec-plans/README.md) |
| 审查标准、写作规范、质量评分 | [docs/quality/](docs/quality/review-rubric.md) |
| 发布、人类职责、子代理分工 | [docs/runbooks/](docs/runbooks/README.md) |
| harness 为什么是现在这样 | [ADR-0004](docs/architecture/adr/0004-harness-slimming.md)、[ADR-0005](docs/architecture/adr/0005-branch-isolated-session-handoff.md) |

## 子代理（详见 docs/runbooks/multi-agent.md）
- 主会话是实现者：写代码、写测试。
- planner 拆任务写 spec，explorer 只读检索，reviewer 独立审查，evaluator 跑端到端验收，gardener 维护文档。
- 写代码不并行：同一时间只有一个代理改同一组文件。并行只用于只读检索和审查。

## 写作风格（详见 docs/quality/anti-slop.md）
- 写事实、数字、文件位置。不写套话、不自夸、不用 emoji。
- 注释解释为什么，不复述代码做了什么。
- 汇报结果时先说结论；失败和没做的事要明说。

## 常用命令
```
bun run lint | bun run typecheck | bun run test      # 前端
cargo fmt --all | cargo clippy --workspace --all-targets -- -D warnings | cargo test --workspace
python harness/bin/hx.py check slop|tests|docs       # 机械检查
python harness/bin/hx.py review-needed               # 开 PR 前判定是否必须调用 reviewer
python harness/bin/hx.py check pr --body-file F      # 自查 PR 正文（CI 的 pr-body 同款）
python harness/bin/hx.py handoff [--path|--prune]    # 查看交接简报 / 路径 / 清理已删分支旧交接
python harness/bin/hx.py sync-agents                 # 改了 harness/agents/ 后重新生成子代理
python harness/bin/hx.py setup                       # 新克隆后安装 git 钩子
bun run dev | bun run tauri dev
```
