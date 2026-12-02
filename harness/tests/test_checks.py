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
        for name in ("planner", "gardener"):
            self.assertIn("multi_replace_file_content", roles[name]["agy"]["tools"], name)
            self.assertIn("multi_replace_file_content", read(f".agents/agents/{name}.md"), name)
        for name in ("explorer", "reviewer", "evaluator"):
            self.assertNotIn("multi_replace_file_content", roles[name]["agy"]["tools"], name)

    def test_review_schema_supports_static_review(self):
        schema = core.read_json(ROOT / "harness" / "templates" / "review-schema.json")
        finding = schema["properties"]["findings"]["items"]
        self.assertIn("gate_gap", finding["properties"])
        self.assertNotIn("gate_gap", finding["required"])  # 只有本可被机器拦住的问题才填
        evidence = schema["properties"]["acceptance"]["items"]["properties"]["evidence"]["description"]
        self.assertNotIn("命令输出或", evidence)
        self.assertIn("unverifiable", schema["properties"]["acceptance"]["items"]["properties"]["verdict"]["enum"])

    def test_agent_docs_drop_state_machine_commands(self):
        for name in ("planner", "reviewer", "evaluator", "gardener", "explorer"):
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
                    "hx.py check slop", "hx.py check tests", "hx.py check docs",
                    "playwright install --with-deps --only-shell chromium",
                    "playwright install --only-shell chromium",
                    "bun run test:e2e", "ci_scope.py",
                    "unittest discover -s harness/tests"):
            self.assertIn(cmd, text)
        for gone in ("ci-gate", "verify --full", "labeled"):
            self.assertNotIn(gone, text)

    def test_hx_has_no_state_machine_commands(self):
        for cmd in ("task", "log", "review", "loop", "verify", "boot", "archive", "stats", "ci-gate"):
            with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
                hx.main([cmd])


if __name__ == "__main__":
    unittest.main()
