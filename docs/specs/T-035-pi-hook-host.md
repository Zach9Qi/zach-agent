---
status: done
updated: 2026-12-05
task: T-035
---

# T-035 pi 宿主接入 harness 钩子与门禁

## 目标
在 pi（`@earendil-works/pi-coding-agent`）里跑本仓库的会话时，命令与密钥读取的守卫、会话交接简报、交接到期提醒同样生效，`.pi/` 下的文件改走 harness 门禁。

## 范围
- **做**：
  - `harness/hooks/hook.py` 增加 `--cli pi`：适配 pi 扩展的事件载荷与回调返回值，规则仍复用 `harness/bin/lib/guard.py`、`handoff.py`，不复制判定逻辑。
  - 新增工作区扩展 `.pi/extensions/hx/index.ts`：把 pi 的 `tool_call`、`session_start`、`before_agent_start` 转成对 `hook.py` 的调用。
  - `harness/bin/ci_scope.py` 的 `HARNESS_PREFIXES` 加 `.pi/`；`docs/runbooks/multi-agent.md` 与 `AGENTS.md` 说明 pi 是第三个宿主。
  - `harness/tests/` 补 pi 侧单测与两侧行为对齐断言。
- **不做**：
  - 不做 6 个子代理角色到 pi 的映射：宿主应用的 `agentTypes` 来自应用设置（`BUILTIN_AGENT_TYPES` + `settings.agentTypes`），只从 `.agents/skills` 读 skills，不读 `.agents/agents/*.md`（那是 Antigravity 专用格式）。要落地得先定载体，另开任务。
  - 不改 `.claude/settings.json`、`.agents/hooks.json` 的既有规则，不新增豁免。

## 行为规格
- 给定 `--cli pi --event pre_tool` 与载荷 `{"cwd": …, "toolName": "bash", "input": {"command": "cat .env"}}`，当命令命中 `policy.json` 的命令规则，那么 stdout 输出 `{"block": true, "reason": …}`（pi 的 `tool_call` 回调据此生成错误工具结果并阻断执行），退出码 0。
- 给定只读命令（如 `git status`）或不含命令/读取路径的工具（如 `write`、`edit`），当调用 pre_tool，那么输出 `{}`，即不干预。
- 给定 `read` 指向 `.env`、`grep` 的 `glob` 能覆盖 `*.pem`，当调用 pre_tool，那么同样 `{"block": true, …}`；`grep` 的 `glob` 为 `*.rs` 时放行。
- 给定 `--cli pi --event session_start` 主会话载荷，当调用时，那么输出 `{"brief": …}`（由扩展在首个 `before_agent_start` 以 custom message 注入一次）；载荷带 `isSubagent: true` 时输出 `{}`。
- 给定 `--cli pi --event stop`，当本轮有改动且交接缺失/早于改动，那么输出 `{"reminder": …}`；本轮无改动或交接新鲜时输出 `{}`。pi 没有拦截回合结束的事件，扩展在下一轮 `before_agent_start` 用上一轮的 `turnStartedAt` 结算，并把提醒作为 custom message 注入一次。
- 给定载荷带 `cwd` 指向同仓库的 linked worktree，当调用任一事件，那么 `core.ROOT` 切到该 worktree，简报与交接检查都不读主检出状态。
- 给定 `hook.py` 自身抛异常，那么 pi 侧 pre_tool 放行并在 stderr 打印堆栈（与 Claude 侧一致：钩子崩溃不能锁死代理）。
- 给定变更文件 `.pi/extensions/hx/index.ts`，当 `ci_scope.classify_paths` 分类时，那么 `frontend=True` 且 `harness=True`：扩展是 TypeScript，必须跑到 `bun run lint` / `bun run typecheck` / `bun run test`。
- 给定仓库里任意 `*.ts` / `*.tsx`，当扫描三个 tsconfig 的 `include` 时，那么每个文件都至少被一个覆盖（否则它没有任何静态检查）。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | pi 侧 pre_tool 的命令拦截、读取路径与 grep glob 拦截、放行与未知工具用例通过；`pytest` 风格断言 pi 与 claude/agy 的判定结果一致 | `python -m unittest harness.tests.test_pi_host -q` |
| A2 | session_start 简报与子代理豁免、stop 提醒的到期/新鲜两种结果、worktree cwd 绑定用例通过 | `python -m unittest harness.tests.test_pi_host -q` |
| A3 | `.pi/extensions/hx/index.ts` 存在，注册 `tool_call`、`session_start`、`before_agent_start`，并以 `--cli pi` 调 `hook.py`；行为由 `index.test.ts` 覆盖；`.pi/` 变更同时触发前端域与 harness 域；所有 `*.ts` 都有 tsconfig 覆盖 | `python -m unittest harness.tests.test_pi_host harness.tests.test_ci_scope -q && bunx vitest run .pi` |
| A4 | 全量门禁通过 | `python harness/bin/hx.py gate` |

## 设计要点
- pi 扩展事件来自 `dist/core/extensions/runner.js`：`tool_call`（执行前，返回 `{block: true}` 阻断）、`session_start`、`before_agent_start`（返回 `{message}` 可注入上下文）、`tool_result`、`message_end`、`input`、`context`、`user_bash`、`resources_discover`。`tool_call` 的 `{block, reason}` 由 `prepareToolCall` 转成 `createErrorToolResult`，模型能看到原因。本任务不用 `message_end`：它在步骤间也会触发，逐条结算等于每步起一次 Python 进程，而 `before_agent_start` 结算上一轮只需每轮一次，且看得到上一轮的最终状态。
- 扩展发现路径（`dist/core/extensions/loader.js`）：`<cwd>/.pi/extensions/*.ts|*.js`、`<cwd>/.pi/extensions/*/index.ts`、`$PI_CODING_AGENT_DIR/extensions/`。本任务只用工作区路径，全局目录留给个人配置。
- pi 的工具名与入参：`bash`/`powershell` 取 `command`，`read`/`ls`/`find`/`grep` 取 `path`，`grep` 另有 `glob`。`edit`/`write` 不设守卫，与 Claude 侧“受保护路径交给 PR 审查”的取舍一致。
- 工具名按宿主分开登记（`hook.py` 的 `HOST_TOOLS`）：pi 的 `ls`/`find` 也检查 `path`，比 Claude 的 `LS`/`Glob` 更严，这是有意的（pi 的这两个工具直接接受指向目录或文件的 `path`）。
- 扩展的解释器按 `PYTHON` → `python` → `python3` 探测并缓存；钩子调用失败、输出不可解析、找不到解释器都在 stderr 告警一次后放行，避免"守卫静默消失"。
- 局限（写进 runbook）：`codemode` 里的脚本调用、子代理内部调用是否都经过 `tool_call` 未验证；pi 也没有能拦截回合结束的事件，交接只做提醒不做硬拦；`isSubagent` 豁免依赖 pi 的会话载荷带子代理标识（扩展原样透传 `isSubagent` / `subagent` / `agentType` / `parentConversationId` / `parentSessionId`，字段名未在真实载荷上核对过）；`grep` 只传目录 `path` 且无 `glob` 时，密钥文件名匹配不到，仍可能搜到 `.env` 内容（Claude 侧同口径）。

## 待澄清
无。
