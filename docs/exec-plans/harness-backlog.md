---
status: active
updated: 2026-12-09
---

# harness 改进清单

代理对 harness（钩子守卫、机械检查、git 钩子、CI、模板、子代理 prompt）的改进建议写在这里。里程碑中途只修阻塞性 bug，其余改进记入本表，里程碑结束时统一处理并单独开 PR。

每条写清：现象（附 PR、CI 运行或命令输出里的证据）、建议的机械化方案，以及**替换/删除什么**（写不出来默认只记录不实施）。同一问题出现两次以上才值得改 harness。

已修复条目归档于 [completed/harness-changelog.md](completed/harness-changelog.md)（下一可用编号：`H-049`）。

| 编号 | 现象 | 证据 | 建议 | 替换/删除 | 状态 |
|---|---|---|---|---|---|
| H-036 | `harness/eslint/design-guard.js` 按独立 token 校验，无法阻止在 `bg-surface-sidebar` 子树内误用 `bg-danger-soft`（T-018 审查遗留 `gate_gap`） | 2026-12-02 PR #37 / T-018 审查 `efcd505e` R1 `gate_gap`；现 `design-guard.js` 尚未覆盖该组合 | 在 `design-guard.js` 或前端设计结构测试中补充侧栏子树内 `bg-danger-soft` 组合禁用检查并配正反用例 | 待定（里程碑结束时复核） | todo |
| H-037 | `test-waivers.json` 按文件整体豁免，理由里没逐条列出被删的测试函数，审查时难以核对每个被删用例是否真对应已删除的行为 | 2026-12-05 harness 轻量化 PR 1 审查 R1 `gate_gap`：被删的两条“删除文件 + 过期交接”用例约束的行为仍在，豁免理由未覆盖，靠审查发现 | 豁免理由要求列出被删测试函数名，或由 reviewer 必查清单覆盖 | 无（按“新增必须替换”原则先只记录，里程碑结束统一评估） | todo |
| H-039 | 前端交互 hook 的关键分支删掉一行后所有用例仍通过，门禁无从发现（`use-stick-to-bottom.ts` 的 `lastTop = top` 与暂停期防误闪 `return;`；T-050 拆分后的 `src/app/hooks/` 跨 hook 桥接与异步失败分支） | 2026-12-06 T-042 审查 R1 `gate_gap`（作者对 5 处关键行手工删行复核均失败）；2026-12-06 T-043 审查 R1 `gate_gap`（新用例漏调 `clampScrollTop` 致 `handleResize` 暂停期 `return;` 变异逃逸，同类第 2 次出现）；2026-12-07 T-050 审查 R1 `gate_gap`（`src/app/hooks/` 跨 hook 桥接与异步失败分支变异逃逸） | 2026-12-06 已先落地三项低成本防线：`use-stick-to-bottom.test.tsx` 默认启用持久化 `clampScrollTop`、`reviewer.md` 必查清单单列 `src/lib/ui/` 交互 hook 删行推演、`e2e/layout-invariants.ts` 公共几何不变量断言；余留项：M1 收尾评估对 `src/lib/ui/` 与 `src/app/hooks/` 接入定向变异测试（如 Stryker） | 里程碑结束评估是否补定向变异测试 | todo |
| H-040 | `design-guard` 只扫 TSX 里的 class token 形态渐变，`src/**/*.css`（含新增 `@utility`）里的 `gradient(` 无人看管，“全站唯一渐变”只能靠结构测试守 | 2026-12-06 T-044 审查 R1 M2：`composer-fade` 落地后，任何人往 `styles.css` 再写一条渐变，`hx gate` 不响 | design-guard 增加 CSS 规则：`src/**/*.css` 中除 `@utility <name>` 块内的单条 `linear-gradient` 外禁止 `gradient(`，配正反用例 | 无（`src/test/design-tokens.test.ts` 的 T-044 结构测试已先兜住当前唯一渐变，待机械化后把该断言收敛到规则上） | todo |
| H-042 | 任务分支合并前 spec frontmatter 仍为 `doing`、spec 正文引用尚未登记的任务号，门禁均不报 | 2026-12-07 T-054 审查 R1 两条 minor `gate_gap`（作者合并前手工修正） | `hx check docs` 增加两项：`task/T-xxx-*` 分支在 PR 场景校验对应 spec `status: done`；spec 正文的 `T-\d{3}` 引用须在 `docs/specs/README.md` 或 `archive-M*.md` 任务表中存在 | 无（首次出现，按“同一问题出现两次以上才改 harness”先只记录） | todo |
| H-043 | 带 `data-tauri-drag-region` 的非交互容器内，子元素漏挂该属性时按住子元素无法拖动窗口，单测与门禁均不报 | 2026-12-07 T-055 审查 R1 minor `gate_gap`（`SessionCacheIndicator` 百分比子 span 漏挂，作者修复并补断言） | 结构测试或 `design-guard` 规则：挂 `data-tauri-drag-region` 的非交互元素，其非交互后代也须挂载 | 无（首次出现，先只记录） | todo |
| H-044 | 跨凭据存储与配置写锁的异步读写交织缺少自动化检查，无锁复检容易在“先写钥匙串、后落盘更新内存”的窗口期漏过跨源密钥泄露 TOCTOU 竞态 | 2026-12-07 T-059 审查 R1 blocker `gate_gap`（`refresh_provider_models` 读钥匙串后无锁复检与 `save_provider_profile` 先 `set_secret` 再落盘更新内存叠加） | 在 `harness/agents/reviewer.md` 与 `docs/quality/review-rubric.md` 必查清单补充“跨多存储（凭据+配置）异步交织顺序与写锁屏障”审查项，并在里程碑收尾评估是否补并发门控测试模板 | 无（首次出现，先只记录，里程碑结束统一评估） | todo |
| H-045 | 前端 UI 重设计后，被替换控件遗留的导出常量/辅助函数若仅剩单测引用或零生产引用，当前 ESLint 与 `hx gate` 不会拦截 | 2026-12-08 T-063 审查 R1 minor `gate_gap`（`provider-profile-draft.ts` 遗留死导出 `INCLUDE_USAGE_OPTIONS` 与 `formatProfileSummary`） | 里程碑收尾评估在 ESLint 或 `hx` 静态检查中为 `src/features/` 增补未在生产源码引用的死导出检查（如 `knip` 或定向脚本） | 无（首次出现，先只记录，里程碑结束统一评估） | todo |
| H-047 | 新增 Rust 集成测试单函数超过 200 行（串行堆叠多场景的“多幕剧”）时，`hx check tests` 不会提醒按场景拆分为聚焦小测试 | 2026-12-09 T-068 审查 R1 两条 minor `gate_gap`（`providers_and_policy.rs:5676` 364 行、`approval_workspace.rs:1828` 340 行） | 里程碑收尾评估在 `harness/bin/lib/checks.py` 的 `tests` 检查中对新增超 200 行测试函数发出软提醒（与 `testing-strategy.md` 第四节对齐） | 无（首次出现，先只记录，里程碑结束统一评估） | todo |
| H-048 | `high` 风险立项 spec 声明修改 `AgentEvent` 或 `Storage` trait 时，容易遗漏下游全仓穷举匹配或测试实现 crate（如 `crates/approval-policy`），门禁 `docs` 检查不提醒 | 2026-12-09 T-070～T-072 立项文档审查 R1 major `gate_gap`（T-070 修改 `AgentEvent` 遗漏 `crates/approval-policy/tests/runtime_integration.rs:293-310` 穷举 match 与序列断言） | 里程碑收尾评估在 `harness/bin/lib/checks.py` 的 `docs` 检查中增加启发式提醒：当 `high` 风险 spec 正文涉及修改 `AgentEvent` 或 `Storage` 时提示核对全仓穷举匹配与 trait 实现 crate | 无（首次出现，先只记录，里程碑结束统一评估） | todo |
