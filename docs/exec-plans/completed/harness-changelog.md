---
status: active
updated: 2026-12-02
---

# harness 改进归档记录

从 [harness-backlog.md](../harness-backlog.md) 迁入的已修复或已作废条目。

H-001～H-013（ADR-0004 瘦身前的状态机与审查包时代）见 [harness-changelog-2026-11.md](harness-changelog-2026-11.md)。

| 编号 | 现象 | 证据 | 建议 | 状态 |
|---|---|---|---|---|
| H-014 | Antigravity 子代理模式下 `reviewer` 保留旧 `H-006` 的无参 `finish` 工具，导致每轮审查在 `send_message` 后再调 `finish` 并复述整份 JSON，主会话重复收两份 | 2026-12-01 PR #21 审查两轮均复现：首轮 8.8KB、复审 4.5KB JSON 各重复投递，多耗 ~6.8k output tokens 与 2 轮调用 | 从 `roles.json` `reviewer.agy.tools` 移除 `finish`，在 `reviewer.md` 禁止重复贴 JSON 并约束按需定点检索、不假设 `rg` | 已修复（2026-12-01）：移除 `finish` 并同步双 CLI 代理定义，`AgentsTest` 锁定防回退 |
| H-015 | `.githooks/pre-push` 未消费 `ci_scope.py` 的 `harness` 域，纯文档/业务改动推送仍无条件跑 17.5s `harness/tests`，比 CI（7s/15s）更慢 | 2026-12-01 PR #21 纯 `docs/` 分支推送跑 79 项测试耗 17.5s；`ci.yml:161` 已按域跳过但 `pre-push:53` 与 `NativeGatesTest` 锁死顶层运行 | `pre-push` 增加 `scope_harness=true` 保守默认与 `harness=true/false` 门控，`NativeGatesTest` 改为校验顶层默认与条件块，并将受自测断言的 `multi-agent.md`/`.gitignore`/`Cargo.toml` 纳入 `harness` 域 | 已修复（2026-12-01）：与 `ci.yml` 域过滤对齐，补 `NativeGatesTest` 与 `ci_scope` AST 守卫测试 |
| H-016 | `SessionStart` 简报即使已完整呈现短交接（无截断无历史段），末尾仍打印“按需读取完整交接”，诱导主会话冷启动重读同一文件 | 2026-12-01 PR #21 会话启动：`.handoffs/main.md` 仅 14 行已全量展示，主会话 L3 仍重复 `read_file` | `handoff.py` 跟踪摘要是否存在截断/超条数/历史段；完整展示时标注“无需重读”，有省略才给 `--full` 指针 | 已修复（2026-12-01）：新增 `_extract_handoff_digest` 省略判定与 `test_handoff.py` 6 组覆盖 |
| H-017 | 批量规划单次塞 5 份跨 4 域 spec + 2 份 ADR 致两子代理上下文破 247k、缓存失效，且缺非任务分支命名、锁文件并行与 PowerShell `;` 纪律 | 2026-12-01 PR #21：`planner` 11m47s（228k 缓存失效）、`reviewer` 6m35s（单步 42k 思考）、主会话查分支名绕 4 轮且多处用 `;` | 限制单批 ≤ 3 份 spec 或 ≤ 1 个高风险域并先用 `explorer` 提炼 SPI 摘要；补齐分支命名、锁文件重算与 PowerShell 纪律 | 已修复（2026-12-01）：更新 `AGENTS.md`、`multi-agent.md`、`planner.md` 并加 `AgentsTest` 约束 |
| H-018 | 脏工作区纯问答会话被 `Stop` 钩子连续误拦：纯文字零工具轮次因 `bool(turn_tools)` 被 fail-closed，只读 `git ls-files`/`git status` 亦被整类判为写命令 | 2026-12-02 会话 `26af4ead` 在 `task/T-020-approval-policy` 脏工作区仅问答 `docs/specs/` 机制连拦 2 次（`hook.py:184,236`） | 双 CLI 日志完好且有非空文字回复、零工具调用时直接放行；新增极窄只读 `git` 白名单（禁元字符/全局选项/写参数，兼容 agy 双重引号） | 已修复（2026-12-02）：更新 `hook.py` 与 `ADR-0005`，`test_handoff.py` 补全正负向单测 |
| H-019 | 独立 worktree 推送 harness 改动时 `pre-push` 继承 Git 注入的 `GIT_DIR` 等变量，致 22 个临时 git 仓库单测 `git add .` 报 exit 128 并污染外层 `.git/config` | 2026-12-02 在 `chore__stop-hook-readonly` worktree 执行 `git push` 触发 `pre-push` 报 `errors=22` 且写入 `bare=true`/`user.name=Test` | `.githooks/pre-push` 顶层 `unset GIT_*` 定位变量，且 `harness/tests` 临时仓库单测统一隔离 `GIT_*` 环境 | 已修复（2026-12-02）：更新 `.githooks/pre-push`、新增 `git_env.py` 并在 `NativeGatesTest`/`WorktreeCliTest` 锁定防回归 |
| H-020 | Claude Desktop worktree 会话的钩子读主检出（`core.ROOT` 按脚本位置推出），简报给错分支、自身交接不被检查 | 2026-12-01 T-014/015/016/020 四个 worktree 会话简报均为 T-011；会话 `1f3a8984` 被主检出改动拦两次 | 按会话起始 `cwd` 解析同仓库工作区根 | 已修复（2026-12-02）：`core.session_root`、`hook.bind_session_root`，`test_session_root.py` |
| H-021 | `Stop` 按仓库状态而非本轮行为判定，迫使会话代写他人交接；AGENTS.md 要求提交前写交接致每次提交必拦一轮 | 会话 `7eefd53e` 11:56、12:03 两次被拦；只读 `git` 白名单在历史 1190 条 Bash 中仅命中 1 条 | 本轮无变化即放行，交接改为提交后写 | 已修复（2026-12-02）：真人回合边界 + `stop_check(since=)`（含 reflog 与重命名信号），同步 AGENTS.md 与 ADR-0005 |
| H-022 | 合并权限三方不一致：AGENTS.md 要求请求人类合并，settings 只放行 `gh pr merge --auto`，人类又让代理合并，导致反复被拦 | 12-01 会话 `7fa7deb0` 三次、`2bd1be00` 一次合并被拦；12-02 人类明确授权代理自行合并 | AGENTS.md 第 6 步写明自行合并条件，settings 放行 `gh pr merge`，`policy.json` 新增 `merge-guard` 要求字面 SHA 的 `--match-head-commit` 并禁 `--admin`；harness PR 同样自行合并、放宽门禁交人类，ADR-0004 同步 | 已修复（2026-12-02）：`test_cli_parity.py` 的 `MergeGuardTest`、`ConfigParityTest` |
| H-023 | Antigravity 侧未跟上 H-020/H-021：Stop 仍按仓库状态判定、不按工作区定位；Claude 侧 `Grep` 不经密钥守卫而 agy 的 `grep_search` 经过 | PR #32 只改了 Claude 分支；`.claude/settings.json` 守卫 matcher 为 `Bash|PowerShell|Read` | agy 取最后一条 `USER_INPUT.created_at` 作本轮起点，单一 `workspacePaths` 时定位工作区；Claude matcher 补 `Grep` | 已修复（2026-12-02）：`hook.agy_turn_started_at`，`test_cli_parity.py` 的 agy 用例 |
