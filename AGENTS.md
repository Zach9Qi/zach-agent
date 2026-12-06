# AGENTS.md：zach-agent 工作地图

Tauri 2 桌面 AI agent。前端 TS + React（Vite + Bun），后端 Rust（`crates/*` 与 `src-tauri/`）。
项目语言中文（文档、注释、提交、PR、审查），标识符与文件名英文。

## 流程
1. **取任务**：先核对 `SessionStart` 简报，取 [docs/specs/README.md](docs/specs/README.md) 中 frontmatter 为 `todo` 且依赖已完成的第一个任务；没有就问人。歧义写进 spec“待澄清”并问人，不猜。
2. **分支与 TDD**：从 `main` 拉分支（`task/T-xxx-短名`，文档/基建用 `docs/`、`chore/`）。改既有模块先写失败测试；需要并行且改动互不相交时用原生 `git worktree` 或 Claude `EnterWorktree`。非 `high` 契约批次不单开文档 PR，`medium` 任务的 spec 与实现放同一 PR。
3. **门禁**：改完跑 `python harness/bin/hx.py gate`，全绿再继续（汇报附可复核的命令与数字，失败和未做项明说）。
4. **审查**：门禁全绿后按风险等级（见 [操作手册](docs/runbooks/README.md)）：`low` 不审（新增 `design-waiver` 按 `medium` 审）；`medium` 首轮 1 次，有 `blocker` 则复审（最多 3 轮，第 3 轮仍有 `blocker` 交人类），首轮 0 `blocker` 仅余 `major` 时若修复改写了有状态生产逻辑（交互 hook、计时器、状态机、异步控制流，或修复生产代码 > 30 行）须补 1 轮增量复审（复审 0 `blocker` 即停），其余直接停审并由作者修复、在 PR 描述逐条附“finding → 修复提交 → 约束测试名”；`high` 最多 3 轮，approve 即停；`harness` 放宽类按 `high` 审并交人类合并，其余按 `medium` 审。调用 `reviewer` 给 spec 路径与 diff 范围，不给作者自述；`gate_gap` 须补检查或入 backlog。
5. **合并**：同 PR 把对应 spec frontmatter 改为 `done`。CI 全绿且满足对应风险等级审查条件（`low`（无新增 `design-waiver`）免审；`medium`/非放宽 `harness` 已 approve，或按第 4 步完成应有复审后 0 `blocker` 且剩余 `major` 已逐条附修复提交与约束测试名；`high` 已 approve）后自行 `gh pr merge <号> --squash --delete-branch --match-head-commit <40位已验证 HEAD>`。发布 PR、放宽门禁/守卫/审查或合并授权（删减门禁命令、放宽 `policy.json`/`.claude/settings.json`/`.agents/hooks.json`/`.pi/extensions/hx/index.ts` 规则、新增 `test-waivers` 豁免或放宽本流程审查与合并条件）或 PR 写明须人类拍板时交人类合并。
6. **会话交接（git 即交接）**：结束会话前，未提交的改动二选一：提交到分支（WIP 可，如 `chore(wip): T-0xx 完成存储层`），或按 `harness/templates/handoff.md` 写 `.handoffs/<分支slug>.md`（≤ 20 行）。待人类决定的写进 PR 描述或 spec“待澄清”。

## 红线
- 不直推 `main`，不强推，不 `--no-verify`，不打 tag，不发布（见 [操作手册](docs/runbooks/README.md)）。
- 提交信息 `类型(范围): 中文描述`（≤ 72 字符，类型取 feat/fix/refactor/perf/test/docs/build/ci/chore/revert）。测试只能加强（豁免记在 `harness/test-waivers.json`）。
- 首个正式版本前不做兼容：接口、IPC、Schema 直接改，旧本地库删除重建。
- TODO 带任务号（`TODO(T-012)`）；禁占位实现（`todo!()`、`unimplemented!()`）；TS 禁 `any`/`@ts-ignore`；`eslint-disable` 写原因；写作不用套话和 emoji。
- PowerShell 5.1 禁 `&&`（分步或查 `$LASTEXITCODE`）；不假设 `rg` 存在；读中文用内置工具。
- harness 改动：里程碑中途只修阻塞性 bug，其余记进 [harness-backlog.md](docs/exec-plans/harness-backlog.md)，里程碑结束统一处理。

## 文档地图
- 产品与设计：[docs/product/](docs/product/README.md)、[docs/design/](docs/design/README.md)、[ADR-0006](docs/architecture/adr/0006-ui-design-system-and-harness.md)
- 架构与任务：[架构总览](docs/architecture/overview.md)、[ADR](docs/architecture/adr/README.md)、[任务表](docs/specs/README.md)、[执行计划](docs/exec-plans/README.md)
- 质量与运维：[操作手册](docs/runbooks/README.md)、[审查标准](docs/quality/review-rubric.md)、[写作规范](docs/quality/anti-slop.md)、[reviewer 提示](harness/agents/reviewer.md)
