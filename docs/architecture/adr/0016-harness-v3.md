---
status: accepted
updated: 2026-12-05
---

# ADR-0016 harness v3：git 即交接与轻量化

替代 [ADR-0005](0005-branch-isolated-session-handoff.md)。本 ADR 按 harness 轻量化方案（2026-12-05）分批落地，目前覆盖第 1 批“交接与 Stop”、第 2 批“守卫”和第 3 批“门禁与文档”；子代理、worktree 与审查分级在后续批次补进本文件，届时一并替代 ADR-0001、ADR-0004。

## 背景
ADR-0005 的交接闭环在 M1（11-29 至 12-05）期间的实际成本：
- 交接与 Stop 相关代码约 1,200 行、测试约 2,200 行，占 harness 代码加测试的一半左右。
- 第一次瘦身后的 19 个 harness/CI 提交里，至少 8 个在修交接与 Stop 的误拦和边界（回合边界解析、只读命令白名单、cwd 漂移、reflog 时间比较、错名文件检测）。reviewer 在这部分代码里报了 1 个 blocker、13 个 major，全部是 harness 自身缺陷。
- 两侧共写交接文件约 190 次，Stop 强制续跑至少 29 次，用户 3 次明确抱怨“只问了个问题就要写交接”。

根因是 Stop 试图在“已提交但交接更旧”这种低价值情况下也拦截，于是必须猜“本轮做了什么”，边界情况没有尽头。已经提交、已经开 PR 的进展，提交信息、PR 描述与 spec 状态本身就是交接。

## 决策
1. **git 即交接**：会话结束前，未提交的改动二选一：提交到任务分支（WIP 提交可以，squash 合并会抹平），或写 `.handoffs/<分支slug>.md`（≤ 20 行，只写未提交改动的意图、卡点和下一步，模板 [handoff.md](../../../harness/templates/handoff.md)）。待人类决定的事项写进 PR 描述或 spec“待澄清”。
2. **SessionStart 只读简报**（[handoff.py](../../../harness/bin/lib/handoff.py) `build_brief`）：当前分支与对应 PR 号（`gh` 可用时，5 秒超时）、未提交的已跟踪改动数、本分支相对 main 的最近 3 条提交（main 上为最近 3 条）、按任务表顺序的前 3 个未完成任务（状态取 spec frontmatter）、分支名匹配到的当前任务，交接文件存在就整段附上，不做摘要或截断。子代理不注入。
3. **Stop 只管未提交的半成品**（`stop_check`）：
   - Claude `stop_hook_active`、Antigravity `continuationActive`/`fullyIdle=false`/非正常终止、本轮已拦过一次、子代理 → 放行；
   - 没有未提交的已跟踪文件改动 → 放行（未跟踪文件不算，避免别处留下的草稿让每次问答都被拦）；
   - 交接文件存在且修改时间不早于所有改动文件 → 放行；
   - 否则拦一次，提示提交或写交接，并给出交接文件路径。
   不解析会话日志里的回合边界，没有只读命令白名单，不比较提交时间或 reflog。
4. **工作区定位**：Claude 用载荷 `cwd`、Antigravity 用唯一的 `workspacePaths`，经 `git rev-parse --show-toplevel` 解析，并校验与钩子所在检出属于同一仓库，否则保持钩子所在检出。
5. 删除 `hx handoff` 全部子命令（`--full/--all/--path/--prune`）。
6. **守卫原生权限优先**（第 2 批）：
   - Claude 先由 `.claude/settings.json` 的 `deny` 拦截：密钥读取（Read 规则同时作用于 Grep/Glob）、`git push --force*`/`git push *--force*`、`git reset --hard*`、`*--no-verify*`、`git commit -n*`、`gh pr merge *--admin*`。
   - 两种 CLI 共用的钩子兜底只留 6 条单行正则（`policy.json`）：`no-verify`、`force-push`、`push-main`、`reset-hard`、`rm-root`、`secrets-shell`，每条不超过 200 字符。
   - 合并锁从约 900 字符的正则改为 [guard.py](../../../harness/bin/lib/guard.py) 里约 10 行的可读判定：`gh pr merge` 所在语句必须带 40 位十六进制的 `--match-head-commit`，且不得带 `--admin`；`gh` 与 `pr`、`pr` 与 `merge` 之间只认选项，其他子命令参数里出现 merge 一词不算合并。
   - 删除 `unsafe-ps-chain` 与配套的 PowerShell 引号剥离：`;` 前的检查失败时，`git commit` 仍会触发 pre-commit 门禁。
   - 搜索 glob 的密钥判定从约 270 行的字符区间 DP 改为按路径段 fnmatch：glob 能匹配密钥样本、却匹配不到同形的中性对照（如 `x.pem` 对 `x.txt`）才拒绝；后缀规则的样本沿用 glob 字面前缀，并在前缀的每个字面点处截断再试（`prod.k?y` 对 `prod.key`）。guard.py 从 381 行降到 116 行。
7. **本地门禁单源化**（第 3 批）：
   - [hx.py](../../../harness/bin/hx.py) 的 `hx gate` 成为唯一的本地门禁实现，复用 [ci_scope.py](../../../harness/bin/ci_scope.py) 的 `classify_paths`；子工具进程统一清除 git 钩子注入的仓库定位环境变量（`GIT_DIR`、`GIT_INDEX_FILE` 等），避免临时仓库夹具被劫持。
   - `.githooks/pre-commit` 只做 `exec "$PY" harness/bin/hx.py gate --staged --fast`（按暂存域跑 `fe-lint`/`fe-typecheck`/`rs-fmt`，每次都跑 `slop`/`tests`/`docs`；空暂存回退全量静态检查，`--no-renames` 防止跨目录重命名漏域）。
   - `.githooks/pre-push` 保留禁推 main，随后 `exec "$PY" harness/bin/hx.py gate`（按相对基线变更域跑全量单测、clippy、harness 自测、子代理同步及 `slop`/`tests`/`docs`/`pr-size`）。
   - 删除 `ci_scope.py` 仅供 shell 钩子使用的 `--mode`、`--format shell`、`staged_paths` 与 `resolve_local_scope`；CI 保持双平台按域跳过。
8. **任务状态单一真相源与删除措辞测试**（第 3 批）：
   - 任务状态只写在各 spec 的 frontmatter `status`；[docs/specs/README.md](../../specs/README.md) 去掉“状态”列（只留任务、规格、风险、依赖），删除 `hx sync-specs` 与任务表一致性检查，消除并行 PR 表格冲突。
   - 删除单批 3 份 spec 上限、UI spec 截图措辞与 `max_active_exec_plans` 机械检查（`checks.py` 降到 190 行）；保留文档预算、链接、孤立文档、slop、测试完整性、提交信息与 `pr-size` 软提示。
   - 删除锁定文档原文与钩子脚本命令字符串的测试（`NativeGatesTest`、`AgentsTest` 与 `ConfigParityTest` 中的文档措辞断言），改为只测行为与配置。

## 备选方案与放弃原因
- **继续修补 ADR-0005 的判定**：每个边界都能修，但修复本身在增加体积，这正是 ADR-0004 已经指出过的循环。
- **完全去掉 Stop 钩子**：有未提交半成品时没有任何提醒，下一个会话可能在不知情的情况下覆盖或丢弃。保留一条最便宜的规则即可覆盖这个真实风险。
- **把未跟踪文件也算进去**：新建文件的半成品会漏拦，但用户或其他工具留下的草稿会让纯问答也被拦，后者正是 M1 抱怨最多的情况。

## 后果（好的和坏的）
- 好：纯问答在干净工作区永远不被拦；在别人留下的脏工作区里问答，若对方已写交接也不被拦。交接与 Stop 代码从约 1,230 行降到约 320 行，自测从约 2,200 行降到约 210 行。
- 坏：“已提交但下一步计划只在脑子里”的情况不再强制记录，新会话要多读 git log 和 PR。应对：简报自带本分支提交与 PR 号；多步计划写在 spec 或执行计划；WIP 提交信息写清下一步。
- 坏：只新建了未跟踪文件就结束会话时不会被拦；这些文件仍在磁盘上，下个会话 `git status` 可见。
- 坏（守卫）：Antigravity 侧没有原生 deny，钩子正则是唯一一层本地拦截，少见写法（如 `git -C . push --force`）可能漏过；远端仍有分支保护拒绝强推和直推 main。PowerShell 里无保护 `;` 串联不再被拦，只剩 AGENTS.md 的文字约定。
- 坏（门禁与文档）：单批 spec 数量、UI spec 亮/暗截图要求与跨文档同步措辞不再由机械检查拦截，退回文档指南与审查判断；`docs/specs/README.md` 本身不再展示状态列，需看 SessionStart 简报或各 spec frontmatter。

## 如何机械地守住这个决策
- `harness/tests/test_checks.py`（`GateTest`）：`.githooks/pre-commit` 与 `.githooks/pre-push` 行为测试（禁推 main/master 与委托 `hx gate`）；`hx gate` 与 `--staged --fast` 按域分派、空暂存回退全量、子检查/`sync-agents`/`cmd_check` 失败返回非 0、子进程与 `_cargo_env` 不继承 git 钩子仓库定位环境变量、跨目录重命名同时报出新旧路径；`hx sync-specs` 已移除。`test_ci_scope.py`：路径分类、跨目录被测文件结构守卫、CI 事件输出与 `changed_paths` 跨目录重命名。
- `harness/tests/test_guard.py`：命令规则恰好是 6 条且每条 ≤ 200 字符；Claude 原生 deny 包含上述 5 条命令规则与密钥读取规则；`;` 串联放行。`test_cli_parity.py`：合并锁正反用例、两种 CLI 的搜索 glob 判定一致。
- `harness/tests/test_handoff.py`：简报内容（分支、提交、前 3 个未完成任务的顺序、当前任务、交接全文）；Stop 在干净/仅未跟踪/已跟踪改动/交接更新/交接过期/提交后各状态的结果；子代理豁免、防死循环与非正常终止放行；worktree 绑定只接受同一仓库。
