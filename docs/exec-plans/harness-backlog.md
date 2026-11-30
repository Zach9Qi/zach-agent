---
status: active
updated: 2026-11-30
---

# harness 改进清单

代理对 harness（门禁、钩子、模板、子代理 prompt）的改进建议写在这里。harness 受保护，由人类开启 harness 模式（`HX_UNLOCK_HARNESS=1`）后实施，或由人类在 PR 上加 `harness-approved` 标签。

每条写清：现象（附 events.log 或进度日志里的证据）、出现次数、建议的机械化方案。同一问题出现两次以上才值得改 harness。

| 编号 | 现象 | 证据 | 建议 | 状态 |
|---|---|---|---|---|
| H-001 | 命令守卫把 heredoc 正文当成命令检查：正文里同时出现 `harness/` 和 `install` 等词时误报 | 2026-11-29 搭建 harness 时写 docs 被拦 | 分析前剥离 heredoc 正文，只检查重定向目标 | 已修复（2026-11-29 安装） |
| H-002 | `no-verify` 规则把只读的 `git config core.hooksPath`（查看当前值）也拦了 | 2026-11-29 安装后核对钩子路径时被拦 | 只拦带值的写法：`core\.hooksPath\s+\S` 与 `--unset core.hooksPath`；补一条自测 | 已修复（2026-11-29） |
| H-003 | 产品技术栈切换为 Bun + Cargo Workspace（含独立微内核 `crates/agent-core`），但门禁、CI 与 T-001~T-003 验收命令仍写死 `pnpm` 与单包 `src-tauri/Cargo.toml` | 2026-11-30 定稿 `vision.md` 与 `overview.md` | 在 harness 模式下将 `policy.json`、`ci.yml`、`.claude/settings.json`、`loop.py`、`AGENTS.md`、`test_harness.py` 及 `tasks.json` 中的 `pnpm` / `pnpm-lock.yaml` 切换为 `bun` / `bun.lock`，Rust 门禁切换为根 `Cargo.toml` `--workspace` 全覆盖 | 已修复（2026-11-30）：`slop.exclude` 只加 `bun.lock`、`bun.lockb`，`crates/` 不排除且并入 `debug-leftover`；自测 `ToolchainPolicyTest` 8 项防回退 |
| H-004 | `hx review run T-xxx --cli agy` 必然失败：agy 1.5.20 报 `unknown agent "reviewer" (no custom agents are available)`，hx 随后报“审查输出里没有合法 JSON”。所有 medium/high 任务都卡在跨模型审查，出现一次就阻塞流程 | 2026-11-30 T-001 审查：原始输出 `harness/state/loop/T-001-review-1796003249.log`（`status: ERROR`，0 turns）；仓库根目录 `agy agents` 列表为空 | 推测原因（未验证，探针命令被受保护路径钩子拦下）：sync-agents 生成器（`harness/bin` 第 48 行）对所有代理默认写 `mainAgent: false`，而 `policy.json` 的 agy review 参数 `--agent reviewer` 把它当会话主代理。建议：reviewer 定义加 `mainAgent: true`，重新 `hx sync-agents`，确认 `agy agents` 能列出 reviewer；补自测断言 `loop.clis.*.review` 中 `--agent` 引用的代理生成后为 `mainAgent: true` | 已修复（2026-11-30）：`reviewer.agy` 设 `mainAgent: true` 并同步，`agy` 循环去掉不支持的 `--mode plan/auto`；自测 `AgyLoopPolicyTest` 防回退 |
| H-005 | 命令守卫仍把 heredoc 正文当成路径改动：`python - <<'EOF'` 只改 `docs/exec-plans/harness-backlog.md`，正文提到 `harness/bin`、`harness/state/loop/` 就被判为改动受保护路径；在临时目录里建 `.agents/agents/` 探针也被拦 | 2026-11-30 T-001 审查排障时两次被拦 | H-001 的剥离只覆盖了部分情况。只按写入目标（重定向、`cp`/`mv`/`sed -i` 目标、`open(...,'w')`）判断，并把仓库外的绝对路径排除 | 已修复（2026-11-30）：按重定向、shell 写命令与 Python AST 写入目标判定，排除仓库外绝对路径与临时目录变量；补 `GuardTest` 防回退单测 |
