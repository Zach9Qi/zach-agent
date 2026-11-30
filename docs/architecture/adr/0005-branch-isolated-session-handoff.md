---
status: accepted
updated: 2026-11-30
---

# ADR-0005 按分支隔离的跨会话交接闭环

补充 [ADR-0004](0004-harness-slimming.md)：不恢复状态机、`harness/state/` 与全量回执拦截，而是用“本机按分支隔离的覆写快照 + 只读 `SessionStart` + 轻量 `Stop` + 任务表一致性检查”补齐跨会话交接。

## 背景
ADR-0004 移除 `harness/state/` 和 `SessionStart`/`Stop` 后，新会话出现三个断口：
- 未开 PR 时（中途切会话、Claude Code 与 Antigravity 切换、里程碑交界规划）没有明确交接落点，`AGENTS.md` 未约定交接动作；
- 新会话启动没有自动简报，需要人类每次翻 `git log` 和任务表口述背景；
- `docs/specs/README.md` 规定“PR 合并后改成 `done`”，在 `main` 禁止直推下形成死角（PR #5 合并 `T-003` 后任务表仍停留在 `doing`）。

## 决策
1. **本机按分支隔离的覆写式快照（`.handoffs/<分支slug>.md`）**：
   - 仓库根目录 `.handoffs/` 加入 `.gitignore`，不进入 git 历史，避免多需求并行时的合并冲突与 `chore(state)` 噪音提交。
   - 分支名按 `branch_slug` 映射为单文件（`/` 转 `__`，如 `task/T-004` → `.handoffs/task__T-004.md`），模板见 [handoff.md](../../../harness/templates/handoff.md)。
   - 每份交接是覆写式当前现场，受 `harness/policy.json` 硬预算约束（上限 60 行 / 3000 字符），不追加历史流水账。
2. **只读 `SessionStart` 钩子 + `hx handoff`**：
   - Claude Code（`.claude/settings.json`）与 Antigravity（`.agents/hooks.json`）恢复纯只读 `SessionStart`，调用 `harness/hooks/hook.py --event session_start`，向新会话注入：当前分支与工作区改动、最近 5 条 commit、`docs/specs/README.md` 未完成任务、`docs/exec-plans/active/` 进行中计划、当前分支交接全文，以及其他本地未删分支交接的 1 行摘要。
   - `python harness/bin/hx.py handoff` 提供手动查看（`--path` 输出路径，`--prune` 显式清理已删分支的旧交接）。
3. **轻量只读 `Stop` 钩子兜底写入**：
   - 仅检查两类条件：当前交接超预算（或非 UTF-8 编码），或工作区存在改动（含整目录删除）/ 非主分支有领先基线的新提交而当前分支交接缺失或早于最新改动/提交。
   - 纯读/纯问答轮次与等待后台任务（`fullyIdle: false`）直接放行；防死循环结合 Claude `stop_hook_active`、Antigravity `continuationActive` 及只读扫描 `transcriptPath`（无 `USER_INPUT` 的子代理直接豁免，同一 `USER_INPUT` 回合内已出现拦截记录即放行），全程不写任何状态文件。
4. **修正任务表流转并加一致性检查**：
   - `docs/specs/README.md` 改为“验收通过准备提 PR 时在同一 PR 内把任务表与对应 spec frontmatter 同步改为 `done`”。
   - `hx check docs` 校验任务表与对应 spec frontmatter 的 `done` 状态一致。

## 备选方案与放弃原因
- **单份入库 `docs/HANDOFF.md`**：多需求并行时不同分支同时修改同一文件，后合入的 PR 必然合并冲突；在 `main` 上记录规划交接也会弄脏工作区。
- **全入库、各自写入 `docs/specs/T-xxx.md`**：适合频繁跨电脑同步半成品分支的场景，但半成品便签会进入 PR diff，且没有对应 spec 的杂活与主干规划讨论仍缺落点。本项目以单机双 CLI 协作为主，故优先本机隔离；项目级长期真相仍入库于 `docs/specs/README.md` 与 `docs/exec-plans/active/`。
- **只加 `SessionStart`、不加 `Stop`**：只解决“读”，不解决“写”，代理结束一轮忘了更新交接时下一会话仍看不到进展。

## 后果（好的和坏的）
- 好：多需求并行零冲突、零 PR 噪音；预算与分支过滤防止膨胀；读写均有机械兜底，且钩子与 `hx handoff` 保持零仓库状态写入。
- 坏：`.handoffs/` 不随 git 推送，换一台电脑克隆仓库时看不到另一台机器上的半成品施工便签（仅能看到已推送的提交、任务表与执行计划）。
- 坏：整轮纯聊天未修改任何文件时，`Stop` 钩子无法区分随口提问与重要拍板，仍需按 `AGENTS.md` 主动落盘或由人类口令触发交接。

## 如何机械地守住这个决策
- `harness/tests/test_handoff.py`：覆盖分支 slug 安全映射、简报聚合与多分支隔离、已删分支 `--prune`、轻量 `Stop` 判定（干净主干放行、脏工作区/新提交/删除文件/超预算拦截）、双 CLI 的 `SessionStart` 与 `Stop` I/O 及防死循环字段。
- `harness/tests/test_guard.py`：`test_hook_configs_register_expected_events` 锁定双端钩子事件集为 `SessionStart` / `PreToolUse` / `Stop`；`NoStateTest` 验证所有钩子与 `hx handoff` 运行后不写入 `harness/`。
- `harness/tests/test_checks.py`：`test_spec_table_and_frontmatter_done_status_must_match` 锁定任务表与 spec frontmatter 的 `done` 同步检查。
