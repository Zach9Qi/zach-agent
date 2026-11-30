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
| H-008 | 跨模型审查缺少轮次、耗时与 token 记录，且 `run_cli` 全程静默缓冲直到退出（11–17 分钟无进度反馈），事后无法量化评估调参效果 | T-001 两次有效审查均耗时偏长：首审（`T-001-review-1796005894.log`）1003.7 秒、4 轮、thinking 19,875、cache_read 4,775,443（含 `bun run build` 17 秒、`cargo test` 9 秒、查 tauri 2.13.0 源码 2.5 分钟、查 tauri-utils 2 分钟）；复审（`T-001-review-1796016130.log`）659.2 秒、1 轮、thinking 19,684、cache_read 3,657,559；`harness/bin/lib/loop.py:56` 使用 `subprocess.run(..., capture_output=True)` 无过程输出 | 先落可观测与心跳、暂不硬限首审轮次：`hx review run` 提取 `duration_seconds`、`num_turns`、`usage` 写入审查记录与 `events.log`（供 `hx stats` 聚合），`run_cli` 定时打印耗时心跳；攒够 3–5 个任务实测数据后再决定是否按风险分层调 `--effort` 或模型档位（避免过早限轮次漏掉依赖源码级缺陷） | 待实施 |
| H-011 | `hx task done T-001` 内部 `commit_state` 自动提交时，pre-commit 钩子的 `verify --fast` 失败 2 项，其中一项抛 `FileNotFoundError: <仓库根>/docs/specs/T-001.md`（真实仓库的 spec 是 `T-001-scaffold.md`）；任务状态与 spec 已改为 done，但只暂存未提交 | 2026-11-30 13:33 出现 1 次。随后单独运行 `hx githook pre-commit` 与手动 `git commit` 同样三个文件均通过（065f8dc），未复现。`harness/tests/test_harness.py:487`、`:547` 的临时仓库夹具正是用 `docs/specs/T-001.md`，疑似自测在钩子环境（hx 进程内再起 git 钩子）下把路径解析到了真实仓库根 | 先补证据：`commit_state` 提交失败时把钩子完整输出写进 events.log 和收件箱，而不是只留暂存区；自测夹具统一 patch `core.ROOT`，并在子进程中清掉 `GIT_DIR`/`GIT_INDEX_FILE` 等钩子注入的环境变量。再出现一次再实施 | 观察 |
| H-012 | 复审仍做 `main..HEAD` 全量审查且不带上一轮结论，审查包还混入非业务记账文档，导致复审耗时仍达 11 分钟且易对未改动旧代码挑出新问题拉长轮次 | T-001 复审（2026-11-30 13:33，`T-001-review-1796016130.log`）：修复提交 `7244ad5` 仅 12 文件 +101/-9 行，但 `harness/bin/lib/loop.py:106-160` 生成的 `T-001-pack.md` 仍为 61 文件 60,430 字符（其中 `docs/exec-plans/completed/harness-changelog.md` 占 6,051 字符、`harness-backlog.md` 占 1,708 字符未排除）；复审耗时 659.2 秒、cache_read 3,657,559，并对第 1 轮未改动的 `src/services/window.ts` 新报 1 条 minor（若判 major 将踢进第 3 轮） | 1）首审保持全量不变；`loop.build_pack` 检测到 `last_review.verdict == "request_changes"` 且存在上轮 `head` 时切为复审增量包：置顶上轮 findings 与 `prev_head..HEAD` 增量 diff，并附全分支改动文件清单供按需读上下文；`review-prompt.md` 明示复审以核验修复与回归为主，除明确 blocker（数据丢失/安全/验收失败）外不对未改动代码重做地毯式挑刺；2）`build_pack` 排除 `docs/exec-plans/harness-backlog.md` 与 `docs/exec-plans/completed/harness-changelog.md` 正文 diff（仅列文件名）；3）补自测防回退 | 待实施 |
| H-013 | 审查员重复执行回执已覆盖的整套构建/测试，作者缺提交前自检，`claude.review` 配置缺少 `--agent`/`--json-schema`，`hx task done` 也重跑了 `full` 回执已覆盖的验收门禁 | T-001 两次有效审查均在 `latest.json` 已证明 `HEAD` 一致且 11 项通过的情况下复跑 lint/typecheck/test/build（首审 `bun run build` 17 秒、`cargo test` 9 秒）；`harness/policy.json:96` 的 `claude.review` 缺 `--agent reviewer` 与 `--json-schema`（`claude --help` 已支持）；`.claude/skills/hx-implement/SKILL.md:35-40` 无与 `reviewer.md` 对齐的提交前自检；`harness/bin/lib/tasks.py:265` 在校验 `full` 回执后仍重复执行相同门禁命令 | 1）`harness/agents/reviewer.md` 明确：验证回执为 `full` 通过且 `head` 一致时信任回执，不重跑整套 build/test/clippy/lint，但保留秒级只读诊断命令（如 `eslint --print-config`、`tsc --listFilesOnly`）与带具体疑点查依赖源码的能力；2）`hx-implement/SKILL.md` 第 5 步补 5 条与 `reviewer.md` 对齐的提交前自检；3）`policy.json` 的 `claude.review` 补齐 `--agent reviewer` 与 `--json-schema harness/templates/review-schema.json` 并加策略单测；4）`tasks.done` 若验收命令完全等价于当前 `HEAD` 已通过的 `full` 门禁则跳过重复执行，自定义验收命令照跑 | 待实施 |
