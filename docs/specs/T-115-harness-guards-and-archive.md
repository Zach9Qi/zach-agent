---
status: done
updated: 2026-12-12
task: T-115
---

# T-115 Harness 门禁补洞、Python 自测提速与里程碑归档

> 归属执行计划：[test-governance-and-perf.md](../exec-plans/completed/test-governance-and-perf.md)（Session 6）。

## 目标
封堵 `guard.py` 子 shell 引号绕过与 `merge-lock`/`command_rules` 盲区、修复 `test_integrity.py` 跨行跳过测试漏检与多级嵌套 Rust 测试路径识别/聚合盲区、收紧 `ci_scope.py` 跨域路径映射，将 `harness/tests` Python 自测在 Windows 下压降至 `<= 10s`，并清理历史测试豁免与归档 M2 核心阶段规格与执行计划。

## 范围
- 做：
  1. **清理过期测试豁免**：清空 `harness/test-waivers.json` 中 9 条历史已删除豁免记录（置为 `{}`），使 `hx check tests` 零错误零提醒。
  2. **里程碑文档与计划归档**：
     - 将 `docs/specs/README.md` 中已全部 `done` 的 `T-093`～`T-114`（共 22 项）归档至 [archive-M2-core.md](archive-M2-core.md)（不移动原 `T-xxx-*.md` 文件），活跃表保留 `T-115` 并推进下一可用编号。
     - 将 `approval-redesign.md` 与 `architecture-layering-and-codegen.md` 移入 `docs/exec-plans/completed/`（frontmatter `status: done`，补齐最终进展），更新 `docs/exec-plans/README.md` 及指向两份计划的相对链接（`ADR-0029`、`T-108`）。
     - 更新 `docs/exec-plans/active/test-governance-and-perf.md` Session 6 行关联至 `T-115` 并标为 `done`（不动 Session 4 / Session 5）。
     - 修正 `docs/architecture/adr/0006-ui-design-system-and-harness.md` 第 21、52 行过时的 `src/lib/ui/{provider-icon,terminal-shell-icon}.tsx` 路径为 `src/shared/{provider-icon,terminal-shell-icon}.tsx`。
  3. **Harness 门禁补洞（纯收紧，不放宽任何现有守卫）**：
     - `harness/bin/lib/guard.py` 与 `harness/policy.json`：按词法拆解命令语句并递归提取顶层子 shell/eval 负载（`sh`/`bash`/`zsh`/`dash`/`ash`/`ksh`/`fish -c`、`pwsh`/`powershell -c/-Command`、`cmd /c /k`、`eval`/`iex`/`Invoke-Expression`），对原命令与展开负载统一执行 `command_rules`、`no_verify_violation` 与 `merge_lock_violation`；同时补齐 `git config`/`git -c` 引号包裹 `core.hooksPath`、`no_verify_violation` 行续行、`merge_lock_violation` 注释/引号伪造 `--match-head-commit` 以及 `command_rules` 的 `git -C`/`git.exe` 与 `rm-root` 紧跟分隔符盲区，并保持提交信息与 `echo` 文案零误报。
     - `harness/bin/lib/test_integrity.py` 与 `harness/policy.json`：按语言剥离注释与字符串字面量后支持跨行扫描 `banned_pattern`（拦截 `it.\n  skip(`、`test\n  .only(`、`describe\n  .skip(`、`test.describe.skip(`、`#[ignore = "..."]`、`#[\n ignore\n]`、`@unittest\n  .skip` 等），避免注释/字符串及 Rust `it.skip(1)` 等合法代码误报；扩展 `tests.globs` 显式覆盖 `crates/*/src/*/tests/*`、`src-tauri/src/tests/*`、`src-tauri/src/*/tests/*`，修正 `_RS_SRC_TESTS_RE` 与 `_RS_TEST_MOD_RE` 对多级嵌套 `src/**/tests/*.rs` 与 `tests/**/*.rs` 的同模块聚合。
     - `harness/bin/ci_scope.py` 与 `harness/tests/test_ci_scope.py`：补齐跨域直读路径（`harness/arch-baseline.json` 触发 `frontend+harness`、`docs/design/{tokens,anti-patterns,README}.md` 触发 `frontend`、`src/styles.css` 因 `src-tauri/tests/config_contract.rs` 读取 `--surface-sidebar` 触发 `frontend+e2e+rust`）并增加跨域引用结构守卫单测。
  4. **Harness Python 自测提速（目标 `<= 10s`）**：
     - 优化 `core.py`（纯 Python 只读 `.git/HEAD` 与 refs 快路径、`base_ref()` 短路、轻量 `changed_paths()`）、`handoff.py`（`main` 分支免跑 `base_ref()`/`head()`、单次 `git log` 复用 `%ct`、`stop_check()` 去重 `current_branch()`）、`arch.py` + `css_guard.py`（`check_arch` 懒加载变更路径、复用 `all_files`、正则化 `_strip_rust_code` 提速并压降至 ≤ 500 行）。
     - 在 `harness/tests/git_env.py` 提供共享空模板仓库复制夹具，减少各单测重复 `git init`/`git config` 子进程开销；在读隔离的子进程冒烟用例中使用线程池并发执行只读子进程，保持 100% 隔离与零断言删减。
- 不做：
  - 不触碰 `src/**`、`e2e/**`、`harness/eslint/design-guard-jsx.js`、`harness/agents/roles.json`、`.claude/settings.json`、`.agents/hooks.json`、`.pi/extensions/hx/index.ts`。
  - 不放宽 `harness/policy.json` 任何既有规则，不新增 `harness/test-waivers.json` 条目。
  - 不改动 Session 4 / Session 5 计划行。

## 行为规格
1. **子 shell 与命令守卫**：
   - 给定 `bash -c "git commit -n"`、`sh -c 'git config core.hooksPath /tmp'`、`pwsh -c "git commit -n"`、`powershell -NoProfile -Command "git commit -n"`、`cmd /c "git commit -n"`、`bash -c 'sh -c "git commit -n"'`、`bash -c "rm -rf /"`、`bash -c "gh pr merge 12 --squash" -- --match-head-commit <40位SHA>`、`gh pr merge 12 --squash # --match-head-commit <40位SHA>` 或 `gh pr merge 12 --squash --body "--match-head-commit <40位SHA>"`，当调用 `guard.evaluate` 时，那么必须返回 `deny`。
   - 给定 `git commit -m "fix commit -n"`、`git commit -m 'fix: block bash -c "git commit -n"'`、`bash -c "git commit -m 'fix commit -n'"`、`bash -c "echo 'git commit -n'"`、`python -c "print('core.hooksPath ===')"` 或 `bash -c "gh pr merge 12 --squash --match-head-commit <40位SHA>"`，当调用 `guard.evaluate` 时，那么必须返回 `allow`。
2. **测试完整性与多级 Rust 测试路径**：
   - 给定新增跨行跳过/独占测试（`it.\n  skip(`、`test\n  .only(`、`describe\n  .skip(`、`#[ignore = "slow"]`、`#[\n  ignore\n]`、`@unittest\n  .skipIf(...)`），当调用 `checks.test_issues` 或 `checks.check_tests` 时，那么必须返回硬错误拦截。
   - 给定注释或字符串中出现 `it.skip(` / `#[ignore]` / `@unittest.skip`，或 Rust 源码中出现 `it.skip(1)` 迭代器调用，当调用 `checks.test_issues` 时，那么不得误报。
   - 给定 `crates/agent-runtime/src/runtime/tests/approval_and_locks.rs`、`crates/demo/src/a/b/tests/c.rs`、`src-tauri/src/tests/foo.rs`、`src-tauri/src/commands/tests/bar.rs` 删除或断言净减，当调用 `checks.test_issues` / `checks.check_tests` 时，那么删除必须报错拦截，且 `.../src/**/tests.rs` 与 `.../src/**/tests/*.rs` 拆分搬迁须归入同一模块组聚合计算断言净变化。
3. **`ci_scope` 跨域补全**：
   - 给定变更 `harness/arch-baseline.json`、`docs/design/{tokens,anti-patterns,README}.md` 或 `src/styles.css`，当调用 `ci_scope.classify_paths` 时，那么必须分别包含 `frontend+harness`、`frontend`、`frontend+e2e+rust`。
4. **Python 自测提速与里程碑归档**：
   - 给定 Windows 工作区执行 `python -m unittest discover -s harness/tests -q`，总耗时必须 `<= 10s` 且全部用例通过。
   - 给定执行 `hx check docs`、`hx check tests`、`hx check arch`、`hx check slop`，全部返回退出码 `0` 且零错误零提醒。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `harness/tests` 全部自测通过且 Windows 耗时 `<= 10s` | `Measure-Command { python -m unittest discover -s harness/tests -q }` |
| A2 | 文档、测试完整性、体量架构、AI 腔检查全绿且零提醒 | `python harness/bin/hx.py check docs`、`check tests`、`check arch`、`check slop` |
| A3 | 完整本地门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点
- `harness/bin/lib/shell_lex.py` 提供单遍无回溯词法器与宿主引号解包器，仅在命令位（语句首词及 `env`/环境变量赋值/`&` 之后）识别子 shell/eval 包装器并递归展开负载（上限 4 层），供 `guard.py` 统一执行 `command_rules`、`no_verify_violation` 与 `merge_lock_violation`，避免对普通提交信息或 `echo` 参数产生误报。
- `harness/bin/lib/test_integrity.py` 复用 `rust_lines._strip_rust_code` 并补充 JS/TS 与 Python 容错注释/字符串剥离器（不依赖完整语法树，避免 diff 片段触发语法异常）；对磁盘存在且包含新增行的修改文件结合文件全文上下文扫描，兼顾跨行 `/* ... */` 注释零误报与上下文补 `.skip` 拦截。
- `harness/bin/lib/rust_lines.py` 从 `arch.py` 拆出并改用正则跳转剥离器与无关键字快路径，既消除 500 行软告警又提速全仓体量扫描；`core.py` 对只读 `.git/HEAD`、refs 与 worktree 定位走零子进程快路径（存在 `GIT_DIR` 或 `reftable` 时回退 `git` 命令），配合 `git_env.py` 轻量模板仓库与只读子进程并发，将 130 项 Python 自测在 Windows 下压至 `<= 10s`。

## 待澄清
无。
