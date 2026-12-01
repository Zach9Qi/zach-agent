---
status: proposed
updated: 2026-12-01
---

# ADR-0008 审查触发与 PR 正文门禁机械化

补充 [ADR-0004](0004-harness-slimming.md)：不恢复审查状态机与审查记录文件，用“策略判定 + 开 PR 时的钩子 + CI 复核 PR 正文”保证该审的改动审到 `approve` 才能合并。

## 背景
2026-12-01 对 T-004～T-008 的流程审计发现：
- 是否调用 reviewer 由代理按“按需”自行判断。人类反馈在 Claude Code 里几乎每次都要手动提醒才会审。
- PR #9（T-005，改了 harness 的 design-guard 门禁）第二轮审查仍是 request_changes（2 major），作者写“全部已处理”后直接合并，修复无人复核。
- PR #15（T-008，定义 M1 公共契约）正文缺“风险与人类关注点”一节。人工批准数为 0、PR 几分钟内合并时，这一节是人类唯一的把关点。
- planner 的“约 400 行”把测试算进 diff，5 个任务里 4 个超限（T-008 新增 2888 行，其中测试 1358 行），规则失去约束力。

## 决策
1. `harness/policy.json` 新增 `review` 段。以下任一条件满足即必须审查，判定实现于 `harness/bin/lib/review.py`：
   - 任务 risk 属于 `required_risks`（medium、high）；
   - 改动命中 `required_paths`：harness、CI、钩子、`crates/agent-core/src/`、`src-tauri/src/`、capabilities、ADR。
2. 三处共用同一判定：
   - `hx review-needed`：代理在门禁全绿后自查。
   - PreToolUse 钩子：拦截 `gh pr create/edit`。正文必须经 `--body-file` 传入；模板四节齐全；需审查时，“证据”里的“- 审查：”行须写明 reviewer，并以固定写法“最终结论：approve”结尾。只认行尾这一处，自由行文里的“尚未 approve”“等待 approve”不算；模板占位（`<…>`）原样保留会被拒。
   - `.github/workflows/pr-body.yml`：在正文或标签变更时运行 `hx check pr` 复核。检查程序、`policy.json` 与任务表风险取自基线分支检出（`base/`），PR 检出（`pr/`）只用来计算改动、读取新增任务。改门禁的 PR 不能由改过的门禁裁决自己。工作流只有 `contents: read` 权限，检出时不保留凭据。
3. 豁免只走人类：三轮仍未通过时写“最终结论：交人类决定”。钩子据此放行开 PR，CI 仍要求人类加 `review-waived` 标签。代理执行带该标签的 `gh` 命令会被 `review-waiver` 规则拦截。
4. 400 行规则改为只计非测试代码。`hx review-needed` 按同一口径统计并在超限时提示，不拦截。

## 备选方案与放弃原因
- **只改 AGENTS.md / CLAUDE.md 的措辞**：现状就是文字规则，审计证明代理会跳过。
- **把审查结果写成本地记录文件，由钩子校验**：等于恢复 ADR-0004 移除的审查状态与回执，代理同样可以伪造。
- **要求 GitHub 上的人工批准**：单人项目里人类就是作者账号，无法自批；而且这样一来，代理的审查结论就没有地方承载了。
- **超限直接拦截 PR**：行数只是拆分参考，结构测试与协议对照这类任务超限有合理原因，硬拦会逼出无意义的拆分。

## 后果（好的和坏的）
- 好：审不审由规则决定，代理在 `gh pr create` 这个时间点就会被拦下。钩子按命令文本做尽力而为的解析，覆盖续行、`bash -c`、`gh api` 写 pulls 等常见写法；最终的强制力在 `pr-body` 必需检查。T-005 那种“最后一轮仍 request_changes”的 PR 开不出来，CI 上也过不了。
- 好：PR 模板缺节在开 PR 前就被拦住。
- 坏：审查行是代理自己写的文字，规则防的是遗漏和流程走样，防不了蓄意伪造。伪造靠人类抽查 PR 与 reviewer 子代理的会话记录兜底。
- 坏：`pr-body` 要人类在分支保护里加为必需检查才有强制力。加之前它只是红灯提示。
- 坏：`gh pr create` 不能再用内联 `--body` 与 heredoc，正文要先写文件。

## 如何机械地守住这个决策
- `harness/tests/test_review.py`：判定规则；模板小节；PR #9 与 PR #12 写法的反例和正例；钩子对内联正文的拦截；`review-waived` 标签守卫；`pr-body.yml` 的触发事件与“正文只经 env 传入”；AGENTS.md、CLAUDE.md、multi-agent.md 写明 `hx.py review-needed` 且不再出现“按需调用 reviewer”。
- `harness/tests/test_guard.py` 锁定命令规则集合包含 `review-waiver`。
- `test_review.py` 的 `RepoContextTest` 用临时仓库锁住“按 cwd / `--repo` 取改动与分支”；`WiringTest` 锁住基线检出与最小权限。

## 未覆盖
- `pull_request` 事件运行的工作流文件本身取自 PR，改 `.github/workflows/pr-body.yml` 的 PR 仍可能由改过的工作流裁决自己。改用 `pull_request_target` 能堵上，但它带有基线仓库权限，要单独评估；在此之前，改这个文件的 PR 需要人类重点看。
- `SessionStart` / `Stop` 钩子仍按主检出（`$CLAUDE_PROJECT_DIR`）判断分支与交接，worktree 会话会被主检出所在分支的状态拦截，登记为 harness-backlog H-016，单独处理。
