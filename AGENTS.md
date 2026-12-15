# AGENTS.md：zach-agent 工作地图

Tauri 2 桌面 AI agent（TS + React / Vite + Bun；Rust `crates/*` 与 `src-tauri/`）。语言中文，标识符与文件名英文；已注入本文件时按需读手册/策略，不每次开局全量冷读。

## 流程
1. **取任务**：看 `SessionStart` 简报，取 [docs/specs/README.md](docs/specs/README.md) 中 `todo` 且依赖完成的任务；无则问人，歧义写进 spec“待澄清”。**单会话最多交付 1 个中/大型功能 PR**（续推下个 PR 前新开会话或 `/compact`，大范围阅读优先用 `explorer` 防 512k 撞墙）。口头新交互/视觉大改先用 3～5 要点确认语义、显隐与边界；**涉桌面交互/新面板的多批次改造，先交最小可运行垂直切片给人类实测后再铺开后续批次**；涉后端/IPC 与纯 UI 拆 PR。
2. **分支与测试**：从 `main` 拉分支（`task/T-xxx-短名`，文档/基建 `docs/`、`chore/`，小改 `feat/`、`fix/`），互不相交并行用 `git worktree` 或 `EnterWorktree`。按 [测试策略](docs/quality/testing-strategy.md) 分级与单一归属层写测试（`high`/核心先写失败测试，`low` 免强补测，禁跨层重复与锁类名）。人类局部 `low` 改动免 spec；非 `high` 契约批次不单开文档 PR，`medium` 的 spec 与实现同 PR。
3. **门禁**：编码中途只跑定向单测或 `hx gate --fast`，仅提交前与修完审查后各跑一次完整 `python harness/bin/hx.py gate`（按域过滤，静态并行、重型串行）；改顶层布局/滚动壳层推 PR 前必跑定向 `e2e/smoke.spec.ts`；全绿再继续（汇报附命令与数字）。
4. **审查**：门禁全绿后按 [操作手册](docs/runbooks/README.md) 分级送审：`low`（局部小改/默认行为/文案/样式/文档/补测，生产 diff ≤ 150 行且不碰高风险域、ADR、顶层壳层与 `design-waiver`）免审；`medium`/非放宽 `harness` 审 1 轮，仅 `blocker` 复审（最多 2 轮，未过交人类），0 `blocker` 余 `major` 自修并在 PR 附“finding → 提交 → 验证”；`high`/放宽类 `harness` 遇 `blocker`/`major` 均复审至多 2 轮（`approve` 即停，未过交人类）。调 `reviewer` 只给边界与 diff，不给自述；`gate_gap` 补检查或入 backlog。
5. **合并**：同 PR 改 spec frontmatter 为 `done`。CI 全绿且达审查条件（`low` 免审；`medium`/非放宽 `harness` 已 `approve` 或 0 `blocker` 附 `major` 修复证据；`high` 已 `approve`）后 `gh pr merge <号> --squash --delete-branch --match-head-commit <40位SHA>`。发布、放宽门禁/守卫/审查或合并授权（删门禁、放宽 `policy.json`/`.claude/settings.json`/`.agents/hooks.json`/`.pi/extensions/hx/index.ts`、新增 `test-waivers`）或需人类拍板时交人类合并。
6. **会话交接（git 即交接）**：agy 侧取消阻塞型 `Stop` 钩子、仅留 `SessionStart` 只读简报，`PreToolUse` 仅守 `run_command`（Claude/pi 侧仍留 `Stop`）。结束会话前须自觉把未提交半成品提交到分支（WIP 如 `chore(wip): T-0xx ...`）或按 `harness/templates/handoff.md` 写 `.handoffs/<分支slug>.md`（≤ 20 行）；待拍板事项写入 PR 或 spec“待澄清”。

## 红线
- 不直推 `main`，不强推，不 `--no-verify`，不打 tag，不发布（见 [操作手册](docs/runbooks/README.md)）。
- 提交信息 `类型(范围): 中文描述`（≤ 72 字符，类型 feat/fix/refactor/perf/test/docs/build/ci/chore/revert）。禁跳过测试或擅删测试文件（豁免记 `harness/test-waivers.json`）。
- 首个正式版本前不做兼容：接口、IPC、Schema 直接改，旧本地库删除重建。
- TODO 带任务号（`TODO(T-012)`）；禁占位实现（`todo!()`、`unimplemented!()`）；TS 禁 `any`/`@ts-ignore`；`eslint-disable` 写原因；写作不用套话和 emoji。
- PowerShell 5.1 禁 `&&`（分步或查 `$LASTEXITCODE`）；不假设 `rg` 存在；读中文用内置工具。
- harness 改动：里程碑中途只修阻塞性 bug，其余记进 [harness-backlog.md](docs/exec-plans/harness-backlog.md)，里程碑结束统一处理。

## 文档地图
- 产品与设计：[docs/product/](docs/product/README.md)、[docs/design/](docs/design/README.md)、[ADR-0006](docs/architecture/adr/0006-ui-design-system-and-harness.md)
- 架构与任务：[架构总览](docs/architecture/overview.md)、[ADR](docs/architecture/adr/README.md)、[任务表](docs/specs/README.md)、[执行计划](docs/exec-plans/README.md)
- 质量与运维：[操作手册](docs/runbooks/README.md)、[测试策略](docs/quality/testing-strategy.md)、[审查标准](docs/quality/review-rubric.md)、[写作规范](docs/quality/anti-slop.md)、[reviewer 提示](harness/agents/reviewer.md)
