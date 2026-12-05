---
status: superseded
updated: 2026-12-05
---

# ADR-0005 按分支与 worktree 隔离的跨会话交接闭环

> 已被 [ADR-0016](0016-harness-v3.md) 替代：交接改为 git 即交接，Stop 只拦未提交的已跟踪改动，`hx handoff` 已删除。下文保留作为历史记录。

补充 [ADR-0004](0004-harness-slimming.md)：不恢复状态机、`harness/state/` 与全量回执拦截，而是用“本工作区按分支隔离的精简覆写快照 + 按分支裁剪的薄 `SessionStart` + 轻量 `Stop` + 任务表一致性检查”补齐跨会话交接。

## 背景
ADR-0004 移除 `harness/state/` 和 `SessionStart`/`Stop` 后，新会话出现三个断口：
- 未开 PR 时（中途切会话、Claude Code 与 Antigravity 切换、里程碑交界规划）没有明确交接落点，`AGENTS.md` 未约定交接动作；
- 新会话启动没有自动简报，需要人类每次翻 `git log` 和任务表口述背景；
- `docs/specs/README.md` 规定“PR 合并后改成 `done`”，在 `main` 禁止直推下形成死角（PR #5 合并 `T-003` 后任务表仍停留在 `doing`）。

后续运行暴露出启动上下文膨胀问题：全量注入交接正文（含已提交 PR 明细）、固定 5 条旧提交、全量待办表与其他活跃分支摘要会让每次会话开头常驻 2,600–5,000+ 字符陈旧噪音，且可能将作者自述误注入 `reviewer` 等子代理。因此将简报重构为“薄索引 + 按需展开”。

## 决策
1. **按工作区（含各 worktree）与分支独立隔离的覆写快照（`.handoffs/<分支slug>.md`）**：
   - 根目录 `.handoffs/` 加入 `.gitignore`，不入库；每个 `git worktree` 拥有独立的 `<worktree>/.handoffs/`，互不串扰，移除 worktree 时随目录清理。
   - **按会话 cwd 定位工作区**：Claude Desktop 的 worktree 会话（`.claude/worktrees/`）经 `$CLAUDE_PROJECT_DIR` 运行主检出里的钩子，钩子优先按会话日志首条记录的 `cwd`（会话起始工作区，避免 `cd` 漂移）、其次按载荷 `cwd` 解析同仓库（共享 git 目录一致）的工作区根后再读分支、改动与交接；Antigravity 载荷只有 `workspacePaths`，仅单一工作区时据此定位；都无法解析时回退脚本所在检出。策略文件仍取自运行中的钩子代码所在检出。
   - 分支名按 `branch_slug` 映射为单文件（`/` 转 `__`，如 `task/T-004` → `.handoffs/task__T-004.md`），模板见 [handoff.md](../../../harness/templates/handoff.md)。
   - 预算收紧为 `harness/policy.json` 硬上限 **30 行 / 1500 字符**，只记当前状态、现场与阻塞、下一步与待人类决定，不复述已提交 PR 明细，长期工程坑归档到 ADR 或 `tech-debt.md`。
2. **薄 `SessionStart` 钩子 + 按需拉取 `hx handoff`**：
   - Claude Code（`.claude/settings.json`）与 Antigravity（`.agents/hooks.json`）调用只读 `harness/hooks/hook.py --event session_start`：
     - **子代理豁免**：识别 Claude `agent_type` 与 Antigravity 显式子代理标识；对 Antigravity 运行时载荷仅在存在非空 `lastUserInput` 或 `transcriptPath` 已含 `USER_INPUT` 时注入，子代理（无 `USER_INPUT`）直接跳过，防止作者交接污染 `reviewer` 等子代理。
     - **分支裁剪**：`main` 只显示最新 1 条 commit、非空待办任务表与进行中计划；特性分支只显示 `base..HEAD` 未合并提交（上限 3 条）与分支名匹配到的单条 spec 路径，不塞入无关任务表或执行计划；独立 worktree 在首行显式标注。
     - **交接摘要而非全文**：默认仅注入交接核心摘要（状态、现场与阻塞、下一步、待人类决定）；相对原文存在省略或截断时附按需读取与 `--full` 指针，全文已完整展示时显式标注无需重读，避免会话冷启动冗余读文件；不展开同工作区其他分支详情（仅在存在时给 1 行计数提示）；Claude `source="compact"` 仅注入最薄锚点与摘要。
   - `python harness/bin/hx.py handoff` 支持 `--full`（展开当前交接正文）、`--all`（展开同工作区其他分支与全局任务/计划）、`--path`、`--prune`。
3. **轻量只读 `Stop` 钩子兜底写入**：
   - 仅检查两类条件：当前交接超预算（或非 UTF-8 编码），或工作区存在改动（含整目录删除）/ 非主分支有领先基线的新提交而当前分支交接缺失或早于最新改动/提交。
   - **只追究本轮造成的变化**：两侧都从会话日志取本轮真人消息时间（Claude 跳过 isMeta、压缩摘要、后台任务通知、CI 事件、中断标记等自动记录；Antigravity 取最后一条 `USER_INPUT` 的 `created_at`），若此后脏文件（重命名另看父目录）、HEAD 提交时间、HEAD reflog 与当前交接均无变化（只读排查、其他会话或工具留下的旧改动），直接放行，不要求本会话代写交接；本轮有提交时交接须在提交之后覆写。时间无法解析或本轮内发生过压缩时回退严格判定；同一轮内真人插话会把本轮起点后移，属已知局限。
   - 纯读/纯问答轮次（含零工具纯文字回复、只读工具与极窄无副作用 `git` 查询命令）与等待后台任务（`fullyIdle: false`）直接放行；防死循环结合 Claude `stop_hook_active`、Antigravity `continuationActive` 及只读扫描 `transcriptPath`（无 `USER_INPUT` 的子代理直接豁免，同一 `USER_INPUT` 回合内已出现拦截记录即放行），全程不写任何状态文件。
4. **修正任务表流转并加一致性检查**：
   - `docs/specs/README.md` 改为“验收通过准备提 PR 时在同一 PR 内把任务表与对应 spec frontmatter 同步改为 `done`”。
   - `hx check docs` 校验任务表与对应 spec frontmatter 的 `done` 状态一致。

## 备选方案与放弃原因
- **单份入库 `docs/HANDOFF.md`**：多需求并行时必然合并冲突；在 `main` 上记录规划交接会弄脏工作区。
- **跨 worktree 共享主仓库 `.handoffs/`**：多工作区并发读写与清理时职责边界模糊，删掉子 worktree 后仍需额外跨目录 prune；各 worktree 独立隔离使现场生命周期与工作区目录一致。
- **在 `SessionStart` 全文倾倒交接与全量列表**：会话推进后顶部静态快照会迅速过时，且并行期线性膨胀，稀释模型注意力。

## 后果（好的和坏的）
- 好：启动简报稳定在 ~400–650 字符，多 worktree 零冲突、零 PR 噪音，子代理免受作者自述污染。
- 坏：`.handoffs/` 不随 git 推送，跨机器同步仍依赖已推送提交、任务表与执行计划；需要历史细节时多一次按需读取。
- 坏：整轮纯聊天未修改文件时，`Stop` 钩子无法区分随口提问与重要拍板，仍需按 `AGENTS.md` 主动落盘或由人类口令触发。

## 如何机械地守住这个决策
- `harness/tests/test_handoff.py`：覆盖分支 slug、特性分支与 `main` 薄简报裁剪、`--full`/`--all`/`compact` 模式、真实 `git worktree` 独立 `.handoffs/` 隔离、`--prune`、轻量 `Stop` 判定、双 CLI `SessionStart` 子代理豁免与防死循环。
- `harness/tests/test_guard.py`：`test_hook_configs_register_expected_events` 与 `NoStateTest` 验证零状态写入。
- `harness/tests/test_checks.py`：锁定 `policy.json` 交接与 `AGENTS.md`/`CLAUDE.md` 预算上限及任务表与 spec frontmatter `done` 同步。
