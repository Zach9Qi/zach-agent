# AGENTS.md：zach-agent 工作地图

AI 代理入口文件（Claude Code、Antigravity 与 pi 共用）。只写读代码看不出的约定，细节按需查 `docs/`。

## 项目
Tauri 2 桌面 AI agent 应用。前端 TypeScript + React（Vite + Bun），后端 Rust（根 Cargo Workspace：`crates/*` 与 `src-tauri/`）。
**项目语言是中文**：文档、注释、提交信息、PR 描述与审查意见用中文；标识符与文件名用英文。

## 工作流程
1. **恢复现场**：先核对 `SessionStart` 简报（已标“无需重读”时不重读交接文件；摘要有省略时按需读 `.handoffs/<分支slug>.md` 或跑 `hx handoff --full`）。
2. **取任务与并行**：任务来自 [docs/specs/README.md](docs/specs/README.md)，无任务停下问人。同工作区写代码不并行；互不相交任务用 `hx worktree add <分支>` 开独立工作区（各 worktree 独立 `.handoffs/`）。
3. **读 spec 与 TDD**：歧义写进 spec“待澄清”并问人，不猜；从 `main` 拉分支（任务 `task/T-xxx-短名`，文档/基建 `docs/...` 或 `chore/...`；钩子不限分支前缀，仅禁直推 `main`），改既有模块先写失败测试，新建独立 crate 可先搭编译骨架再红→绿。
4. **会话交接**：改动代码、达成关键结论或切换会话前，按 `harness/templates/handoff.md` 覆写本工作区交接文件（路径用 `hx handoff --path`）；本轮有提交时在最后一次提交**之后**再覆写（Stop 钩子要求交接不早于本轮的改动与提交）。≤ 30 行 / 1500 字符，只记现场、阻塞与下一步，不复述已提交 PR 明细。
5. **独立审查**：门禁全绿后按需调用 `reviewer` 静态审查（跨模块、公共接口、安全/IPC，或契约级 ADR 与基础 spec；普通纯文档改动不审，见 [multi-agent](docs/runbooks/multi-agent.md)），已 approve 仅余 minor 不再复审，最多 3 轮；`gate_gap` 须补检查或入 backlog。
6. **收尾与合并**：同 PR 用 `hx sync-specs` 同步任务表与 spec `done`；汇报先说结论并附可复核的命令与数字（不写“已测试”，失败和未做项明说）。CI 全绿且需审查的已获 reviewer 最终 approve 后，代理自行 `gh pr merge <号> --squash --delete-branch --match-head-commit <40位已验证 HEAD>` 合并，不再请求人类；改 harness 本身同样适用；发布 PR、放宽门禁或守卫（删减 pre-commit/pre-push/CI 命令、放宽 `policy.json`/`.claude/settings.json`/`.agents/hooks.json` 规则、新增 `test-waivers` 豁免或放宽本条第 6 步授权）或 PR 写明须人类拍板时交人类合并。

## 编码与提交红线
- 禁止直推 `main`；不打 tag、不发布（见 [release](docs/runbooks/release.md)）。
- 提交信息：`类型(范围): 中文描述`（≤ 72 字符，类型取 feat/fix/refactor/perf/test/docs/build/ci/chore/revert）。
- 测试只能加强：禁新增 skip/only/`#[ignore]`、删测试文件或净减断言（豁免记在 `harness/test-waivers.json`）。
- 发布前不做兼容：首个正式版本（人类打出首个 `v*` tag）前，代码接口、IPC 契约与持久化 Schema 直接破坏性修改，不写迁移、兼容层、废弃别名或旧数据兜底，旧本地库删除重建。
- TODO 须带任务号（`TODO(T-012)`）；禁占位实现（`todo!()`、`unimplemented!()`）；TS 禁 `any` 与 `@ts-ignore`，`eslint-disable` 须写原因。
- 写作与注释：写事实、数字、文件位置，不用套话和 emoji；注释解释为什么，不复述代码。
- Shell 与工具纪律：Bash 用 `&&`，PowerShell 5.1 禁 `&&`（分步或查 `$LASTEXITCODE`），禁无保护 `;` 串联检查与提交/合并；不假设 `rg` 已安装；读中文用内置工具；改完跑 `hx gate` 替代零散手跑 check。

## 文档地图
- 产品与视觉：[docs/product/](docs/product/README.md)、[docs/design/](docs/design/README.md)、[ADR-0006](docs/architecture/adr/0006-ui-design-system-and-harness.md)
- 架构与决策：[架构总览](docs/architecture/overview.md)、[ADR](docs/architecture/adr/README.md)
- 任务与计划：[docs/specs/](docs/specs/README.md)、[docs/exec-plans/](docs/exec-plans/README.md)
- 质量与运维：[review-rubric](docs/quality/review-rubric.md)、[anti-slop](docs/quality/anti-slop.md)、[runbooks](docs/runbooks/README.md)

## 常用命令
```
bun run lint | bun run typecheck | bun run test
cargo fmt --all | cargo clippy --workspace --all-targets -- -D warnings | cargo test --workspace
python harness/bin/hx.py gate                    # check/sync-specs/handoff/worktree/sync-agents 见 --help
```
