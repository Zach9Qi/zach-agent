---
status: active
updated: 2026-12-04
---

# 多代理分工

原则：**同一工作区/同一组文件写代码单线程；读、审与不同 `git worktree` 下互不相交的任务可以并行**。

## 角色与模型
子代理定义的唯一来源是 harness/agents/（`roles.json` + 各角色 prompt），`python harness/bin/hx.py sync-agents` 生成 `.claude/agents/` 和 `.agents/agents/`，CI 检查两边是否同步。

| 角色 | Claude Code | Antigravity | 什么时候用 |
|---|---|---|---|
| 主会话（高风险/编排） | Opus（高风险核心）；日常可 Sonnet | 主力模型（按需控推理档位） | 任务编排与 `risk: high` 核心实现 |
| implementer | Sonnet | pro | `risk: low/medium` 独立 worktree 并行实现或边界清晰的局部模块任务（Claude 侧灰度控本，严禁降到 Haiku/flash 写业务代码） |
| planner | Opus | pro | 新功能、需求变更、任务过大 |
| explorer | Haiku | flash | 要读超过约 5 个文件才能回答的问题 |
| reviewer | Opus（effort: high） | pro | 按需，门禁全绿后：改动跨模块、定义或修改公共接口/ADR 契约、涉及安全或 IPC 权限时（普通文档改动不审） |
| evaluator | Sonnet | flash | 复杂交互或真实桌面端视觉验收（常规 UI 亮/暗截图默认由 `e2e/*.spec.ts` 产出） |
| gardener | Sonnet | flash | 每周或每个里程碑结束 |

## 宿主适配
三个宿主共用同一套判定，`harness/hooks/hook.py --cli claude|agy|pi` 只做格式适配：

| 宿主 | 接线 | 会话简报 | 命令与密钥守卫 | 交接到期 |
|---|---|---|---|---|
| Claude Code | `.claude/settings.json` | SessionStart 注入 | PreToolUse 硬拦 | Stop 拦回合结束 |
| Antigravity | `.agents/hooks.json` | SessionStart 注入 | PreToolUse 硬拦 | Stop 拦回合结束 |
| pi（`@earendil-works/pi-coding-agent`） | `.pi/extensions/hx/index.ts` | 首个 `before_agent_start` 注入 | `tool_call` 返回 `{block: true}` 硬拦 | 下一轮 `before_agent_start` 注入提醒，不硬拦 |

pi 侧的局限：没有能拦截回合结束的事件，交接只提醒；`codemode` 脚本内部的工具调用是否都经过 `tool_call` 未验证；`session_start` 与 `stop` 都透传子代理标识，`hook.py` 的 `_is_subagent_session_start` 两侧都会据此跳过作者交接，但字段名未在真实载荷上核对过，pi 若换名子代理会重新拿到作者交接；子代理角色没有 `.pi` 载体（宿主应用的 `agentTypes` 来自应用设置，不读 `.agents/agents/`）。

## 审查
- 先让门禁全绿（推荐一次跑完 `python harness/bin/hx.py gate`，或过 pre-push / CI），再调用 reviewer。能用代码查出来的错误不应该留到审查里才发现。
- 调用 reviewer 时给它 spec 路径、验收项和 diff 范围（如 `git diff main...HEAD`），不要给作者自述。reviewer 只做静态审查，不构建、不跑测试。
- **纯文档改动的边界**：不是所有纯文档 PR 都要审查。README、操作手册、勘误、交接或低风险局部 spec 微调只走 `hx check docs` 与 `hx check slop`，不调用 reviewer；不涉及新增跨模块 ADR/SPI/IPC/Schema 契约的纯 UI 需求微调允许在实现 PR 内同批补写 spec，不再另开规划 PR 与文档审查。仅当纯文档新建或修改跨模块公共契约（如 IR / SPI / IPC / 存储 Schema 的 ADR）、安全边界或里程碑首批基础 spec 时，才调用 reviewer 对照 `vision.md`、`overview.md` 与既有结构测试核查契约自洽性与验收约束力。
- 带 `gate_gap` 的 finding：修代码的同时补上对应的机械检查（或登记到 `docs/exec-plans/harness-backlog.md`），并在 PR 描述逐条勾对，复审核验已闭环。
- 跨模型审查（Claude 写的交给 Antigravity 审，反之亦然）是可选手段，适合高风险改动；不再是合并前置条件。
- reviewer 输出遵循 harness/templates/review-schema.json；有 blocker 或 major 就先修再合并。**一旦 reviewer 给出 `approve`（0 blocker / 0 major，仅余 `minor`），禁止再次调用 `reviewer` 为 `minor` 复审**（minor 可记入 `tech-debt.md`，或自修过门禁后直接合入）。

## 子代理委托要写清楚的四件事
1. 目标：要回答的问题或要完成的检查。
2. 输出格式：结论 + `文件:行号`，或指定的 JSON。
3. 边界：只读 / 能跑哪些命令 / 不要碰哪些目录。
4. 已知信息：已经排除了什么，避免重复劳动。

## 成本控制
- 检索用便宜模型（Haiku/flash）；规划和审查保持强模型不降级；`risk: low/medium` 的独立 worktree 并行实现优先用 `implementer`（Claude 侧灰度 Sonnet），禁止在 Claude Code 中通过无参 `general-purpose` 同时扇出多个 Opus 实现者导致 429 限流。
- **批次粒度与共享摘要**：单次 `planner` / `reviewer` 批次不超过 **3 份 spec 或 1 个高风险域**（`hx check docs` 机械拦截超 3 份新增 spec）；多任务规划前先用 `explorer`（便宜模型）提炼公共 SPI 签名与分层边界速查表，作为“已知信息”分别提供给 `planner` 与 `reviewer`，避免两个强模型各自重读全套源码。
- **单会话单任务与 PR 体量**：单个任务目标控制在生产代码 ≤ 800 行、总 diff ≤ 1,500 行；并行 worktree 收尾合入后若继续开启新实现任务，优先新开会话或执行 `/compact`，避免主会话在 400k–500k 高上下文下滚雪球。
- **编排者不替子代理预读**：主会话只传目标、范围与真相源路径，不提前代读子代理自己负责的模板或历史 spec。
- 子代理只返回 1–2k token 的结论，原始输出留在它自己的上下文里。
- 一个改动的审查最多 3 轮（首审 1 轮 + 复审最多 2 轮），第 3 轮仍未通过硬停交给人类决定，不继续烧钱。

## 多会话并行（git worktree）
- **先分批冻结 spec，再扇出开发**：由 `planner` 按域分批（单批 ≤ 3 份 spec 或 ≤ 1 个高风险域）把当前解冻的独立任务 spec 写入并合入 `main`，再为每个任务开独立 worktree 并行实施。
- **目录与现场隔离**：运行 `python harness/bin/hx.py worktree add <分支>` 在主仓库同级 `<repo>-wt/` 下创建独立目录，各自隔离 `.git` 索引、`target/` 与 `.handoffs/`；合并后用 `hx worktree remove <分支>` 清理（支持已删分支/脱钩 worktree 按原分支名或目录 slug 清理）。Windows 若主库运行着 `tauri dev` 导致 `target/` 被锁，统一复用 `$env:CARGO_TARGET_DIR = "$env:TEMP\zach-agent-alt-target"`，避免每个任务各自冷编译。
- **不降级底线**：并行任务必须修改互不相交的源码文件集；派生锁文件（`Cargo.lock`、`bun.lock`）与任务表（`docs/specs/README.md`）顺序合入遇冲突时 rebase 后重算锁文件并运行 `python harness/bin/hx.py sync-specs` 同步状态表，复跑门禁后合入；每个并行 PR 仍各自走完门禁与上方全部审查要求。

## 不要做
- 不要让两个代理同时改同一组文件。
- 不要在同一工作区内把“写代码”拆给多个子代理并行再合并。
- 不要让实现者审自己的代码，哪怕换个 prompt 也不行。
