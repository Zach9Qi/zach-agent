---
status: active
updated: 2026-11-30
---

# harness 改进清单

代理对 harness（门禁、钩子、模板、子代理 prompt）的改进建议写在这里。harness 受保护，由人类开启 harness 模式（`HX_UNLOCK_HARNESS=1`）后实施，或由人类在 PR 上加 `harness-approved` 标签。

每条写清：现象（附 events.log 或进度日志里的证据）、出现次数、建议的机械化方案。同一问题出现两次以上才值得改 harness。

已修复条目归档于 [completed/harness-changelog.md](completed/harness-changelog.md)（下一可用编号：`H-014`）。

| 编号 | 现象 | 证据 | 建议 | 状态 |
|---|---|---|---|---|
| H-011 | `hx task done T-001` 内部 `commit_state` 自动提交时，pre-commit 钩子的 `verify --fast` 失败 2 项，其中一项抛 `FileNotFoundError: <仓库根>/docs/specs/T-001.md`（真实仓库的 spec 是 `T-001-scaffold.md`）；任务状态与 spec 已改为 done，但只暂存未提交 | 2026-11-30 13:33 出现 1 次；15:29 `hx task done T-002` 第 2 次出现，同样 2 项失败、同一 `FileNotFoundError docs/specs/T-001.md`，手动 `git commit` 通过 8/8（ce0369d）。随后单独运行 `hx githook pre-commit` 与手动 `git commit` 同样三个文件均通过（065f8dc），未复现。`harness/tests/test_harness.py:487`、`:547` 的临时仓库夹具正是用 `docs/specs/T-001.md`，疑似自测在钩子环境（hx 进程内再起 git 钩子）下把路径解析到了真实仓库根 | 先补证据：`commit_state` 提交失败时把钩子完整输出写进 events.log 和收件箱，而不是只留暂存区；自测夹具统一 patch `core.ROOT`，并在子进程中清掉 `GIT_DIR`/`GIT_INDEX_FILE` 等钩子注入的环境变量。再出现一次再实施（已第 2 次出现，条件满足） | 待实施 |
