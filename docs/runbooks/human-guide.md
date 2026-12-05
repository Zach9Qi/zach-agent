---
status: active
updated: 2026-12-02
---

# 人类指南

你的角色是产品负责人兼最后一道闸门。日常入口是 GitHub 上的 PR 列表和 [docs/specs/README.md](../specs/README.md) 的任务表。

## 一次性初始化
1. 安装 git 钩子并生成子代理：`python harness/bin/hx.py setup`
2. 在 GitHub 建仓并推送 main，然后在仓库设置里：
   - **分支保护（main）**：必须通过 PR 合并；必需检查选 `verify (ubuntu-latest)`、`verify (windows-latest)`；不要求人工批准（代理在 CI 全绿且审查 approve 后自行合并，见 AGENTS.md 第 6 步）；禁止强推；允许 auto-merge。
   - **CODEOWNERS**：把 `.github/CODEOWNERS` 里的占位用户名换成你的 GitHub 用户名。
3. 填写 `docs/product/vision.md`。

## 日常
| 事情 | 频率 | 做法 |
|---|---|---|
| 抽查已合并 PR | 随时 | 代理在 CI 全绿且审查 approve 后自行 squash 合并（发布 PR 与写明须人类拍板的除外）；看 PR 描述里的证据和“风险与人类关注点”，有问题开 revert PR 或提新任务 |
| 处理 blocked 任务 | 任务表出现 blocked 时 | 读 spec 的“待澄清”，在 spec 里写下决定，把状态改回 todo |
| 抽查 PR | 每周一个 | 按 docs/quality/review-rubric.md 独立看一遍；发现漏审就记入 harness-backlog |
| 调整方向 | 按需 | 改 vision.md，然后让 planner 重新拆任务 |
| 发布 | 按里程碑 | 见 release.md |

## 改 harness 本身
代理可以直接改 AGENTS.md、CLAUDE.md、harness/、.claude/、.agents/、.githooks/、.github/，本地不再自锁（见 ADR-0004）。这些 PR 同样由代理在审查 approve 后自行合并，你事后抽查；以下放宽门禁或守卫的改动代理不自行合并，交你决定：
- 删减门禁（pre-commit、pre-push、ci.yml 里少了命令）、放宽 `policy.json` / `.claude/settings.json` / `.agents/hooks.json` / `.pi/extensions/` 的规则或钩子、往 `harness/test-waivers.json` 加豁免，或放宽 `AGENTS.md` 第 6 步合并授权，都要在 PR 描述里写清理由并交你合并。
- harness 自测（`python -m unittest discover -s harness/tests`）按变更域在 pre-push 和 CI 里触发（改动 harness 时必跑），`NativeGatesTest` 会在三处门禁缺少关键命令或保守默认时失败。

## 启动工作与跨会话交接
- 在仓库里打开 Claude Code 或 `agy`，`SessionStart` 钩子会按当前分支注入薄启动简报（现场锚点、未合并提交或最新基线、当前分支交接摘要与按需指针；子代理自动跳过）；随时可用 `python harness/bin/hx.py handoff [--full|--all]` 查看全文或同工作区其他分支摘要。
- 交接文件按工作区（含各 worktree）与分支独立隔离在 `.handoffs/<分支slug>.md`（上限 30 行 / 1500 字符，不进 PR diff）；改动文件或新提交后 `Stop` 钩子会兜底刷新。主工作区旧分支删除后可运行 `python harness/bin/hx.py handoff --prune` 清理。
- 多会话并行：有多个依赖已就绪且不改同一组源码文件的任务时，先由 planner 按域分批（单批 ≤ 3 份 spec 或 ≤ 1 个高风险域）合入 spec 到 `main`，再用 `python harness/bin/hx.py worktree add <分支>` 为每个任务建独立目录（含独立 `.handoffs/`），各开一个会话并行开发；合并后运行 `python harness/bin/hx.py worktree remove <分支>` 一并清理目录与该 worktree 交接。
- 平时直接说“做任务表里的下一个任务”即可开工；纯聊天讨论完关键决定准备换会话时，可顺口说一句“写交接”。

## 什么时候要警惕
- PR 改了测试文件且断言变少，或新增了测试豁免。
- 同一类审查意见反复出现：应该把它变成 lint。
- 任务表里 blocked 的任务越积越多：通常是 spec 太大或太含糊，回到 vision 和 spec 层面解决，而不是在代码层面推。
