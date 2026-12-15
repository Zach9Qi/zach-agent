---
status: active
updated: 2026-12-13
---

# 操作手册

合并原人类指南、多代理分工与发布流程为一页，日常约定以根目录 `AGENTS.md` 为准，架构依据见 [ADR-0016](../architecture/adr/0016-harness-v3.md)。

## 1. 初始化与人类职责
- **一次性初始化**：运行 `python harness/bin/hx.py setup`（配置 `core.hooksPath=.githooks`、同步子代理；在 linked worktree 中若 `bun.lock` 与主检出一致则自动联接 `node_modules`）；推荐本机安装 `sccache` 供 `hx gate` 自动复用多 worktree Rust 编译缓存；在 GitHub 开启 `main` 分支保护（必需检查 `verify (ubuntu-latest)`、`verify (windows-latest)`，禁强推）；填好 `.github/CODEOWNERS` 与 [vision.md](../product/vision.md)。
- **日常操作**：
  - 代理在 CI 全绿且按风险分级满足审查条件后自行 squash 合并，人类随时抽查已合并的 `low` / 免复审 `medium` PR（对照 [review-rubric.md](../quality/review-rubric.md)）；发现漏审或 major 修复不到位记入 [harness-backlog.md](../exec-plans/harness-backlog.md)，若合并后修复 PR 增多则回退 `medium` 免复审。
  - spec frontmatter 标为 `blocked` 时，读“待澄清”并写下决定，把 `status` 改回 `todo`。
  - 代理可直接维护 `AGENTS.md`、`harness/`、`.githooks/`、`.github/`、`.pi/`；但凡涉及**发布 PR、放宽门禁/守卫/审查或合并授权（删减门禁命令、放宽 `policy.json`/`.claude/settings.json`/`.agents/hooks.json`/`.pi/extensions/hx/index.ts` 规则、新增 `test-waivers` 豁免或放宽审查与合并条件）**或 PR 写明须人类拍板的改动，由人类合并。
- **跨会话交接（git 即交接）**：`SessionStart` 注入只读简报（分支/PR、改动数、最近提交、前 3 个未完成任务与交接正文；工作区无未提交已跟踪改动且交接早于 `HEAD` 提交时间时跳过过期交接）。Antigravity（agy）侧已取消阻塞型 `Stop` 钩子、仅保留 `SessionStart` 只读简报，且 `PreToolUse` 收窄为仅守 `run_command`（`merge-lock` 与高危命令硬红线）；结束会话前未提交半成品由代理自觉提交（WIP 可）或按需写 `.handoffs/<分支slug>.md`（≤ 20 行）。Claude Code 与标准 pi CLI 仍保留 `Stop` 钩子（仅未提交的已跟踪改动触发拦一次）及完整读写 `PreToolUse`/`tool_call` 守卫；标准 pi CLI 直接读取根目录 `AGENTS.md`，并在工作区受信任后自动加载 `.pi/extensions/hx/index.ts`（`session_start`/`session_switch` 拉取简报于 `before_agent_start` 注入、`tool_call` 执行守卫、`agent_end` 经 `pi.sendMessage(..., { triggerTurn: true })` 触发一次续跑，宿主无 `sendMessage` 时自动降级为下轮 `before_agent_start` 提醒）。

## 2. 子代理、审查与并行
子代理定义的唯一来源是 `harness/agents/`（`roles.json` + 各角色 prompt），由 `python harness/bin/hx.py sync-agents` 生成 `.claude/agents/`、`.agents/agents/` 与 `.pi/agents/`（适配 `pi-subagents`，不写死 `model`，默认继承主会话或按个人 `settings.json` 的 `agentOverrides` 覆写），并清理已删角色的遗留生成文件。

| 角色 | Claude Code | Antigravity | pi CLI（`pi-subagents`） | 使用时机 |
|---|---|---|---|---|
| 主会话 | Opus（高风险核心）；日常可 Sonnet | 主力模型 | 当前所选模型 | 任务编排、实现与中低风险 spec 编写 |
| `planner` | Opus | pro | 继承主模型（`thinking: high`） | 高风险契约批次、新功能立项或需拆分大任务 |
| `explorer` | 内置 `Explore`（不生成自定义文件） | flash | 继承主模型（`thinking: low`） | 需读多文件的大范围只读检索，只返结论与 `文件:行号` |
| `reviewer` | Opus（`effort: high`） | pro | 继承主模型（`thinking: high`） | 门禁全绿后按风险分级静态审查 |

- **并行、操作级流水线与上下文控制**：同 worktree 写代码单线程，不让两个代理同时改同一组文件；多任务并行用原生 `git worktree` 或 Claude `EnterWorktree`（新 worktree 进目录先跑 `python harness/bin/hx.py setup` 秒级联接 `node_modules`；`hx gate` 自动接入已装 `sccache`，静态检查无锁并发、重型套件经 `<git-common-dir>/hx-heavy.lock` 跨 worktree 互斥排队且支持 `--no-wait` 探测，Windows 下 `zach-agent.exe` 被占用时按 worktree 哈希隔离回退 target）。推进多任务执行计划时按三档操作级并发控制重叠：
  1. `prefetch`（全任务默认）：只要下个任务 spec 冻结，上游进入 `gate`、`review` 或 `PR CI` 等待态时立即后台派 `explorer` 调研，由主控将摘要写入 `<git-common-dir>/hx-prefetch/<T-xxx>.md`（不入 git，跨 worktree 共享，`SessionStart` 自动提示路径）；
  2. `parallel-impl`：`write_scope` 无交集或仅依赖已冻结契约的任务，直接多 worktree 并发 `impl`；
  3. `serial-impl`：强代码/Schema/SPI 耦合的下游只并发预取调研，`impl` 严格等上游合并 `main` 后从干净 `main` 拉起，不做高风险投机叠分支。
  Claude 侧需低成本子代理实现时直接传 `model: sonnet`。单个任务目标控制生产代码 ≤ 800 行、总 diff ≤ 1,500 行；涉后端/IPC 的逻辑改动与纯 UI 排版调整分 PR 交付；口头新交互或视觉大改先用 3～5 条要点确认语义、显隐条件与边界再改码（大范围重设计推荐先 `/grill-me`）；**涉桌面交互/新面板的多批次改造，先交最小可运行垂直切片给人类实测后再铺开后续批次**；高风险规划单批建议 ≤ 3 份 spec 或 1 个高风险域。**单个实现上下文最多交付 1 个中/大型功能 PR**（续推下个 PR 前须新开会话或 `/compact`）；薄主控编排会话不亲自读写大段业务源码，可通过独立 worktree 子代理与后台非阻塞 `gh pr checks <PR> --watch --fail-fast` 事件唤醒按操作级流水线推进整份执行计划；大范围只读检索优先交 `explorer` 防上下文撞破 512k 墙；已注入 `AGENTS.md` 时按需读本手册与策略，不每次开局全量冷读。Windows PowerShell 5.1 发 PR 正文统一用 `--body-file` 或单引号 here-string（`@'...'@`），避免双引号破坏反引号与转义。
- **审查按风险分级**：编码中途只跑定向单测或 `python harness/bin/hx.py gate --fast`，仅提交前与修完审查后各跑一次完整 `python harness/bin/hx.py gate`（按域过滤，静态检查并行、重型套件串行防多核争抢）全绿再调 `reviewer`；改动顶层窗口/滚动壳层（`src/app/App.tsx` 主骨架、`TitleBar.tsx`、`SettingsView.tsx` 外壳、`src/styles.css` 布局规则）推 PR 前须本地跑定向 `e2e/smoke.spec.ts`。调 `reviewer` 提供 spec 路径或任务边界、验收项、风险等级与 diff 范围，不给作者自述（高风险纯文档批次可附带只读 `explorer` 产出的纯事实符号表作为检索起点）；`reviewer` 不构建、不跑测试；带 `gate_gap` 的 finding 须补机械检查或记入 `harness-backlog.md`。除 `high` 风险契约批次外不再单开文档 PR，`medium` 任务的 spec 与实现放在同一 PR 同步审查；人类直接指派的 `low` 改动免 spec、免审。本地 `.githooks/pre-push` 仅防直推 `main`，不再重复跑完整 `hx gate`；PR CI 按变更域过滤（`frontend` / `e2e` / `rust` / `harness`），每日定时 `schedule` 与手动 `workflow_dispatch` 触发全量（含 `E2E_ALL_SCHEMES=1` 全双模式），`push main` 仅在锁文件或 Cargo 清单变更时按域刷新基线缓存，普通源码改动不在 `push main` 重复重跑。

| 风险 | 典型改动 | 审查与合并规则 |
|---|---|---|
| `low` | 人类直接局部指令、默认配置/默认行为调整、纯 UI 微调、文案、普通文档、只补测试、局部重构（按原始 `git diff --numstat` 生产改动 ≤ 150 行，且不碰高风险域、`docs/architecture/adr/`、顶层窗口/滚动壳层与新增 `design-waiver`） | 门禁 + CI，免 spec、免调 `reviewer`；新增 `design-waiver`、改 ADR 或改顶层布局壳层至少按 `medium` 审 |
| `medium` | 单模块功能、新 provider 适配、UI 功能页 | `reviewer` 首轮 1 次；仅出现 `blocker` 时复审（总计最多 2 轮，第 2 轮仍有 `blocker` 交人类决定）；首轮 0 `blocker` 仅余 `major` 时直接停审，由作者修复并在 PR 描述逐条附 `finding → 修复提交 → 验证方式`，CI 全绿后合并 |
| `high` | 安全（审批、沙箱、脱敏、凭据）、IPC、持久化 Schema、跨模块 SPI/ADR | 有 `blocker`/`major` 均须复审，最多 2 轮（首审 + 复审 1 轮，第 2 轮未过交人类）；`approve`（仅余 `minor`）即停；需要时可跨模型 |
| `harness` | `harness/`、钩子、CI、流程与权限配置 | 放宽类改动（门禁/守卫/测试豁免/审查与合并授权）按 `high` 审查（最多 2 轮）并交人类合并；其余非放宽改动按 `medium` 审查（首轮 1 次，仅 `blocker` 复审至最多 2 轮，0 `blocker` 仅余 `major` 附修复证据后合并） |

- **测试分层与 UI 视觉验收**：测试编写、红/白区分级保护与冗余清理遵循 [测试策略](../quality/testing-strategy.md)（红区核心不变量测试受 `hx check tests` 删文件硬保护，白区测试可自由删减无需 `test-waivers.json`；同一规则只在单一归属层测一次，`low` 改动免强补测，禁止锁 Tailwind 类名与跨层重复）。日常 PR CI 的 Rust Clippy 仅扫生产目标（`--lib --bins`）、`cargo test` 跳过 0 用例 doc-tests，且 Playwright E2E 仅在改动命中布局/滚动/时间轴/样式/顶层壳层或 `e2e/` 时触发；每日定时 `schedule` 与手动 `workflow_dispatch` 恢复全目标 `--all-targets` Clippy、全量双模式 E2E 与真实 Tauri 窗口 Smoke。常规 UI 变更为 `design-guard` + 主会话内置浏览器核对 [anti-patterns.md](../design/anti-patterns.md) 第 2 节，不强制为每个 UI 任务新增 E2E 用例。

## 3. 发布与回滚
代理负责准备发布 PR，人类负责打 tag 与发布；代理不打 tag、不运行 `gh release`、不 publish。

1. **代理准备发布 PR**：从 `main` 拉分支 `release/vX.Y.Z`；统一 `package.json`、`src-tauri/tauri.conf.json`、`src-tauri/Cargo.toml` 三处语义化版本号；按提交记录在 `CHANGELOG.md` 补充 `## X.Y.Z`（新增 / 修复 / 变更，引用任务号）；**首个正式版本**同步删除 `AGENTS.md`、`reviewer.md`、`review-rubric.md`、`planner.md` 中的“发布前不做兼容”条款并写 ADR 约定兼容策略；提交 `chore(release): 准备 vX.Y.Z` 开 PR 交人类合并。
2. **人类发布**：发布 PR CI 全绿并合并后，切回最新 `main`，核对工作区干净、三处版本号一致且 `CHANGELOG.md` 就绪，执行 `git tag vX.Y.Z` 与 `git push origin vX.Y.Z`。签名密钥只在人类手里。
3. **回滚**：发布出问题时发布新修订版，不删除已发布 tag。
