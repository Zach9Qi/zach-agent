---
status: active
updated: 2026-12-10
---

# harness 改进清单

代理对 harness（钩子守卫、机械检查、git 钩子、CI、模板、子代理 prompt）的改进建议写在这里。里程碑中途只修阻塞性 bug，其余改进记入本表，里程碑结束时统一处理并单独开 PR。

每条写清：现象（附 PR、CI 运行或命令输出里的证据）、建议的机械化方案，以及**替换/删除什么**（写不出来默认只记录不实施）。同一问题出现两次以上才值得改 harness。

已修复条目归档于 [completed/harness-changelog.md](completed/harness-changelog.md)（下一可用编号：`H-057`）。

| 编号 | 现象 | 证据 | 建议 | 替换/删除 | 状态 |
|---|---|---|---|---|---|
| H-039 | 前端交互 hook 的关键分支删掉一行后所有用例仍通过，门禁无从发现（`use-stick-to-bottom.ts` 的 `lastTop = top` 与暂停期防误闪 `return;`；T-050 拆分后的 `src/app/hooks/` 跨 hook 桥接与异步失败分支） | 2026-12-06 T-042 审查 R1 `gate_gap`（作者对 5 处关键行手工删行复核均失败）；2026-12-06 T-043 审查 R1 `gate_gap`（新用例漏调 `clampScrollTop` 致 `handleResize` 暂停期 `return;` 变异逃逸，同类第 2 次出现）；2026-12-07 T-050 审查 R1 `gate_gap`（`src/app/hooks/` 跨 hook 桥接与异步失败分支变异逃逸） | 2026-12-06 已先落地三项低成本防线：`use-stick-to-bottom.test.tsx` 默认启用持久化 `clampScrollTop`、`reviewer.md` 必查清单单列 `src/lib/ui/` 交互 hook 删行推演、`e2e/layout-invariants.ts` 公共几何不变量断言；余留项：M1 收尾评估对 `src/lib/ui/` 与 `src/app/hooks/` 接入定向变异测试（如 Stryker） | 里程碑结束评估是否补定向变异测试 | todo |
| H-047 | 新增 Rust 集成测试单函数超过 200 行（串行堆叠多场景的“多幕剧”）时，`hx check tests` 不会提醒按场景拆分为聚焦小测试 | 2026-12-09 T-068 审查 R1 两条 minor `gate_gap`（`providers_and_policy.rs:5676` 364 行、`approval_workspace.rs:1828` 340 行） | 里程碑收尾评估在 `harness/bin/lib/checks.py` 的 `tests` 检查中对新增超 200 行测试函数发出软提醒（与 `testing-strategy.md` 第四节对齐） | 无（首次出现，先只记录） | todo |
| H-050 | `harness/policy.json` 的 `tests.globs` 仅匹配 `tests/*` 与 `src-tauri/tests/*`，未覆盖 `crates/*/tests/*`、`crates/*/src/tests/*` 与 `*/tests.rs`，导致迁入 `crates/agent-runtime` 等 crate 的测试文件脱离 `hx check tests` 删改与断言净减保护 | 2026-12-10 T-075 审查 R1 minor `gate_gap`（`harness/policy.json:52` 与 `harness/bin/lib/core.py:56-65`） | 里程碑收尾在 `harness/policy.json` 的 `tests.globs` 增加 `crates/*/tests/*`、`crates/*/src/tests/*`、`*/tests.rs`，并在 `harness/tests/test_checks.py` 补全 `crates/*/tests/` 删文件拦截回归测试 | 替换当前仅覆盖 `src-tauri/tests/*` 的窄范围规则 | todo |
| H-051 | `harness/test-waivers.json` 删文件豁免目前仅校验理由长度 ≥ 10 字符，未核验是否列齐被删测试文件中的全部测试函数名 | 2026-12-10 T-075 审查 R1 minor `gate_gap`（`harness/bin/lib/checks.py:274-278`） | 里程碑收尾在 `checks.py` 的 `check_tests` 中提取被删测试文件（`git show BASE:path`）的测试函数名并校验豁免理由覆盖，降低人工核对成本 | 替换人工逐条比对 | todo |
| H-052 | `hx check tests` 仅按单文件比对 `assert` 增减，在“单个巨型测试文件拆分为薄入口 + 同名子目录/兄弟拆分文件”场景下无法按模块聚合净增减，既会产生误报噪声，也可能掩盖拆出子文件里遗漏的个别断言 | 2026-12-10 T-078（PR #156）审查 R1 `gate_gap`（`providers_and_policy.rs` 拆分为 11 个子文件时，`model_refresh.rs` 遗漏 8 条断言由人工审查检出，单文件检查无法识别跨文件搬迁与漏搬） | 里程碑收尾评估在 `checks.py` 的 `check_tests` 增加同测试模块/同目录聚合断言净减统计，并对净减少发出更聚焦的模块级提示 | 替换单文件孤立比对产生的假阳性提醒 | todo |
| H-053 | `hx check docs` 仅检查文档 frontmatter 含 `status` 键，未校验其取值属于规范集合（`draft/active/accepted/done/deprecated`）及 `docs/exec-plans/completed/` 归档文件必须为 `done` | 2026-12-10 T-081 审查 R1 minor `gate_gap`（`docs/exec-plans/completed/arch-and-harness-remediation.md:2` 曾写入非规范 `status: completed` 未被 `check_docs` 拦截） | 里程碑收尾在 `harness/bin/lib/checks.py` 的 `check_docs` 中增加 frontmatter `status` 允许值校验与 `completed/` 目录 `done` 联动校验 | 替换人工核对 frontmatter 状态值 | todo |
| H-054 | 在 `.claude/worktrees/` 建立并行 `git worktree` 时，主仓库运行 `bun run lint`、`hx gate`（涉及 `frontend` 域）及 `pre-commit` 会因 `typescript-eslint` 同时发现主仓库与子 worktree 两份 `tsconfig.json` 而报 `No tsconfigRootDir was set, and multiple candidate TSConfigRootDirs are present`，阻塞主仓库门禁与提交 | 2026-12-10 T-082（PR #162）与 PR #161 并行使用 `.claude/worktrees/provider-context-overflow` 期间，`hx gate` 的 `fe-lint` 报 454 项 `Parsing error`，移除子 worktree 后恢复全绿 | 里程碑收尾在 `eslint.config.js` 顶层 `ignores` 增加 `.claude` 并为 TS 解析器显式设置 `parserOptions: { tsconfigRootDir: import.meta.dirname }` | 消除并行 worktree 期间必须先清理 worktree 才能过本地 `fe-lint` 与 `pre-commit` 的阻塞 | todo |
| H-055 | 私有子模块（如 `mod registry;`）中的 `pub struct` 作为外部公开方法的返回类型时，若未在父模块与 crate 根重导出，Clippy 默认配置不报错但 crate 外部无法命名该类型 | 2026-12-10 T-084 前置底座 PR（`feat/compaction-config-and-slot`）审查 R1 major `gate_gap`（`crates/agent-runtime/src/runtime/registry.rs:56` `CompactSlotGuard` 未在 `runtime/mod.rs` 与 `lib.rs` 重导出） | 里程碑收尾评估在根 `Cargo.toml` `[workspace.lints.rust]` 启用 `unnameable_types` 告警，或在 `hx check arch` 检查私有子模块 `pub` 导出项须在父模块重导出 | 替换人工审查排查私有子模块公有类型漏重导出 | todo |
| H-056 | 前端输入框 `onKeyDown` 监听 `event.key === "Enter"` 触发提交时偶发遗漏 `!event.nativeEvent.isComposing` 守卫，导致中文 IME 合成态按回车误提交 | 2026-12-10 T-085 审查 R1 major `gate_gap`（`src/features/chat/compaction/ContextStatusPopover.tsx:265` 漏检 `!event.nativeEvent.isComposing`） | 里程碑收尾评估在前端 ESLint 规则或公共 Enter 提交辅助中统一约束非阻止类 `Enter` 提交必须校验 `!isComposing` | 无（首次出现，先只记录） | todo |
