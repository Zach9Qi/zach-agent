---
status: active
updated: 2026-12-01
---

# harness 改进清单

代理对 harness（钩子守卫、机械检查、git 钩子、CI、模板、子代理 prompt）的改进建议写在这里。实施时单独开 PR，在描述里写清理由。

每条写清：现象（附 PR、CI 运行或命令输出里的证据）、出现次数、建议的机械化方案。同一问题出现两次以上才值得改 harness。

已修复条目归档于 [completed/harness-changelog.md](completed/harness-changelog.md)（下一可用编号：`H-018`）。

| 编号 | 现象 | 证据 | 建议 | 状态 |
|---|---|---|---|---|
| H-016 | worktree 会话的 `Stop` 钩子按主检出判定：主检出切到 `task/T-009-react-loop` 且有 7 个改动时，在 `chore/review-gate` worktree 里工作的会话被要求写 `.handoffs/task__T-009-react-loop.md`；`SessionStart` 简报同理 | 2026-12-01 本会话结束回复时被拦一次；`harness/bin/lib/handoff.py` 全程使用 `core.ROOT` 与不带 cwd 的 git 调用 | `on_stop` / `on_session_start` 从钩子输入取 `cwd`，`handoff.py` 的分支、改动、交接目录按该仓库根计算；补临时 worktree 集成测试 | 待处理（出现 1 次，worktree 用法增多后必然复现） |
