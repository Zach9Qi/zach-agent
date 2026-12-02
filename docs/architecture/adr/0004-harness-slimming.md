---
status: accepted
updated: 2026-11-30
---

# ADR-0004 harness 瘦身：回归原生 Git/CI 门禁

替代 [ADR-0001](0001-agent-harness.md) 中的状态机、回执、本地自锁与强制跨模型审查部分。机械检查（slop、测试完整性、文档健康、提交信息格式）与子代理定义保留。

> 补充：跨会话交接已由 [ADR-0005](0005-branch-isolated-session-handoff.md) 以零状态文件的“本机 `.handoffs/<分支>.md` + 只读 `SessionStart` + 轻量 `Stop`”方案补回；状态机、回执与写路径自锁仍保持移除。

## 背景
ADR-0001 的 harness 跑完 T-001、T-002 两个任务后，仪式成本超过了收益：
- 守卫的 `guard.py` 有 863 行，大部分是用 shell 分词和 Python AST 猜命令会不会写受保护路径；H-001、H-005、H-009 三次误报都出在这里，每次修复都让猜测逻辑更复杂。
- 状态机（tasks.json、progress.md、inbox.md、回执指纹、审查记录）要求每个任务走 start/submit/review/done，`hx task done` 自动提交在 T-002 上第 2 次触发 H-011，需要手动补提交。
- T-002 一次跨模型审查耗时 667 秒；Stop 钩子要求回执与指纹一致才能结束会话，修一行文档也要重跑 full 验证。
- harness 自测 1342 行，多数在测试状态机和审查循环本身，而且会写入真实的 harness/state/。

## 决策
1. 钩子：两种 CLI 只保留 PreToolUse，只拦截读取密钥（`.env`、`secrets/`、证书私钥）与高危命令（递归删除根/家/当前目录、`git reset --hard`、`--no-verify`/改 hooksPath、强推、直推 main）。移除 Stop、PostToolUse、SessionStart，移除写路径自锁和 `HX_UNLOCK_HARNESS`。
2. 门禁回归原生：`.githooks/pre-commit` 直接跑 lint、typecheck、rs-fmt、slop、tests-integrity、docs；`.githooks/pre-push` 与 CI 跑全量单测、clippy 和 harness 自测。不再有回执和指纹。
3. 提交信息只检查格式（`类型(范围): 中文描述`，72 字符），不再要求 `Task: T-xxx` trailer。CI 去掉 `hx ci-gate` 标签检查。
4. 删除任务状态机：`hx task/log/review/loop/boot/verify/archive/stats/inbox/release-check` 及 harness/state/。任务表改为 [docs/specs/README.md](../../specs/README.md) 里的一张表，验收项写在各自 spec 里。
5. 审查按需且只做静态审查：能用代码检查出来的错误必须在审查前由门禁暴露，门禁全绿后才调用 reviewer。reviewer 不构建、不跑测试、不写探针，只对照 spec 推演语义、测试约束力与失败场景；只能靠运行确认的疑点按“缺测试”上报；本可被机器拦住的问题记在 finding 的 `gate_gap`，修复时补上对应检查。Claude 侧默认 `effort: high`：审查不跑构建和测试，推理深度是唯一的投入，不在这里省；跨模型审查是可选手段，不再是合并前置条件。

## 备选方案与放弃原因
- 只修 H-011 等已知问题、保留状态机：每个问题都能修，但修复本身在增加 harness 体积，转向循环在加强仪式而不是减少错误。
- 保留写路径自锁但简化判定（只看 Edit/Write 的目标路径）：代理仍可以用 shell 绕过，挡不住真正想绕过的情况，却会继续挡住正常的 harness 维护。受保护文件的改动在 PR diff 里一眼可见，交给 PR 审查。
- 完全删除 hx：slop、tests-integrity、docs 检查和 sync-agents 没有现成的原生替代，保留为小工具（约 130 行入口 + 检查模块）。

## 后果（好的和坏的）
- 好：本地流程就是 git/bun/cargo；钩子误报面只剩一组正则；harness 自测 33 条，只读，不写 harness/state/。
- 好：门禁在 pre-commit/pre-push/CI 三处定义，CI 每一步单独显示，失败一眼能看到是哪个。
- 坏：代理可以直接改 AGENTS.md、harness/、.github/。reward hacking 风险转由 PR 审查承担。2026-12-02 起人类授权代理在 CI 全绿且 reviewer approve 后自行合并（含 harness PR，见 AGENTS.md 第 6 步）；放宽门禁的改动仍交人类合并，其余由人类事后抽查。
- 坏：失去跨会话的机械交接（progress.md、启动简报）。交接写进 PR 描述或 spec。
- 坏：pre-commit、pre-push、CI 三处列出的命令需要手工保持一致，由 `harness/tests/test_checks.py` 的 `NativeGatesTest` 检查关键命令都在。

## 如何机械地守住这个决策
- `harness/tests/test_guard.py`：命令规则恰好是上述高危集合；写入原受保护路径放行；钩子配置只注册 PreToolUse；钩子与 hx 运行后 harness/ 下文件集合不变；源码不引用 harness/state。
- `harness/tests/test_checks.py`：提交信息不要求 Task trailer；pre-commit/pre-push/CI 包含约定的命令且不含 `verify`、`ci-gate`；hx 不再接受状态机子命令；reviewer 的 effort 为 high。
