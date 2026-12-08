---
status: accepted
updated: 2026-12-08
---

# ADR-0016 harness v3：轻量化设计总纲

替代 [ADR-0001](0001-agent-harness.md)、[ADR-0004](0004-harness-slimming.md) 与 [ADR-0005](0005-branch-isolated-session-handoff.md)，作为当前唯一的 harness 架构决策记录（按 2026-12-05 轻量化方案第 1~5 批完整落地）。

## 背景
经过 M1（2026-11-29 至 2026-12-05，100 条提交）的实战复盘：
- 真正产生质量的是三件事：**机械门禁**（lint/类型/格式/单测/clippy/分层结构测试/design-guard/tests-integrity）、**独立静态 reviewer**（75 份审查产出 17 blocker、107 major）与 **spec + 验收项**。
- 消耗最大且不产生质量的是执行层的“交接 + Stop 钩子 + 正则守卫 + 双 CLI 对齐 + 冗余角色/包装”：
  - ADR-0005 交接与 Stop 代码约 1,230 行、测试约 2,200 行，占 harness 总量一半；第一次瘦身（ADR-0004）后仍有 19 个 harness/CI 提交，其中至少 8 个在修交接和 Stop 误拦，reviewer 在这部分报了 1 个 blocker、13 个 major；两侧共写交接约 190 次、强制续跑至少 29 次。
  - `policy.json` 里单条合并锁正则长达约 900 字符；本地门禁在 `pre-commit`、`pre-push`、`hx gate` 三处重复实现；`docs/specs/README.md` 与 frontmatter 双源同步在并行 PR 中频发冲突；6 个子代理角色里有 3 个基本不用（`gardener` 0 次、`implementer` 0 次、`evaluator` 1 次）；`hx worktree` 仅包装原生 `git worktree`。
- 变重的根因是棘轮效应：每出一次问题就加规则、测试与文档措辞断言，却不删除旧机制。

## 决策
1. **入口地图、无状态机与合并授权**（继承自 ADR-0001/0004）：
   - `AGENTS.md` 重写为约 30 行的工作地图与红线（预算 ≤ 60 行 / 3,000 字符），`CLAUDE.md` 以 `@AGENTS.md` 复用并附 2 行 Claude 专属说明；`docs/` 是系统记录，操作手册合并为单页 [docs/runbooks/README.md](../../runbooks/README.md)，历史调研归档于 [docs/archive/2026-11-harness-research.md](../../archive/2026-11-harness-research.md)。
   - 不维护 `harness/state/` 状态机、验证回执或本地写路径自锁（移除 `HX_UNLOCK_HARNESS`）。CI 全绿且按风险分级满足审查条件后，代理锁定 40 位 HEAD SHA 自行 squash 合并；**发布 PR、放宽门禁/守卫/审查或合并授权（删减门禁命令、放宽 `policy.json`/`.claude/settings.json`/`.agents/hooks.json`/`.pi/extensions/hx/index.ts` 规则、新增 `test-waivers` 豁免或放宽审查与合并条件）或 PR 写明须人类拍板**时交人类合并。
2. **git 即交接**（第 1 批）：会话结束前，未提交的改动二选一：提交到任务分支（WIP 提交可以，squash 合并会抹平），或写 `.handoffs/<分支slug>.md`（≤ 20 行，只写未提交改动的意图、卡点和下一步，模板 [handoff.md](../../../harness/templates/handoff.md)）。已提交的进展看提交信息、PR 描述与 spec 状态；待人类决定的事项写进 PR 描述或 spec“待澄清”。
3. **SessionStart 只读简报**（[handoff.py](../../../harness/bin/lib/handoff.py) `build_brief`）：当前分支与对应 PR 号（`gh` 可用时，5 秒超时）、未提交的已跟踪改动数、本分支相对 main 的最近 3 条提交（main 上为最近 3 条）、按任务表顺序的前 3 个未完成任务（状态取 spec frontmatter）、分支名匹配到的当前任务；交接文件存在且有效时整段附上，不做摘要或截断（当工作区无未提交已跟踪改动且交接文件 mtime 早于 `HEAD` 提交时间时视为过期交接并跳过，防止历史残留污染新会话）。子代理不注入。
4. **Stop 只管未提交的半成品**（`stop_check`）：
   - Claude `stop_hook_active`、Antigravity `continuationActive`/`fullyIdle=false`/非正常终止、pi `continuationActive`/`stopReason in ("aborted","error")`、本轮已拦过一次、子代理（含 `pi-subagents` 环境变量标记）→ 放行；
   - 没有未提交的已跟踪文件改动 → 放行（未跟踪文件不算，避免别处留下的草稿让纯问答被拦）；
   - 交接文件存在且修改时间不早于所有改动文件（已删除路径取最近一级仍存在的父目录 mtime）→ 放行；
   - 否则拦一次，提示提交或写交接，并给出交接文件路径（标准 pi CLI 由 `.pi/extensions/hx/index.ts` 在 `agent_end` 经 `pi.sendMessage(..., { triggerTurn: true })` 触发一次续跑，宿主无 `sendMessage` 时自动降级为下轮 `before_agent_start` 提醒）。
   不解析会话日志里的回合边界，没有只读命令白名单，不比较提交时间或 reflog。
5. **工作区定位与删除 `hx handoff`**：Claude 与 pi 用载荷 `cwd`、Antigravity 用唯一的 `workspacePaths`，经 `git rev-parse --show-toplevel` 解析并校验与钩子所在检出属于同一仓库，否则保持钩子所在检出；删除 `hx handoff` 全部子命令（`--full/--all/--path/--prune`）。
6. **守卫原生权限优先**（第 2 批）：
   - Claude 先由 `.claude/settings.json` 的 `deny` 拦截：密钥读取（Read 规则同时作用于 Grep/Glob）、`git push --force*`/`git push *--force*`、`git reset --hard*`、`*--no-verify*`、`git commit -n*`、`gh pr merge *--admin*`。
   - 三种 CLI（Claude / Antigravity / pi）共用的钩子兜底只留 6 条单行正则（`policy.json`）：`no-verify`、`force-push`、`push-main`、`reset-hard`、`rm-root`、`secrets-shell`，每条不超过 200 字符；工具名表在 `hook.py` 的 `HOST_TOOLS` 按宿主隔离，pi 覆盖 `bash`/`powershell` 与 `read`/`grep`/`find`/`ls`（含 `grep.glob` 与 `find.pattern`）。
   - 合并锁与 `git commit -n`/`core.hooksPath` 绕过判定均收口在 [guard.py](../../../harness/bin/lib/guard.py)（`merge_lock_violation` 要求 40 位字面 SHA 且禁 `--admin`；`no_verify_violation` 对成对引号中性化后再判同语句绕过，避免提交信息字面量误拦，`policy.json` 仅留 `--no-verify|\bHUSKY=0\b`）；搜索 glob 的密钥判定按路径段 fnmatch + 同形中性对照（含字面前缀含点截断）。
7. **本地门禁单源化、并行化与 CI 精准分域**（第 3 批 + 2026-12-08 v3.1 校准）：
   - [hx.py](../../../harness/bin/hx.py) 的 `hx gate` 是唯一的本地门禁实现，复用 [ci_scope.py](../../../harness/bin/ci_scope.py) 的四域分类（`frontend` / `e2e` / `rust` / `harness`）；秒级静态检查（`fe-lint` / `fe-typecheck` / `rs-fmt`）并行执行，重型多核套件（`fe-test` / `rs-clippy` / `rs-test` / `harness-test`）串行执行以避免 Windows 下 CPU 争抢导致 Vitest 超时；子工具进程统一清除 git 钩子注入的仓库定位环境变量，Windows 下 `target/debug/zach-agent.exe` 被锁时自动复用 `%TEMP%\zach-agent-alt-target`。
   - `.githooks/pre-commit` 只做 `exec "$PY" harness/bin/hx.py gate --staged --fast`；`.githooks/pre-push` 只保留禁直推 `main`，不再重复跑完整 `hx gate`（避免与审查前手跑 `hx gate` 及推送后双平台 CI 叠跑三遍）。
   - `ci_scope.py` 将纯 `e2e/`（不含被单测扫描的 `e2e/tauri-mock.ts`）与 `src/**/*.test.*` 互相解耦，跨栈黄金夹具 `src/test/fixtures/` 同步触发 `frontend`/`e2e`/`rust` 三域（配 Rust `include_str!`/`include_bytes!` 结构守卫）；CI 由 `pull_request` 按变更域过滤、`schedule`（每日全量）与 `workflow_dispatch`（手动全量，均带 `E2E_ALL_SCHEMES=1`）兜底，不再在已通过分支保护和 SHA 锁定的合并后经 `push main` 重复跑一遍。E2E 区分“双模式视觉/主题/像素用例”与“日常单模式功能用例”（`E2E_SCREENSHOTS=1` 或 `E2E_ALL_SCHEMES=1` 时恢复全套双模式）。
   - `hx check tests` 保留禁用跳过测试与擅删测试文件的硬报错，将“断言净减少”降级为软提醒，避免需求变更或测试精简时强迫凑断言。
8. **任务状态单一真相源与删除措辞测试**（第 3 批）：
   - 任务状态只写在各 spec 的 frontmatter `status`；[docs/specs/README.md](../../specs/README.md) 去掉“状态”列，删除 `hx sync-specs` 与任务表一致性检查，消除并行 PR 表格冲突。
   - 删除单批 3 份 spec 上限、UI spec 截图措辞与 `max_active_exec_plans` 机械检查；保留文档预算、链接、孤立文档、slop、测试完整性、提交信息（不要求 Task trailer）与 `pr-size` 软提示。
   - 删除锁定文档原文与钩子脚本命令字符串的测试，改为只测行为与配置。
9. **独立静态审查按风险分级与降噪**（第 5 批 + 2026-12-08 v3.1/v3.2 校准）：门禁全绿后由 `reviewer`（Claude `effort: high`、Antigravity `pro`、pi `thinking: high`）静态审查语义、安全与契约，不跑构建与测试，可由机器拦住的缺陷填 `gate_gap`；测试投入与审查约束力遵循 [测试策略](../../quality/testing-strategy.md) 的单一归属层与风险分级，“删行推演无测试”仅对 `high` 风险、核心状态机/安全边界及 spec 核心行为/契约分支报 `major`，纯样式/文案与下层已覆盖路径不报缺测，一般业务分支缺单测降为 `minor`（不触发 `request_changes`）。轮次按三档收敛（详见 [操作手册](../../runbooks/README.md)）：
   - `low`（人类直接局部指令、默认配置/行为调整、纯 UI 微调、文案、普通文档、只补测试、局部重构；生产改动 ≤ 150 行且不触及高风险域与新增 `design-waiver`）：免 spec、免调 `reviewer`（新增 `design-waiver` 按 `medium` 审）；
   - `medium` 与非放宽 `harness`：spec 与实现同 PR 送审；`reviewer` 首轮 1 次，仅出现 `blocker` 时复审（最多 2 轮，第 2 轮仍有 `blocker` 交人类决定）；0 `blocker` 仅余 `major` 时直接停审，由作者修复并在 PR 描述逐条附“finding → 修复提交 → 验证方式”后合并；
   - `high`（安全/审批/沙箱/脱敏/凭据、IPC、持久化 Schema、跨模块 SPI/ADR）与放宽类 `harness`：有 `blocker`/`major` 均须复审，最多 2 轮（首审 + 复审 1 轮，第 2 轮未过交人类）；`approve`（仅余 `minor`）即停；放宽类 `harness` 交人类合并。
10. **子代理精简与 worktree 去包装**（第 4 批）：
    - 子代理角色从 6 个精简为 3 个（唯一真相源 `harness/agents/roles.json` + prompt）：`planner`（Opus / pro / pi `thinking: high`）、`explorer`（Claude 用内置 `Explore` 不生成自定义文件，Antigravity 用 `flash`，pi `thinking: low`）、`reviewer`（Opus `effort: high` / pro / pi `thinking: high`）；pi 侧适配 `pi-subagents` 不写死 `model`，默认继承主会话或由个人 `settings.json` 覆写。删除 `gardener`、`evaluator`、`implementer`（Claude 侧并行实现传 `model: sonnet`；常规 UI 验收由 `design-guard` + 主会话内置浏览器或既有 `E2E_SCREENSHOTS=1` 截图完成，仅关键页面/布局回归扩充 `e2e/*.spec.ts`）。`hx sync-agents` 自动检测并清理 `.claude/agents/`、`.agents/agents/`、`.pi/agents/` 中已删除角色的遗留生成文件。
    - 删除 `hx worktree` 包装（`harness/bin/lib/worktree.py` 及 `test_worktree.py`），改用原生 `git worktree` 与 Claude `EnterWorktree`。
11. **防止再次变重**：里程碑中途冻结 harness（只修阻塞性 bug），其余改进记入 [harness-backlog.md](../../exec-plans/harness-backlog.md) 且必须写清“替换/删除什么”，里程碑结束统一处理并复核规则命中率；行为用测试锁、流程用文档写，不再用测试锁文档措辞。

## 备选方案与放弃原因
- **继续修补 ADR-0005 的判定**：每个边界都能修，但修复本身在增加体积，重演 ADR-0004 指出的循环。
- **完全去掉 Stop 钩子**：有未提交半成品时没有提醒，下个会话可能误覆盖或丢弃；保留一条只看已跟踪改动 mtime 的便宜规则即可兜底。
- **把未跟踪文件也算进 Stop**：别处留下的草稿会让纯问答反复被拦；未跟踪文件留在磁盘上，`git status` 可见。
- **保留 `implementer`/`evaluator`/`gardener` 与 `hx worktree`**：M1 实测几乎零使用，却增加同步与文档维护负担，原生能力已足够覆盖。

## 后果（好的和坏的）
- 好：纯问答在干净工作区永远不被拦；harness 生产代码从约 2,720 行降到约 1,230 行，自测从约 3,840 行降到约 1,460 行，子代理从 6 个减到 3 个，操作手册与 harness ADR 各收敛为单份。
- 坏：“已提交但下一步只在脑子里”的情况不再强制写交接；应对：简报自带本分支提交与 PR 号，多步计划写在 spec 或执行计划，WIP 提交写清下一步。
- 坏（守卫）：Antigravity 与 pi 侧没有原生 deny，钩子正则是唯一本地拦截，少见写法可能漏过；远端分支保护仍拒绝强推与直推 main。PowerShell 无保护 `;` 串联退回文字约定，由 pre-commit 兜底。
- 坏（门禁与角色）：单批 spec 数量、UI 截图措辞、跨文档同步措辞与 `worktree` 路径约定不再机械拦截；复杂 UI 交互改为由主会话直接用内置浏览器验收。
- 坏（审查与门禁放宽）：`pre-push` 不再重复跑全量门禁，推送未手跑 `hx gate` 的分支要等 CI 报错；`low` 扩容、取消 `medium` 二轮有状态复审、断言净减少降级为软提醒、测试收敛到单一归属层（常规 UI 不再强制新增 E2E 或样式单测）、日常 PR E2E 纯功能用例收敛为单模式及取消 `push main` 合并后重跑，会在一定程度上提高漏检概率。应对：双平台 PR CI、分支保护与 40 位 SHA 合并锁强制全量门禁，每日定时 `schedule` 与 `workflow_dispatch` 兜底全量 4 域及 `E2E_ALL_SCHEMES=1` 全双模式，`high` 风险审查与删测试文件/禁跳过测试红线保持不变，人类定期抽查已合并 PR。

## 如何机械地守住这个决策
- `harness/tests/test_checks.py`（`AgentsTest`、`GitEnvTest`、`GateTest`、`DocsTest`、`TestIntegrityTest`）：锁定 3 个子代理角色、`explorer` 仅生成 Antigravity 与 pi 侧、`hx sync-agents` 三目录孤儿生成文件检测与清理、`.githooks/pre-commit` 与 `pre-push` 行为（`pre-push` 仅拦直推 `main` 不重复跑 `hx gate`）、`hx gate` 静态检查并行与重型套件串行分派、纯 `e2e/` 跳过 Vitest、断言净减少软提醒与禁跳过/删文件硬报错、子进程与 `_cargo_env` 清除 git 钩子环境变量、预算上限。
- `harness/tests/test_ci_scope.py`：四域路径分类（`frontend` / `e2e` / `rust` / `harness`，含 `.pi/extensions/` 双域、`e2e/tauri-mock.ts` 双域、`src/**/*.test.*` 跳过 E2E）、跨目录被测文件结构守卫、PR 与 `push main` 事件按变更范围过滤及无效 `before` SHA 保守回退全量。
- `harness/tests/test_guard.py`、`test_cli_parity.py` 与 `test_pi_host.py` + `.pi/extensions/hx/index.test.ts`：6 条单行命令规则（每条 ≤ 200 字符）、Claude 原生 deny 对齐、`;` 串联放行、合并锁正反用例、三 CLI 守卫与搜索 glob 判定一致、pi 扩展异步事件状态机与 `HOST_TOOLS["pi"]` 机械对齐、零状态写入。
- `harness/tests/test_handoff.py`：简报内容、Stop 各状态（含仅删除文件时旧交接仍拦）、子代理豁免、防死循环与同仓库 worktree 绑定。
