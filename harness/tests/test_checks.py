"""机械检查与原生门禁配置自测：提交信息、slop、测试完整性、文档预算、git 钩子与 CI。"""
from __future__ import annotations

import contextlib
import io
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(ROOT / "harness" / "bin"))

import hx  # noqa: E402
from git_env import IsolatedGitTestCase  # noqa: E402
from lib import checks, core  # noqa: E402

POLICY = core.load_policy()
SKIP = "sk" + "ip("  # 拼接，避免本文件自己触发“新增跳过测试”检查


def read(rel: str) -> str:
    return (ROOT / rel).read_text(encoding="utf-8")


class CommitMsgTest(unittest.TestCase):
    def test_format_still_enforced(self):
        self.assertEqual(checks.check_commit_msg("docs: 更新架构说明"), [])
        self.assertEqual(checks.check_commit_msg("chore(harness)!: 移除状态机"), [])
        self.assertTrue(checks.check_commit_msg("feat: add list"))  # 非中文
        self.assertTrue(checks.check_commit_msg("更新了一些东西"))  # 无类型
        self.assertTrue(checks.check_commit_msg("feat: " + "很长" * 40))  # 超过 72 字符

    def test_task_trailer_no_longer_required(self):
        for t in ("feat", "fix", "refactor", "perf"):
            self.assertEqual(checks.check_commit_msg(f"{t}(ui): 新增会话列表"), [], t)
        self.assertEqual(checks.check_commit_msg("feat(ui): 新增会话列表\n\nTask: T-001\n"), [])

    def test_merge_and_fixup_skipped(self):
        for s in ("Merge branch 'x'", "fixup! feat: x", "Revert \"feat: x\""):
            self.assertEqual(checks.check_commit_msg(s), [])


class SlopTest(unittest.TestCase):
    def test_rules_fire(self):
        bad = ["const x: any = 1", "// TO" + "DO fix later", "值得" + "注意的是", "todo" + "!()", "console" + ".log(1)"]
        found = " ".join(checks.scan_lines("src/a.ts", bad, POLICY) + checks.scan_lines("src/b.rs", ["todo" + "!()"], POLICY))
        for rid in ("type-escape", "todo-task", "zh-cliche", "placeholder", "debug-leftover"):
            self.assertIn(rid, found)

    def test_clean_lines_and_excluded_files_pass(self):
        self.assertEqual(checks.scan_lines("src/a.ts", ["// TO" + "DO(T-012) 支持分页", "const n: number = 1"], POLICY), [])
        self.assertEqual(checks.scan_lines("bun.lock", ["值得" + "注意的是"], POLICY), [])

    def test_todo_message_points_to_specs_not_tasks_json(self):
        rule = next(r for r in POLICY["slop"]["rules"] if r["id"] == "todo-task")
        self.assertIn("docs/specs/", rule["message"])
        self.assertNotIn("tasks.json", rule["message"])


class TestIntegrityTest(unittest.TestCase):
    def test_weakening_detected(self):
        skipped = {"status": "M", "added": ["it." + SKIP + "'x', () => {})"], "removed": []}
        self.assertTrue(checks.test_issues("src/a.test.ts", skipped, POLICY))
        weaker = {"status": "M", "added": [], "removed": ["expect(a).toBe(1)"]}
        self.assertTrue(checks.test_issues("src/a.test.ts", weaker, POLICY))
        self.assertTrue(checks.test_issues("tests/x.rs", {"status": "D", "added": [], "removed": []}, POLICY))
        ignore = {"status": "M", "added": ["#[" + "ignore]"], "removed": []}
        self.assertTrue(checks.test_issues("src-tauri/src/lib.rs", ignore, POLICY))

    def test_strengthening_passes(self):
        stronger = {"status": "M", "added": ["expect(a).toBe(1)", "expect(b).toBe(2)"], "removed": ["expect(a).toBe(1)"]}
        self.assertEqual(checks.test_issues("src/a.test.ts", stronger, POLICY), [])

    def test_waivers_live_outside_state_dir(self):
        self.assertEqual(POLICY["tests"]["waivers"], "harness/test-waivers.json")
        waivers = core.read_json(ROOT / POLICY["tests"]["waivers"])
        self.assertIsInstance(waivers, dict)
        deleted = {"status": "D", "added": [], "removed": []}
        for path in waivers:
            self.assertEqual(checks.test_issues(path, deleted, POLICY), [], path)


class DocsTest(IsolatedGitTestCase):
    def test_doc_budgets_enforce_max_chars(self):
        for item in POLICY["doc_budgets"]:
            self.assertGreater(item.get("max_chars", 0), 0, item["glob"])
            self.assertNotIn("harness/state", item["glob"])
        # 锁定启动常驻文档与交接预算上限，防止会话开头上下文回弹膨胀
        self.assertLessEqual(POLICY["handoff"]["max_lines"], 30)
        self.assertLessEqual(POLICY["handoff"]["max_chars"], 1500)
        budgets = {b["glob"]: b for b in POLICY["doc_budgets"]}
        self.assertLessEqual(budgets["AGENTS.md"]["max_lines"], 60)
        self.assertLessEqual(budgets["AGENTS.md"]["max_chars"], 3000)
        self.assertLessEqual(budgets["CLAUDE.md"]["max_lines"], 20)
        self.assertLessEqual(budgets["CLAUDE.md"]["max_chars"], 1000)
        gitignore = read(".gitignore")
        self.assertIn(".claude/launch.json", gitignore)
        self.assertIn(".claude/worktrees/", gitignore)
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            (repo / "docs" / "exec-plans").mkdir(parents=True)
            (repo / "docs" / "README.md").write_text(
                "---\nstatus: active\nupdated: 2026-11-30\n---\n\n- [backlog](exec-plans/harness-backlog.md)\n",
                encoding="utf-8")
            (repo / "docs" / "exec-plans" / "harness-backlog.md").write_text(
                "---\nstatus: active\nupdated: 2026-11-30\n---\n\n" + "长文本" * 800 + "\n", encoding="utf-8")
            subprocess.run(["git", "init"], cwd=repo, check=True, capture_output=True)
            policy = {**POLICY, "doc_budgets": [{"glob": "docs/exec-plans/**/*.md", "max_lines": 200, "max_chars": 1000}]}
            with mock.patch.object(core, "ROOT", repo):
                errors, _ = checks.check_docs(policy)
            self.assertTrue(any("字符" in e and "harness-backlog.md" in e for e in errors), errors)
            self.assertFalse((repo / "harness").exists())

    def test_spec_table_and_frontmatter_done_status_must_match(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            (repo / "docs" / "specs").mkdir(parents=True)
            (repo / "docs" / "README.md").write_text(
                "---\nstatus: active\nupdated: 2026-11-30\n---\n\n- [specs](specs/README.md)\n",
                encoding="utf-8")
            (repo / "docs" / "specs" / "README.md").write_text(
                "---\nstatus: active\nupdated: 2026-11-30\n---\n\n"
                "| 任务 | 规格 | 状态 | 风险 | 依赖 |\n|---|---|---|---|---|\n"
                "| T-001 | [任务一](T-001.md) | done | low | - |\n"
                "| T-002 | [任务二](T-002.md) | doing | low | - |\n",
                encoding="utf-8")
            (repo / "docs" / "specs" / "T-001.md").write_text(
                "---\nstatus: active\nupdated: 2026-11-30\ntask: T-001\n---\n\n# T-001\n", encoding="utf-8")
            (repo / "docs" / "specs" / "T-002.md").write_text(
                "---\nstatus: done\nupdated: 2026-11-30\ntask: T-002\n---\n\n# T-002\n", encoding="utf-8")
            subprocess.run(["git", "init"], cwd=repo, check=True, capture_output=True)
            with mock.patch.object(core, "ROOT", repo):
                errors, _ = checks.check_docs(POLICY)
            self.assertTrue(any("T-001.md" in e and "done" in e for e in errors), errors)
            self.assertTrue(any("T-002.md" in e and "done" in e for e in errors), errors)

            # 同步后应通过
            (repo / "docs" / "specs" / "T-001.md").write_text(
                "---\nstatus: done\nupdated: 2026-11-30\ntask: T-001\n---\n\n# T-001\n", encoding="utf-8")
            (repo / "docs" / "specs" / "T-002.md").write_text(
                "---\nstatus: active\nupdated: 2026-11-30\ntask: T-002\n---\n\n# T-002\n", encoding="utf-8")
            with mock.patch.object(core, "ROOT", repo):
                errors_ok, _ = checks.check_docs(POLICY)
            self.assertEqual(errors_ok, [])

    def test_batch_spec_cap_and_ui_spec_screenshot_check(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            (repo / "docs" / "specs").mkdir(parents=True)
            (repo / "docs" / "README.md").write_text(
                "---\nstatus: active\nupdated: 2026-12-04\n---\n\n- [specs](specs/README.md)\n",
                encoding="utf-8")
            (repo / "docs" / "specs" / "README.md").write_text(
                "---\nstatus: active\nupdated: 2026-12-04\n---\n\n"
                "| 任务 | 规格 | 状态 | 风险 | 依赖 |\n|---|---|---|---|---|\n",
                encoding="utf-8")
            subprocess.run(["git", "init", "-b", "main"], cwd=repo, check=True, capture_output=True)
            subprocess.run(["git", "config", "user.name", "Test"], cwd=repo, check=True, capture_output=True)
            subprocess.run(["git", "config", "user.email", "t@e.com"], cwd=repo, check=True, capture_output=True)
            subprocess.run(["git", "add", "."], cwd=repo, check=True, capture_output=True)
            subprocess.run(["git", "commit", "-m", "chore: 初始化"], cwd=repo, check=True, capture_output=True)
            subprocess.run(["git", "checkout", "-b", "docs/plan-batch"], cwd=repo, check=True, capture_output=True)

            # 单批新增 4 份 spec（超过上限 3 份）且 T-001 触及 UI 路径却缺亮/暗截图验收项
            rows = []
            for idx in range(1, 5):
                tid = f"T-00{idx}"
                fname = f"{tid}-item.md"
                rows.append(f"| {tid} | [任务{idx}]({fname}) | todo | low | - |")
                if idx == 1:
                    body = f"---\nstatus: active\nupdated: 2026-12-04\ntask: {tid}\n---\n\n# {tid}\n\n改动 `src/features/chat/View.tsx` 布局。\n"
                elif idx == 2:
                    body = (
                        f"---\nstatus: active\nupdated: 2026-12-04\ntask: {tid}\n---\n\n# {tid}\n\n"
                        "## 范围\n- 做：仅改 `crates/agent-core/`。\n"
                        "- **不做**：不修改 `src/features/chat/View.tsx`。\n"
                        "  - 不涉及 `src/styles.css` 主题样式。\n"
                    )
                else:
                    body = (
                        f"---\nstatus: active\nupdated: 2026-12-04\ntask: {tid}\n---\n\n# {tid}\n\n"
                        "纯后端改动 `crates/agent-core/`。\n"
                        "## 非目标\n不修改 `src/components/Foo.tsx`。\n"
                    )
                (repo / "docs" / "specs" / fname).write_text(body, encoding="utf-8")
            (repo / "docs" / "specs" / "README.md").write_text(
                "---\nstatus: active\nupdated: 2026-12-04\n---\n\n"
                "| 任务 | 规格 | 状态 | 风险 | 依赖 |\n|---|---|---|---|---|\n" + "\n".join(rows) + "\n",
                encoding="utf-8")
            with mock.patch.object(core, "ROOT", repo):
                errors, _ = checks.check_docs(POLICY)
            self.assertTrue(any("单批新增" in e and "4" in e for e in errors), errors)
            self.assertTrue(any("T-001-item.md" in e and "亮/暗" in e for e in errors), errors)
            # 模板 `- **不做**：`（含缩进子项）与 `## 非目标` 提到 UI 路径的后端 spec 均不应误报
            self.assertFalse(any("T-002-item.md" in e and "亮/暗" in e for e in errors), errors)
            self.assertFalse(any("T-003-item.md" in e and "亮/暗" in e for e in errors), errors)

            # 删除第 4 份 spec 并为 T-001 补亮/暗截图验收项后应通过
            (repo / "docs" / "specs" / "T-004-item.md").unlink()
            (repo / "docs" / "specs" / "T-001-item.md").write_text(
                "---\nstatus: active\nupdated: 2026-12-04\ntask: T-001\n---\n\n# T-001\n\n"
                "改动 `src/features/chat/View.tsx`。\n验收：产出亮/暗双模式截图并核对 anti-patterns。\n",
                encoding="utf-8")
            (repo / "docs" / "specs" / "README.md").write_text(
                "---\nstatus: active\nupdated: 2026-12-04\n---\n\n"
                "| 任务 | 规格 | 状态 | 风险 | 依赖 |\n|---|---|---|---|---|\n" + "\n".join(rows[:3]) + "\n",
                encoding="utf-8")
            with mock.patch.object(core, "ROOT", repo):
                errors_ok, _ = checks.check_docs(POLICY)
            self.assertEqual(errors_ok, [])

    def test_sync_specs_aligns_readme_table_from_frontmatter(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            (repo / "docs" / "specs").mkdir(parents=True)
            (repo / "docs" / "specs" / "README.md").write_text(
                "---\nstatus: active\nupdated: 2026-12-04\n---\n\n"
                "| 任务 | 规格 | 状态 | 风险 | 依赖 |\n|---|---|---|---|---|\n"
                "| T-001 | [任务一](T-001.md) | todo | low | - |\n"
                "| T-002 | [任务二](T-002.md) | doing | medium | T-001 |\n"
                "| T-003 | [任务三](T-003.md) | done | low | - |\n",
                encoding="utf-8")
            (repo / "docs" / "specs" / "T-001.md").write_text(
                "---\nstatus: done\nupdated: 2026-12-04\ntask: T-001\n---\n\n# T-001\n", encoding="utf-8")
            (repo / "docs" / "specs" / "T-002.md").write_text(
                "---\nstatus: active\nupdated: 2026-12-04\ntask: T-002\n---\n\n# T-002\n", encoding="utf-8")
            (repo / "docs" / "specs" / "T-003.md").write_text(
                "---\nstatus: active\nupdated: 2026-12-04\ntask: T-003\n---\n\n# T-003\n", encoding="utf-8")
            with mock.patch.object(core, "ROOT", repo):
                buf = io.StringIO()
                with contextlib.redirect_stdout(buf):
                    rc = hx.main(["sync-specs"])
            self.assertEqual(rc, 0, buf.getvalue())
            updated = (repo / "docs" / "specs" / "README.md").read_text(encoding="utf-8")
            self.assertIn("| T-001 | [任务一](T-001.md) | done | low | - |", updated)
            self.assertIn("| T-002 | [任务二](T-002.md) | doing | medium | T-001 |", updated)
            self.assertIn("| T-003 | [任务三](T-003.md) | doing | low | - |", updated)

    def test_pr_size_check_warns_only_on_oversized_code_changes(self):
        lines_only = {"src/huge.ts": {"status": "A", "added": ["const x = 1;"] * 2100, "removed": []}}
        files_only = {f"src/f_{i}.ts": {"status": "A", "added": ["export const n = 1;"], "removed": []} for i in range(31)}
        small_with_lock = {
            "src/a.ts": {"status": "M", "added": ["const a = 1;"] * 10, "removed": []},
            "Cargo.lock": {"status": "M", "added": ["line"] * 5000, "removed": []},
            "docs/specs/T-001.md": {"status": "A", "added": ["text"] * 500, "removed": []},
        }
        with mock.patch.object(core, "changes", return_value=lines_only):
            warns_lines = checks.check_pr_size(POLICY)
        self.assertTrue(warns_lines)
        self.assertTrue(any("2100 行" in w for w in warns_lines), warns_lines)
        with mock.patch.object(core, "changes", return_value=files_only):
            warns_files = checks.check_pr_size(POLICY)
        self.assertTrue(warns_files)
        self.assertTrue(any("31 个文件" in w for w in warns_files), warns_files)
        with mock.patch.object(core, "changes", return_value=small_with_lock):
            warns_small = checks.check_pr_size(POLICY)
        self.assertEqual(warns_small, [])


class AgentsTest(unittest.TestCase):
    def test_generated_agents_in_sync(self):
        for path, content in hx.render_agents().items():
            self.assertEqual(path.read_text(encoding="utf-8"), content, path)

    def test_reviewer_runs_at_high_effort(self):
        roles = core.read_json(ROOT / "harness" / "agents" / "roles.json")
        self.assertEqual(roles["reviewer"]["claude"].get("effort"), "high")
        self.assertEqual(roles["reviewer"]["agy"].get("model"), "pro")
        self.assertIn("effort: high", read(".claude/agents/reviewer.md"))

    def test_writers_include_multi_replace_tool(self):
        roles = core.read_json(ROOT / "harness" / "agents" / "roles.json")
        for name in ("planner", "gardener", "implementer"):
            self.assertIn("multi_replace_file_content", roles[name]["agy"]["tools"], name)
            self.assertIn("multi_replace_file_content", read(f".agents/agents/{name}.md"), name)
        for name in ("explorer", "reviewer", "evaluator"):
            self.assertNotIn("multi_replace_file_content", roles[name]["agy"]["tools"], name)

    def test_implementer_role_uses_sonnet_on_claude_and_pro_on_agy(self):
        roles = core.read_json(ROOT / "harness" / "agents" / "roles.json")
        self.assertIn("implementer", roles)
        self.assertEqual(roles["implementer"]["claude"]["model"], "sonnet")
        self.assertEqual(roles["implementer"]["agy"]["model"], "pro")
        self.assertIn("model: sonnet", read(".claude/agents/implementer.md"))
        self.assertIn("model: pro", read(".agents/agents/implementer.md"))

    def test_review_schema_supports_static_review(self):
        schema = core.read_json(ROOT / "harness" / "templates" / "review-schema.json")
        finding = schema["properties"]["findings"]["items"]
        self.assertIn("gate_gap", finding["properties"])
        self.assertNotIn("gate_gap", finding["required"])  # 只有本可被机器拦住的问题才填
        evidence = schema["properties"]["acceptance"]["items"]["properties"]["evidence"]["description"]
        self.assertNotIn("命令输出或", evidence)
        self.assertIn("unverifiable", schema["properties"]["acceptance"]["items"]["properties"]["verdict"]["enum"])

    def test_agent_docs_drop_state_machine_commands(self):
        for name in ("planner", "reviewer", "evaluator", "gardener", "explorer", "implementer"):
            text = read(f"harness/agents/{name}.md")
            for gone in ("hx task", "hx log", "hx review", "tasks.json", "harness/state"):
                self.assertNotIn(gone, text, f"{name}: {gone}")

    def test_doc_review_scope_explicitly_bounded(self):
        self.assertIn("普通纯文档改动不审", read("AGENTS.md"))
        multi_agent = read("docs/runbooks/multi-agent.md")
        self.assertIn("纯文档改动的边界", multi_agent)
        self.assertIn("普通文档", multi_agent)
        reviewer = read("harness/agents/reviewer.md")
        self.assertIn("普通文档不进审查", reviewer)
        self.assertIn("契约级纯文档改动", reviewer)

    def test_reviewer_drops_legacy_finish_tool_and_forbids_duplicate_json(self):
        roles = core.read_json(ROOT / "harness" / "agents" / "roles.json")
        self.assertNotIn("finish", roles["reviewer"]["agy"]["tools"])
        self.assertNotIn("- finish", read(".agents/agents/reviewer.md"))
        reviewer = read("harness/agents/reviewer.md")
        self.assertNotIn("调用 `finish` 提交结构化结果", reviewer)
        self.assertIn("send_message", reviewer)
        self.assertIn("不要把 JSON 再贴一遍", reviewer)
        self.assertIn("Cargo.lock", reviewer)
        self.assertIn("rg", reviewer)

    def test_planner_and_multi_agent_bound_batch_size_and_lockfiles(self):
        multi_agent = read("docs/runbooks/multi-agent.md")
        planner = read("harness/agents/planner.md")
        self.assertIn("3 份 spec", multi_agent)
        self.assertIn("1 个高风险域", multi_agent)
        self.assertIn("Cargo.lock", multi_agent)
        self.assertIn("3 份 spec", planner)
        self.assertIn("1 个高风险域", planner)
        agents_md = read("AGENTS.md")
        self.assertIn("docs/...", agents_md)
        self.assertIn("PowerShell", agents_md)
        self.assertIn("禁 `&&`", agents_md)
        self.assertIn("rg", agents_md)
        self.assertIn("hx gate", agents_md)

    def test_review_caps_rounds_forbids_minor_rereview_and_resolves_unverifiable(self):
        reviewer = read("harness/agents/reviewer.md")
        multi_agent = read("docs/runbooks/multi-agent.md")
        self.assertIn("minor", reviewer)
        self.assertIn("3 轮", reviewer)
        self.assertIn("所有可静态核验的验收项", reviewer)
        self.assertIn("禁止再次调用", multi_agent)
        self.assertIn("implementer", multi_agent)
        pr_tpl = read(".github/pull_request_template.md")
        self.assertIn("gate_gap", pr_tpl)


class NativeGatesTest(unittest.TestCase):
    @staticmethod
    def _top_level_lines(script: str) -> list[str]:
        """提取不在任何 if...fi 条件块内的顶层 shell 语句。"""
        depth = 0
        top: list[str] = []
        for raw in script.splitlines():
            s = raw.strip()
            if not s or s.startswith("#"):
                continue
            if s.startswith("if "):
                depth += 1
                continue
            if s == "fi":
                depth = max(0, depth - 1)
                continue
            if depth == 0:
                top.append(s)
        return top

    @staticmethod
    def _if_block_body(script: str, header: str) -> str:
        """提取指定 if 条件头对应的真分支（到 else 或 fi 之前）文本。"""
        lines = [line.strip() for line in script.splitlines()]
        for idx, s in enumerate(lines):
            if s == header:
                body: list[str] = []
                for nxt in lines[idx + 1:]:
                    if nxt in ("else", "fi") or nxt.startswith("elif "):
                        break
                    body.append(nxt)
                return "\n".join(body)
        return ""

    def test_pre_commit_runs_fast_gates_without_hx_verify(self):
        text = read(".githooks/pre-commit")
        for cmd in ("bun run lint", "bun run typecheck", "cargo fmt --all -- --check",
                    "hx.py check slop", "hx.py check tests", "hx.py check docs",
                    "ci_scope.py", "--mode staged", "tr -d '\\r'"):
            self.assertIn(cmd, text)
        self.assertNotIn("verify", text)
        # slop / tests-integrity / docs 必须在条件块之外，任何改动都必跑
        top = "\n".join(self._top_level_lines(text))
        for must_run in ("hx.py check slop", "hx.py check tests", "hx.py check docs"):
            self.assertIn(must_run, top, f"必跑检查被放入条件块：{must_run}")

    def test_pre_push_runs_full_tests_and_clippy(self):
        text = read(".githooks/pre-push")
        for cmd in ("bun run test", "cargo clippy --workspace --all-targets -- -D warnings",
                    "cargo test --workspace", "unittest discover -s harness/tests",
                    "refs/heads/main", "ci_scope.py", "--mode branch", "tr -d '\\r'",
                    "harness=true)", "harness=false)"):
            self.assertIn(cmd, text)
        self.assertNotIn("verify", text)
        # 三个域变量必须在顶层默认 true（ci_scope.py 失败时保守全量），并清除钩子注入的 GIT_* 定位变量以防 worktree 测试串库
        top = "\n".join(self._top_level_lines(text))
        for default_var in ("scope_frontend=true", "scope_rust=true", "scope_harness=true"):
            self.assertIn(default_var, top, f"缺少顶层保守默认值：{default_var}")
        for env_name in ("unset GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR"):
            self.assertIn(env_name, top, f"pre-push 顶层缺少清理 {env_name}")
        self.assertLess(text.index("unset GIT_DIR"), text.index("ci_scope.py"))
        # harness 自测按 scope_harness 条件门控（与 CI 保持一致）
        harness_block = self._if_block_body(text, 'if [ "$scope_harness" = "true" ]; then')
        self.assertIn("unittest discover -s harness/tests", harness_block)

    def test_cargo_workspace_uses_crates_wildcard_for_parallel_worktrees(self):
        text = read("Cargo.toml")
        self.assertIn('"crates/*"', text)
        self.assertIn('"src-tauri"', text)

    def test_commit_msg_hook_uses_relaxed_check(self):
        self.assertIn("hx.py check commit-msg", read(".githooks/commit-msg"))

    def test_ci_runs_tests_and_clippy_without_label_gate(self):
        text = read(".github/workflows/ci.yml")
        for cmd in ("bun run test", "cargo clippy --workspace --all-targets -- -D warnings", "cargo test --workspace",
                    "hx.py check slop", "hx.py check tests", "hx.py check docs", "hx.py check pr-size",
                    "playwright install --with-deps --only-shell chromium",
                    "playwright install --only-shell chromium",
                    "bun run test:e2e", "ci_scope.py",
                    "unittest discover -s harness/tests"):
            self.assertIn(cmd, text)
        for gone in ("ci-gate", "verify --full", "labeled"):
            self.assertNotIn(gone, text)

    def test_hx_gate_dispatches_scoped_checks(self):
        calls: list[list[str]] = []

        def fake_run(cmd, **kwargs):
            calls.append(list(cmd))
            return subprocess.CompletedProcess(cmd, 0, "", "")

        with mock.patch.object(core, "changes", return_value={"harness/policy.json": {"status": "M", "added": [], "removed": []}}), \
                mock.patch.object(hx.subprocess, "run", side_effect=fake_run), \
                mock.patch.object(hx, "cmd_check", return_value=0) as m_chk, \
                mock.patch.object(hx, "cmd_sync_agents", return_value=0) as m_sync:
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                rc = hx.main(["gate"])
        self.assertEqual(rc, 0, buf.getvalue())
        self.assertTrue(any("unittest" in " ".join(c) for c in calls), calls)
        self.assertFalse(any(c[0] in ("bun", "cargo") for c in calls), calls)
        m_sync.assert_called_once_with(True)
        checked = [call.args[0].what for call in m_chk.call_args_list]
        self.assertEqual(checked, ["slop", "tests", "docs", "pr-size"])

    def test_hx_gate_dispatches_frontend_rust_cargo_env_base_and_failure_exit(self):
        recorded: list[tuple[list[str], dict | None]] = []
        seen_hx_bases: list[str | None] = []
        alt_env = {"CARGO_TARGET_DIR": "/tmp/zach-agent-alt-target"}

        def fake_run(cmd, **kwargs):
            recorded.append((list(cmd), kwargs.get("env")))
            return subprocess.CompletedProcess(cmd, 0, "", "")

        def fake_check(ns):
            seen_hx_bases.append(hx.os.environ.get("HX_BASE"))
            return 0

        fe_rs = {
            "src/App.tsx": {"status": "M", "added": [], "removed": []},
            "crates/agent-core/src/lib.rs": {"status": "M", "added": [], "removed": []},
        }
        with mock.patch.object(core, "changes", return_value=fe_rs), \
                mock.patch.object(hx, "_cargo_env", return_value=(alt_env, Path("/tmp/zach-agent-alt-target"))), \
                mock.patch.object(hx.subprocess, "run", side_effect=fake_run), \
                mock.patch.object(hx, "cmd_check", side_effect=fake_check), \
                mock.patch.dict(hx.os.environ, {}, clear=False):
            hx.os.environ.pop("HX_BASE", None)
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                rc = hx.main(["gate", "--base", "HEAD~1"])
            self.assertIsNone(hx.os.environ.get("HX_BASE"))

        self.assertEqual(rc, 0, buf.getvalue())
        self.assertEqual(seen_hx_bases, ["HEAD~1", "HEAD~1", "HEAD~1", "HEAD~1"])
        fe_cmds = [c for c, _ in recorded if Path(c[0]).stem.lower() == "bun"]
        rs_entries = [(c, e) for c, e in recorded if Path(c[0]).stem.lower() == "cargo"]
        self.assertEqual([c[1:] for c in fe_cmds], [["run", "lint"], ["run", "typecheck"], ["run", "test"]])
        self.assertEqual(len(rs_entries), 3)
        for _, env in rs_entries:
            self.assertEqual(env, alt_env)

        # 任一子检查失败时必须返回退出码 1
        def fail_on_clippy(cmd, **kwargs):
            code = 101 if "clippy" in cmd else 0
            return subprocess.CompletedProcess(cmd, code, "", "clippy err\n")

        with mock.patch.object(core, "changes", return_value={"crates/agent-core/src/lib.rs": {"status": "M", "added": [], "removed": []}}), \
                mock.patch.object(hx, "_cargo_env", return_value=(alt_env, None)), \
                mock.patch.object(hx.subprocess, "run", side_effect=fail_on_clippy), \
                mock.patch.object(hx, "cmd_check", return_value=0):
            buf_fail = io.StringIO()
            with contextlib.redirect_stdout(buf_fail):
                rc_fail = hx.main(["gate"])
        self.assertEqual(rc_fail, 1)
        self.assertIn("FAIL rs-clippy", buf_fail.getvalue())

    def test_cargo_env_falls_back_to_shared_alt_target_when_exe_locked_on_windows(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            exe = repo / "target" / "debug" / "zach-agent.exe"
            exe.parent.mkdir(parents=True)
            exe.write_bytes(b"bin")
            with mock.patch.object(core, "ROOT", repo), \
                    mock.patch.dict(hx.os.environ, {}, clear=True), \
                    mock.patch.object(Path, "open", side_effect=PermissionError("locked")):
                env, alt = hx._cargo_env(is_windows=True)
                env_posix, alt_posix = hx._cargo_env(is_windows=False)
            self.assertIsNotNone(alt)
            self.assertTrue(str(alt).endswith("zach-agent-alt-target"))
            self.assertEqual(env["CARGO_TARGET_DIR"], str(alt))
            self.assertIsNone(alt_posix)
            self.assertNotIn("CARGO_TARGET_DIR", env_posix)

            # 已有显式 CARGO_TARGET_DIR 时不覆盖
            with mock.patch.object(core, "ROOT", repo), \
                    mock.patch.dict(hx.os.environ, {"CARGO_TARGET_DIR": "/custom/target"}, clear=True):
                env2, alt2 = hx._cargo_env(is_windows=True)
            self.assertIsNone(alt2)
            self.assertEqual(env2["CARGO_TARGET_DIR"], "/custom/target")

    def test_hx_has_no_state_machine_commands(self):
        for cmd in ("task", "log", "review", "loop", "verify", "boot", "archive", "stats", "ci-gate"):
            with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
                hx.main([cmd])


if __name__ == "__main__":
    unittest.main()
