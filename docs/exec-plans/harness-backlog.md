---
status: active
updated: 2026-12-04
---

# harness 改进清单

代理对 harness（钩子守卫、机械检查、git 钩子、CI、模板、子代理 prompt）的改进建议写在这里。实施时单独开 PR，在描述里写清理由。

每条写清：现象（附 PR、CI 运行或命令输出里的证据）、出现次数、建议的机械化方案。同一问题出现两次以上才值得改 harness。

已修复条目归档于 [completed/harness-changelog.md](completed/harness-changelog.md)（下一可用编号：`H-037`）。

| 编号 | 现象 | 证据 | 建议 | 状态 |
|---|---|---|---|---|
| H-036 | `harness/eslint/design-guard.js` 按独立 token 校验，无法阻止在 `bg-surface-sidebar` 子树内误用 `bg-danger-soft`（T-018 审查遗留 `gate_gap`） | 2026-12-02 PR #37 / T-018 审查 `efcd505e` R1 `gate_gap`；现 `design-guard.js` 尚未覆盖该组合 | 在 `design-guard.js` 或前端设计结构测试中补充侧栏子树内 `bg-danger-soft` 组合禁用检查并配正反用例 | todo |
| H-037 | `pre-push` 跑 `cargo test --workspace` 时若 `target/debug/zach-agent.exe` 正被运行的桌面应用占用，链接阶段报 `failed to remove file`，推送直接失败；`hx gate` 已能自动检测并复用共享构建目录，钩子没有 | 2026-12-05 分支 `chore/harness-pi-minor-followups` 推送：`[pre-push] 失败： rs-test`，`cargo test` 报 `os error 5`；同一时刻 `hx gate` 打印“检测到 target/debug/zach-agent.exe 被占用，自动复用共享构建目录”并通过 | 把 gate 的占用检测与 `CARGO_TARGET_DIR` 复用抽成 `harness/bin` 里的公共入口，`pre-push` 与 `gate` 共用；或在 runbook 写明推送前需关闭运行中的应用 | todo |
