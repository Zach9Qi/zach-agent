---
status: accepted
updated: 2026-12-06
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
   - 合并锁改为 [guard.py](../../../harness/bin/lib/guard.py) 里约 10 行的可读判定：`gh pr merge` 所在语句必须带 40 位十六进制的 `--match-head-commit`，且不得带 `--admin`；`gh` 与 `pr`、`pr` 与 `merge` 之间只认选项。
   - 删除 `unsafe-ps-chain` 与配套的 PowerShell 引号剥离；搜索 glob 的密钥判定改为按路径段 fnmatch + 同形中性对照（含字面前缀含点截断），`guard.py` 降到 116 行。
7. **本地门禁单源化**（第 3 批）：
   - [hx.py](../../../harness/bin/hx.py) 的 `hx gate` 成为唯一的本地门禁实现，复用 [ci_scope.py](../../../harness/bin/ci_scope.py) 的 `classify_paths`；子工具进程统一清除 git 钩子注入的仓库定位环境变量（`GIT_DIR`、`GIT_INDEX_FILE` 等），Windows 下 `target/debug/zach-agent.exe` 被锁时自动复用 `%TEMP%\zach-agent-alt-target`。
   - `.githooks/pre-commit` 只做 `exec "$PY" harness/bin/hx.py gate --staged --fast`（按暂存域跑 `fe-lint`/`fe-typecheck`/`rs-fmt`，每次都跑 `slop`/`tests`/`docs`；空暂存回退全量静态检查，`--no-renames` 防止跨目录重命名漏域）。
   - `.githooks/pre-push` 保留禁推 main，随后 `exec "$PY" harness/bin/hx.py gate`（按相对基线变更域跑全量单测、clippy、harness 自测、子代理同步及 `slop`/`tests`/`docs`/`pr-size`）。CI 保持双平台按域跳过。
8. **任务状态单一真相源与删除措辞测试**（第 3 批）：
   - 任务状态只写在各 spec 的 frontmatter `status`；[docs/specs/README.md](../../specs/README.md) 去掉“状态”列，删除 `hx sync-specs` 与任务表一致性检查，消除并行 PR 表格冲突。
   - 删除单批 3 份 spec 上限、UI spec 截图措辞与 `max_active_exec_plans` 机械检查；保留文档预算、链接、孤立文档、slop、测试完整性、提交信息（不要求 Task trailer）与 `pr-size` 软提示。
   - 删除锁定文档原文与钩子脚本命令字符串的测试，改为只测行为与配置。
9. **独立静态审查按风险分级**（继承自 ADR-0004，第 5 批分级）：门禁全绿后由 `reviewer`（Claude `effort: high`、Antigravity `pro`）静态推演语义、测试约束力与失败场景，不跑构建与测试，可由机器拦住的缺陷填 `gate_gap`；无论风险等级，有 `blocker` 或 `major` 一律输出 `request_changes`。轮次按风险分级（详见 [操作手册](../../runbooks/README.md)）：
   - `low`（纯 UI 微调、文案、普通文档、只补测试、局部重构）：门禁 + CI，不调 `reviewer`（新增 `design-waiver` 按 `medium` 审）；
   - `medium`（单模块功能、新 provider 适配、UI 功能页）：不再单开文档 PR（spec 与实现同 PR 送审）；`reviewer` 首轮 1 次，出现 `blocker` 时复审（总计最多 3 轮，第 3 轮仍有 `blocker` 交人类决定）；首轮 0 `blocker` 仅余 `major` 时，若修复仅补测试/文档或局部展示微调则停止复审，若修复改写了有状态生产逻辑（交互 hook、计时器、事件状态机、异步控制流，或修复提交改动生产代码 > 30 行）须补 1 轮增量复审（复审 0 `blocker` 即停审，不再为 `major` 开第 3 轮）；停审后剩余 `major` 由作者修复并在 PR 描述逐条附“finding → 修复提交 → 约束测试名”后合并；
   - `high`（安全/审批/沙箱/脱敏/凭据、IPC、持久化 Schema、跨模块 SPI/ADR）：保持现行规则，有 `blocker`/`major` 均须复审，最多 3 轮，approve（仅余 `minor`）即停，需要时跨模型；
   - `harness`：放宽类改动按 `high` 审查（最多 3 轮）并交人类合并；其余非放宽改动按 `medium` 审查（同上：出现 `blocker` 复审至最多 3 轮；首轮 0 `blocker` 仅余 `major` 且修复改写有状态生产逻辑或生产改动 > 30 行时补 1 轮增量复审，复审 0 `blocker` 即停审；其余直接停审并逐条附证据后合并）。
10. **子代理精简与 worktree 去包装**（第 4 批）：
    - 子代理角色从 6 个精简为 3 个（唯一真相源 `harness/agents/roles.json` + prompt）：`planner`（Opus / pro / pi `thinking: high`）、`explorer`（Claude 用内置 `Explore` 不生成自定义文件，Antigravity 用 `flash`，pi `thinking: low`）、`reviewer`（Opus `effort: high` / pro / pi `thinking: high`）；pi 侧适配 `pi-subagents` 不写死 `model`，默认继承主会话或由个人 `settings.json` 覆写。删除 `gardener`、`evaluator`、`implementer`（Claude 侧并行实现传 `model: sonnet`；UI 亮/暗截图默认由 `e2e/*.spec.ts` 产出，复杂交互由主会话用内置浏览器验收）。`hx sync-agents` 自动检测并清理 `.claude/agents/`、`.agents/agents/`、`.pi/agents/` 中已删除角色的遗留生成文件。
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
- 坏（审查分级）：`medium` 任务仅余 `major` 且未改写有状态生产逻辑时不复审，仍存在修复不到位漏网的风险；应对：作者必须在 PR 描述逐条附修复提交与约束测试名，CI 必须全绿；涉及有状态生产逻辑或较大修复（> 30 行）已收紧为强制补 1 轮增量复审，`high` 风险规则不变。

## 如何机械地守住这个决策
- `harness/tests/test_checks.py`（`AgentsTest`、`GitEnvTest`、`GateTest`、`DocsTest`）：锁定 3 个子代理角色、`explorer` 仅生成 Antigravity 与 pi 侧、`hx sync-agents` 三目录孤儿生成文件检测与清理、`.githooks/pre-commit` 与 `pre-push` 行为、`hx gate` 按域分派与失败传播、子进程与 `_cargo_env` 清除 git 钩子环境变量、`isolated_git_env` 隔离、已移除命令（含 `sync-specs`、`worktree`）拒绝执行、`AGENTS.md`/`CLAUDE.md` 与交接预算上限。
- `harness/tests/test_ci_scope.py`：路径分类（含 `.pi/extensions/` 双域与 `.pi/agents/` harness 域）、跨目录被测文件结构守卫、CI 事件输出与 `changed_paths` 跨目录重命名。
- `harness/tests/test_guard.py`、`test_cli_parity.py` 与 `test_pi_host.py` + `.pi/extensions/hx/index.test.ts`：6 条单行命令规则（每条 ≤ 200 字符）、Claude 原生 deny 对齐、`;` 串联放行、合并锁正反用例、三 CLI 守卫与搜索 glob 判定一致、pi 扩展异步事件状态机与 `HOST_TOOLS["pi"]` 机械对齐、零状态写入。
- `harness/tests/test_handoff.py`：简报内容、Stop 各状态（含仅删除文件时旧交接仍拦）、子代理豁免、防死循环与同仓库 worktree 绑定。
