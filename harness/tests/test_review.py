"""审查触发与 PR 正文门禁自测：判定何时必须调用 reviewer，开 PR 时与 CI 上核对模板小节与最终审查结论。"""
from __future__ import annotations

import contextlib
import io
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "harness" / "bin"))

import hx  # noqa: E402
from lib import checks, core, guard, review  # noqa: E402

POLICY = core.load_policy()
HOOK = ROOT / "harness" / "hooks" / "hook.py"
ROWS = checks.parse_spec_table(
    "| T-004 | [a](T-004-a.md) | done | low | - |\n"
    "| T-005 | [b](T-005-b.md) | done | medium | T-004 |\n"
    "| T-011 | [c](T-011-c.md) | todo | high | T-008 |\n"
)


def body(task="T-004 标题", evidence="- 验收项：A1 通过", risk="无。"):
    return (f"## 任务\n{task}\n\n## 改了什么\n新增一个组件。\n\n"
            f"## 证据\n{evidence}\n\n## 风险与人类关注点\n{risk}\n")


def errors(text, paths, labels=None, branch=""):
    return review.check_pr_body(text, paths, POLICY, ROWS, labels=labels, branch=branch)


class ReviewNeededTest(unittest.TestCase):
    def test_low_risk_frontend_change_does_not_require_review(self):
        self.assertEqual(review.review_reasons(["src/lib/ui/button.tsx"], ["T-004"], POLICY, ROWS), [])

    def test_medium_or_high_task_requires_review(self):
        for tid in ("T-005", "T-011"):
            reasons = review.review_reasons(["src/a.ts"], [tid], POLICY, ROWS)
            self.assertTrue(any(tid in r for r in reasons), reasons)

    def test_sensitive_paths_require_review(self):
        for p in ("harness/bin/lib/guard.py", ".github/workflows/ci.yml", ".githooks/pre-push",
                  "AGENTS.md", "crates/agent-core/src/spi.rs", "src-tauri/capabilities/default.json",
                  "src-tauri/src/lib.rs", "docs/architecture/adr/0008-x.md", ".claude/settings.json"):
            self.assertTrue(review.review_reasons([p], [], POLICY, ROWS), p)

    def test_plain_docs_and_tests_do_not_require_review(self):
        for p in ("docs/runbooks/release.md", "docs/specs/T-004-a.md", "crates/agent-core/tests/ir.rs", "README.md"):
            self.assertEqual(review.review_reasons([p], [], POLICY, ROWS), [], p)

    def test_task_ids_fall_back_to_branch_name(self):
        self.assertEqual(review.task_ids("", "task/T-005-design-guard"), ["T-005"])
        self.assertEqual(review.task_ids("T-011 钥匙串", "task/T-005-x"), ["T-011"])
        self.assertEqual(review.task_ids("无（harness 改进）", "chore/review-gate"), [])


class PrBodyTest(unittest.TestCase):
    def test_complete_low_risk_body_passes(self):
        self.assertEqual(errors(body(), ["src/a.ts"]), [])

    def test_each_template_section_is_required_and_non_empty(self):
        for sec in POLICY["review"]["pr_sections"]:
            text = body().replace(f"## {sec}\n", "## 其他\n")
            self.assertTrue(any(sec in e for e in errors(text, ["src/a.ts"])), sec)
        empty_risk = body().replace("无。", "")
        self.assertTrue(any("风险与人类关注点" in e for e in errors(empty_risk, ["src/a.ts"])))

    def test_required_review_without_review_line_fails(self):
        errs = errors(body(task="T-005 门禁"), ["src/a.ts"])
        self.assertTrue(any("reviewer" in e for e in errs), errs)
        errs = errors(body(task="T-005 门禁", evidence="- 审查：未调用 reviewer。"), ["src/a.ts"])
        self.assertTrue(errs)

    def test_last_verdict_must_be_approve(self):
        # PR #9（T-005）的写法：两轮都是 request_changes，“全部已处理”后直接合并
        t005 = "- 审查：reviewer 两轮。首轮 request_changes（3 major），复审 request_changes（2 major），全部已处理"
        self.assertTrue(errors(body(task="T-005 门禁", evidence=t005), ["src/a.ts"]))
        # PR #12 的写法：首轮 request_changes，修复后复审 approve
        ok = "- 审查：`reviewer` 首审 request_changes（4 major），修复后复审 `approve`（0 finding）"
        self.assertEqual(errors(body(task="T-005 门禁", evidence=ok), ["src/a.ts"]), [])

    def test_review_line_must_name_reviewer(self):
        self.assertTrue(errors(body(task="T-005", evidence="- 审查：approve"), ["src/a.ts"]))

    def test_human_decision_marker_passes_hook_but_ci_needs_label(self):
        ev = "- 审查：reviewer 三轮仍 request_changes，交人类决定"
        text = body(task="T-005", evidence=ev)
        self.assertEqual(errors(text, ["src/a.ts"], labels=None), [])
        self.assertTrue(errors(text, ["src/a.ts"], labels=[]))
        self.assertEqual(errors(text, ["src/a.ts"], labels=["review-waived"]), [])

    def test_waiver_label_does_not_waive_template_sections(self):
        text = body(task="T-005").replace("## 证据\n", "## 其他\n")
        self.assertTrue(errors(text, ["src/a.ts"], labels=["review-waived"]))

    def test_sensitive_path_triggers_requirement_without_task(self):
        text = body(task="无（harness 改进）")
        self.assertTrue(errors(text, ["harness/bin/lib/guard.py"]))
        ok = body(task="无（harness 改进）", evidence="- 审查：reviewer approve")
        self.assertEqual(errors(ok, ["harness/bin/lib/guard.py"]), [])


class SizeTest(unittest.TestCase):
    def test_only_non_test_code_counts_toward_limit(self):
        numstat = ["120\t3\tcrates/agent-core/src/ir.rs", "900\t0\tcrates/agent-core/tests/ir_capability.rs",
                   "40\t1\tsrc/lib/ui/a.test.tsx", "500\t2\tbun.lock", "30\t0\tdocs/specs/T-008-a.md",
                   "50\t0\t.claude/agents/reviewer.md", "-\t-\tassets/icon.png", "60\t5\tsrc/lib/ui/a.tsx"]
        self.assertEqual(review.non_test_added(numstat, POLICY), 180)

    def test_limit_matches_planner_rule(self):
        self.assertEqual(POLICY["review"]["non_test_line_limit"], 400)
        self.assertIn("非测试", (ROOT / "harness" / "agents" / "planner.md").read_text(encoding="utf-8"))


class PrCommandGateTest(unittest.TestCase):
    def gate(self, command, cwd=None, paths=("src/a.ts",), branch="task/T-004-x"):
        return review.pr_command_gate(command, cwd or ROOT, POLICY, changed=list(paths), branch=branch, rows=ROWS)

    def write_body(self, text):
        d = tempfile.mkdtemp()
        p = Path(d) / "body.md"
        p.write_text(text, encoding="utf-8")
        return d, p

    def test_unrelated_commands_pass(self):
        for c in ("git status", "gh pr view 15", "gh pr checks 15", "gh pr edit 15 --title 新标题", "echo gh pr create"):
            self.assertEqual(self.gate(c)[0], "allow", c)

    def test_inline_body_or_fill_is_denied(self):
        for c in ("gh pr create --title t --body 'x'", "gh pr create -t t -b x", "gh pr create --fill",
                  "gh pr create --title t --body=\"x\"", "gh pr create --web", "gh pr edit 3 --body x",
                  "gh pr create --title t --body \"$(cat <<'EOF'\n## 任务\nT-004\nEOF\n)\""):
            decision, reason = self.gate(c)
            self.assertEqual(decision, "deny", c)
            self.assertIn("--body-file", reason)

    def test_body_file_is_checked(self):
        d, p = self.write_body(body())
        self.assertEqual(self.gate(f"gh pr create --title t --body-file {p.name}", cwd=d)[0], "allow")
        self.assertEqual(self.gate(f"gh pr create -t t -F {p}")[0], "allow")
        self.assertEqual(self.gate(f"cd {d} && gh pr create --title t --body-file={p}")[0], "allow")

    def test_body_file_failing_review_rule_is_denied_with_hint(self):
        _, p = self.write_body(body(task="T-005 门禁"))
        decision, reason = self.gate(f"gh pr create --title t --body-file {p}")
        self.assertEqual(decision, "deny")
        self.assertIn("review-needed", reason)
        decision, _ = self.gate(f"git push -u origin x && gh pr edit 9 --body-file {p}")
        self.assertEqual(decision, "deny")

    def test_missing_body_file_is_denied(self):
        self.assertEqual(self.gate("gh pr create --title t --body-file no-such-file.md")[0], "deny")
        self.assertEqual(self.gate("gh pr create --title t --body-file -")[0], "deny")

    def test_agents_cannot_apply_waiver_label(self):
        for c in ("gh pr edit 9 --add-label review-waived", "gh pr create --label review-waived --body-file b.md",
                  "gh api repos/o/r/issues/9/labels -f labels[]=review-waived"):
            decision, _ = guard.evaluate(command=c, policy=POLICY)
            self.assertEqual(decision, "deny", c)
        self.assertEqual(guard.evaluate(command="gh pr edit 9 --add-label bug", policy=POLICY)[0], "allow")


class HookIntegrationTest(unittest.TestCase):
    def test_claude_hook_denies_inline_pr_body(self):
        payload = {"tool_name": "Bash", "cwd": str(ROOT),
                   "tool_input": {"command": "gh pr create --title t --body x"}}
        r = subprocess.run([sys.executable, str(HOOK), "--cli", "claude", "--event", "pre_tool"],
                           input=json.dumps(payload), capture_output=True, text=True, encoding="utf-8",
                           env={**os.environ, "PYTHONDONTWRITEBYTECODE": "1"}, cwd=ROOT, timeout=60)
        out = json.loads(r.stdout)["hookSpecificOutput"]
        self.assertEqual(out["permissionDecision"], "deny")
        self.assertIn("--body-file", out["permissionDecisionReason"])


class HxCliTest(unittest.TestCase):
    def run_hx(self, argv, env=None):
        buf = io.StringIO()
        with mock.patch.dict(os.environ, env or {}), contextlib.redirect_stdout(buf):
            code = hx.main(argv)
        return code, buf.getvalue()

    def test_check_pr_reads_body_and_labels_from_env(self):
        with mock.patch.object(review, "changed_paths", return_value=["harness/bin/hx.py"]), \
                mock.patch.object(review, "current_branch", return_value="chore/x"):
            code, out = self.run_hx(["check", "pr"], {"PR_BODY": body(task="无"), "PR_LABELS": ""})
            self.assertEqual(code, 1, out)
            self.assertIn("reviewer", out)
            code, out = self.run_hx(["check", "pr"], {"PR_BODY": body(task="无"), "PR_LABELS": "bug,review-waived"})
            self.assertEqual(code, 0, out)

    def test_review_needed_reports_reasons(self):
        with mock.patch.object(review, "changed_paths", return_value=["crates/agent-core/src/ir.rs"]), \
                mock.patch.object(review, "current_branch", return_value="task/T-004-x"), \
                mock.patch.object(review, "numstat", return_value=["10\t0\tcrates/agent-core/src/ir.rs"]):
            code, out = self.run_hx(["review-needed"])
        self.assertEqual(code, 0)
        self.assertIn("必须调用 reviewer", out)
        self.assertIn("crates/agent-core/src/ir.rs", out)


class WiringTest(unittest.TestCase):
    def read(self, rel):
        return (ROOT / rel).read_text(encoding="utf-8")

    def test_pr_body_workflow_reruns_on_body_and_label_changes(self):
        text = self.read(".github/workflows/pr-body.yml")
        for t in ("edited", "labeled", "unlabeled", "synchronize", "opened"):
            self.assertIn(t, text)
        self.assertIn("hx.py check pr", text)
        self.assertIn("PR_BODY: ${{ github.event.pull_request.body }}", text)
        run_lines = [l for l in text.splitlines() if l.strip().startswith("run:")]
        self.assertFalse([l for l in run_lines if "${{" in l], "正文只能经 env 传入，不能插值进脚本")

    def test_agent_docs_make_review_trigger_mechanical(self):
        for rel in ("AGENTS.md", "CLAUDE.md", "docs/runbooks/multi-agent.md"):
            text = self.read(rel)
            self.assertIn("hx.py review-needed", text, rel)
            self.assertNotIn("按需调用 reviewer", text, rel)
        self.assertIn("--body-file", self.read("AGENTS.md"))


if __name__ == "__main__":
    unittest.main()
