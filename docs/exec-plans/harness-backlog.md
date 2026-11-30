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
| H-006 | agy 审查有结论，但 hx 解析不了，审查结果丢失。agy 用 `--json-schema` 时要求模型调用 `finish` 工具提交结构化结果，模型却把 JSON 当文本输出。agy 随后 3 次注入 “You did not call any tools ... call the finish tool”，模型 3 次重复同一份 JSON，最终 `response` 是 4 个相同的 JSON 对象首尾相连。`loop.py` 的 `extract_json` 只会把整段、代码块或第一个 `{` 到最后一个 `}` 当成一个 JSON 解析，遇到多个对象就失败，报“审查输出里没有合法 JSON” | 2026-11-30 T-001 第二次审查：原始输出 `harness/state/loop/T-001-review-1796005894.log`（`status: SUCCESS`、`num_turns: 4`，response 24704 字符 = 4 × 6176 字符的相同对象，结论 request_changes）；agy 会话 `1e00c939-6d65-4e3a-b405-89c5089dfc29` 第 106、108、110 步是上述注入，第一次答完（10:46:03）后重复输出到 10:47:53，多耗约 110 秒 | 1）`extract_json` 改用 `json.JSONDecoder.raw_decode` 逐个扫描，取最后一个含 `verdict` 的对象，补 4 个对象相连的自测样例；2）查清模型为何不调用 `finish`。推测（未验证）：一是审查指令写“只输出一个 JSON 对象，不要任何其他文字”，与 agy 的 `finish` 机制冲突；二是 `.agents/agents/reviewer.md` 的 `tools` 白名单里没有 `finish`。改法是 agy 下的指令改成“用 finish 提交”，或白名单补上 `finish` | 待处理 |
| H-007 | 审查包混入了与任务无关的 harness 改动，审查范围被放大。H-004/H-005 的修复（57b2176）提交在 `task/T-001` 分支上，审查包的 diff 基准是 main，于是把 harness 代码也算进了 T-001 的改动 | `harness/state/reviews/T-001-pack.md` 共 84614 字符，其中 diff 77977 字符；`harness/bin/lib/guard.py` 占 29671（35%），`harness/tests/test_harness.py` 占 5977。审查员整份读了 `guard.py`（10:37:01，下一轮思考 53 秒），还读了 `tasks.py`、`loop.py` 和回执；所有后续模型调用都要带着这份上下文，`cache_read_tokens` 达 4775443 | 生成审查包时，受保护路径的 diff 只列文件名、不放正文；或者规定 harness 修复走独立分支，单独向 main 提 PR，任务分支再合并 main，不在任务分支上提交 | 待处理 |
| H-008 | 跨模型审查没有轮次和耗时记录，一次审查 17 分钟，事后只能翻 agy 的会话库才知道时间花在哪 | T-001 第二次审查 1003 秒：44 次模型调用，约 60 次工具调用，单轮模型响应 5–20 秒、最长 71 秒；工具本身多在 1 秒内，最慢的是 `bun run build`（17 秒）和 `cargo test`（约 9 秒）。查 tauri 2.13.0 源码约 2.5 分钟（查出 major：双击拖动区域缺权限），查 tauri-utils 配置约 2 分钟（只得出一个 minor） | 先记录不限制：`hx review run` 把 `duration_seconds`、`num_turns`、`usage` 写进审查记录和 events.log；等数据攒够再决定要不要在审查指令里给优先级和预算。直接限制轮次可能漏掉像这次一样要读依赖源码才能发现的缺陷 | 观察 |
| H-009 | H-005 修复后命令守卫仍有一种误报：`python - <<'EOF'` 脚本只读 `harness/state/loop/*.log`，写入目标是 `os.path.join(os.environ["TEMP"], ...)` 这样的运行时路径，也被判为改动受保护路径 | 2026-11-30 排查 T-001 审查输出时被拦一次；改成 stdout 重定向到 `$TEMP` 后放行 | 写入目标无法静态求值时，不要因为脚本别处出现了受保护路径就拦截；只有写入参数里直接出现受保护路径才拦 | 待处理 |
