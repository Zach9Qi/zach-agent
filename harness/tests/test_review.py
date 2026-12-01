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
for _k in core.GIT_LOCATION_ENV:  # 见 test_handoff.py 同名处理：防止临时仓库操作落到真实仓库
    os.environ.pop(_k, None)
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

    def test_review_line_must_end_with_structured_final_verdict(self):
        ok = ["- 审查：reviewer 首轮 request_changes（4 major），修复后复审 approve，最终结论：approve",
              "- 审查：`reviewer` 一轮 0 finding。最终结论：approve。",
              "* 审查：reviewer 最终结论: approve"]
        for ev in ok:
            self.assertEqual(errors(body(task="T-005 门禁", evidence=ev), ["src/a.ts"]), [], ev)
        bad = [
            # PR #9（T-005）的写法：两轮都是 request_changes，“全部已处理”后直接合并
            "- 审查：reviewer 两轮。首轮 request_changes（3 major），复审 request_changes（2 major），全部已处理",
            # PR #12 的写法以前算通过，现在必须写出结构化结论
            "- 审查：`reviewer` 首审 request_changes（4 major），修复后复审 `approve`（0 finding）",
            "- 审查：reviewer 首轮 request_changes（2 major），已修复，尚未复审 approve",
            "- 审查：reviewer 首轮 request_changes，等待 approve",
            "- 审查：reviewer 首轮 approve，复审 REQUEST_CHANGES（1 major）",
            "- 审查：reviewer 最终结论：approve 之后又提了 1 major，未处理",
            "- 审查：reviewer 最终结论：request_changes",
        ]
        for ev in bad:
            self.assertTrue(errors(body(task="T-005 门禁", evidence=ev), ["src/a.ts"]), ev)

    def test_review_line_must_name_reviewer(self):
        self.assertTrue(errors(body(task="T-005", evidence="- 审查：最终结论：approve"), ["src/a.ts"]))

    def test_unedited_template_review_line_is_rejected(self):
        template = (ROOT / ".github" / "pull_request_template.md").read_text(encoding="utf-8")
        filled = template.replace("T-xxx 标题（spec：docs/specs/T-xxx-xxx.md）", "无（harness 改进）")
        for labels in (None, []):
            self.assertTrue(errors(filled, ["harness/x.py"], labels=labels), labels)

    def test_placeholder_kept_mid_line_is_rejected(self):
        ev = "- 审查：reviewer <各轮结论> 最终结论：approve"
        errs = errors(body(task="T-005", evidence=ev), ["src/a.ts"])
        self.assertTrue(any("模板占位" in e for e in errs), errs)

    def test_bom_prefixed_body_is_parsed(self):
        ev = "- 审查：reviewer 最终结论：approve"
        self.assertEqual(errors("﻿" + body(task="T-005", evidence=ev), ["src/a.ts"]), [])

    def test_human_decision_marker_passes_hook_but_ci_needs_label(self):
        ev = "- 审查：reviewer 三轮仍 request_changes，最终结论：交人类决定"
        text = body(task="T-005", evidence=ev)
        self.assertEqual(errors(text, ["src/a.ts"], labels=None), [])
        self.assertTrue(errors(text, ["src/a.ts"], labels=[]))
        self.assertEqual(errors(text, ["src/a.ts"], labels=["review-waived"]), [])
        loose = body(task="T-005", evidence="- 审查：reviewer 若三轮不过再交人类决定，目前未审")
        self.assertTrue(errors(loose, ["src/a.ts"], labels=None))

    def test_waiver_label_does_not_waive_template_sections(self):
        text = body(task="T-005").replace("## 证据\n", "## 其他\n")
        self.assertTrue(errors(text, ["src/a.ts"], labels=["review-waived"]))

    def test_sensitive_path_triggers_requirement_without_task(self):
        text = body(task="无（harness 改进）")
        self.assertTrue(errors(text, ["harness/bin/lib/guard.py"]))
        ok = body(task="无（harness 改进）", evidence="- 审查：reviewer 最终结论：approve")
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

    def test_line_continuations_are_joined(self):
        _, p = self.write_body(body())
        for c in (f"gh pr create \\\n  --title t \\\n  --body-file {p}", f"gh pr create `\n  --title t `\n  -F {p}"):
            self.assertEqual(self.gate(c)[0], "allow", c)
        for c in ("gh pr edit 9 \\\n  --body 'x'", "gh pr edit 9 `\n  -b x"):
            self.assertEqual(self.gate(c)[0], "deny", c)
        _, bad = self.write_body(body(task="T-005 门禁"))
        self.assertEqual(self.gate(f"gh pr edit 9 \\\n  --body-file {bad}")[0], "deny")

    def test_shell_comments_do_not_swallow_next_line(self):
        self.assertEqual(self.gate("git push -u origin chore/x  # 推送分支\ngh pr create --title t --body x")[0], "deny")
        d = Path(tempfile.mkdtemp())
        (d / "pr#16.md").write_text(body(), encoding="utf-8")
        self.assertEqual(self.gate(f"gh pr create -t t --body-file {d / 'pr#16.md'}  # 开 PR")[0], "allow")
        # 引号里以 # 开头的是参数，不是注释
        self.assertEqual(self.gate(f'gh pr create --title "#16 修复" --body-file {d / "pr#16.md"}')[0], "allow")
        self.assertEqual(self.gate('gh pr edit 9 --title "#16" --body x')[0], "deny")
        # 注释里的撇号不参与引号配对，注释到行尾为止
        self.assertEqual(self.gate("git push  # don't push twice\ngh pr create --title t --body x  # it's ok")[0], "deny")
        self.assertEqual(self.gate("git push  # 注意; gh pr create --body x")[0], "allow")

    def test_separators_inside_quotes_do_not_split(self):
        _, p = self.write_body(body())
        c = f'gh pr create --title "feat(x): 支持 a | b; c && d" --body-file {p}'
        self.assertEqual(self.gate(c)[0], "allow")

    def test_indirect_invocations_are_checked(self):
        for c in ("echo y | gh pr create --title t --body x", "gh pr -R o/r create --body x",
                  "gh pr edit 9 -b新正文", "bash -c \"gh pr create --title t --body x\"",
                  "pwsh -Command \"gh pr edit 9 --body x\"", "GH_TOKEN=x gh pr create --body x",
                  "gh api repos/o/r/pulls -f title=t -f body=x", "gh api -X PATCH repos/o/r/pulls/9 -f body=x"):
            self.assertEqual(self.gate(c)[0], "deny", c)
        _, p = self.write_body(body())
        self.assertEqual(self.gate(f"gh pr create -t t -F{p}")[0], "allow")
        self.assertEqual(self.gate("gh api repos/o/r/pulls/9")[0], "allow")

    def test_body_file_encoding(self):
        d = Path(tempfile.mkdtemp())
        (d / "u16.md").write_text(body(), encoding="utf-16")
        decision, reason = self.gate(f"gh pr create -t t --body-file {d / 'u16.md'}")
        self.assertEqual(decision, "deny")
        self.assertIn("UTF-8", reason)
        (d / "bom.md").write_text(body(), encoding="utf-8-sig")
        self.assertEqual(self.gate(f"gh pr create -t t --body-file {d / 'bom.md'}")[0], "allow")

    def test_write_or_cd_in_same_command_is_denied(self):
        _, p = self.write_body(body())
        c = f"cat > {p} <<'EOF'\n## 任务\nEOF\ngh pr create --title t --body-file {p}"
        self.assertEqual(self.gate(c)[0], "deny")
        d, _ = self.write_body(body())
        self.assertEqual(self.gate(f"cd {d} && gh pr create --title t --body-file body.md")[0], "deny")

    def test_agents_cannot_apply_waiver_label(self):
        for c in ("gh pr edit 9 --add-label review-waived", "gh pr create --label review-waived --body-file b.md",
                  "gh api repos/o/r/issues/9/labels -f labels[]=review-waived",
                  "gh pr -R owner/repo edit 9 --add-label review-waived", "gh pr --repo=o/r edit 9 -l review-waived",
                  "gh pr create -lreview-waived --body-file b.md"):
            decision, _ = guard.evaluate(command=c, policy=POLICY)
            self.assertEqual(decision, "deny", c)
        for c in ("gh pr edit 9 --add-label bug",
                  "gh pr view 9 --json labels -q '.labels[].name' | grep review-waived",
                  'git commit -m "docs: 说明 gh 的 review-waived 标签"'):
            self.assertEqual(guard.evaluate(command=c, policy=POLICY)[0], "allow", c)


def git_repo_with_branch(files: dict[str, str]) -> Path:
    """临时仓库：main 上一个初始提交，task/T-004-x 分支上提交 files。"""
    d = Path(tempfile.mkdtemp())
    env = {**core.clean_git_env(), "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@example.invalid",
           "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@example.invalid"}

    def g(*a):
        subprocess.run(["git", "-C", str(d), *a], check=True, capture_output=True, env=env)

    g("init", "-q", "-b", "main")
    (d / "harness").mkdir()
    (d / "harness" / "old.py").write_text("x = 1\n", encoding="utf-8")
    (d / "README.md").write_text("r\n", encoding="utf-8")
    g("add", "-A")
    g("commit", "-q", "-m", "init")
    g("switch", "-q", "-c", "task/T-004-x")
    for rel, text in files.items():
        f = d / rel
        f.parent.mkdir(parents=True, exist_ok=True)
        f.write_text(text, encoding="utf-8")
    g("add", "-A")
    g("commit", "-q", "--allow-empty", "-m", "change")
    return d


class RepoContextTest(unittest.TestCase):
    """钩子与 CI 必须按被检查的仓库（worktree、PR 检出）取改动与分支，而不是 harness 自身所在的检出。"""

    def setUp(self):
        patcher = mock.patch.dict(os.environ, {"HX_BASE": "", "GITHUB_HEAD_REF": ""})
        patcher.start()
        self.addCleanup(patcher.stop)

    def test_gate_uses_cwd_repository(self):
        repo = git_repo_with_branch({"harness/x.py": "y = 2\n"})
        (repo / "body.md").write_text(body(task="无"), encoding="utf-8")
        decision, reason = review.pr_command_gate("gh pr create -t t --body-file body.md", repo, POLICY)
        self.assertEqual(decision, "deny")
        self.assertIn("harness/x.py", reason)
        sub = repo / "harness"
        decision, _ = review.pr_command_gate(f"gh pr create -t t --body-file {repo / 'body.md'}", sub, POLICY)
        self.assertEqual(decision, "deny")

    def test_changed_paths_lists_both_sides_of_rename(self):
        repo = git_repo_with_branch({})
        subprocess.run(["git", "-C", str(repo), "mv", "harness/old.py", "tools.py"], check=True, capture_output=True)
        paths = review.changed_paths(repo)
        self.assertIn("harness/old.py", paths)
        self.assertIn("tools.py", paths)

    def test_injected_git_dir_does_not_leak_into_target_repo(self):
        # 模拟 pre-push 钩子环境：GIT_DIR 指向一个诱饵仓库，按 cwd 的操作不能碰到它
        decoy = Path(tempfile.mkdtemp())
        subprocess.run(["git", "init", "-q", "--bare", str(decoy)], check=True, capture_output=True,
                       env=core.clean_git_env())
        before = (decoy / "config").read_text(encoding="utf-8")
        with mock.patch.dict(os.environ, {"GIT_DIR": str(decoy), "GIT_INDEX_FILE": str(decoy / "index")}):
            repo = git_repo_with_branch({"harness/x.py": "y = 2\n"})
            self.assertIn("harness/x.py", review.changed_paths(repo))
            self.assertEqual(review.current_branch(repo), "task/T-004-x")
        self.assertEqual((decoy / "config").read_text(encoding="utf-8"), before)
        self.assertFalse((decoy / "index").exists())
        refs = subprocess.run(["git", "--git-dir", str(decoy), "for-each-ref"], capture_output=True, text=True,
                              env=core.clean_git_env()).stdout
        self.assertEqual(refs.strip(), "")

    def test_branch_prefers_github_head_ref(self):
        with mock.patch.dict(os.environ, {"GITHUB_HEAD_REF": "task/T-005-x"}):
            self.assertEqual(review.current_branch(ROOT), "task/T-005-x")
        repo = git_repo_with_branch({})
        self.assertEqual(review.current_branch(repo), "task/T-004-x")

    def test_check_pr_reads_target_repo(self):
        repo = git_repo_with_branch({"harness/x.py": "y = 2\n"})
        buf = io.StringIO()
        with mock.patch.dict(os.environ, {"PR_BODY": body(task="无"), "PR_LABELS": ""}), \
                contextlib.redirect_stdout(buf):
            code = hx.main(["check", "pr", "--repo", str(repo)])
        self.assertEqual(code, 1, buf.getvalue())
        self.assertIn("harness/x.py", buf.getvalue())

    def test_base_task_table_wins_over_pr(self):
        base = checks.parse_spec_table("| T-005 | [b](b.md) | done | medium | - |")
        pr = checks.parse_spec_table("| T-005 | [b](b.md) | done | low | - |\n| T-012 | [c](c.md) | todo | high | - |")
        merged = {r["id"]: r["risk"] for r in review.merge_rows(base, pr)}
        self.assertEqual(merged, {"T-005": "medium", "T-012": "high"})
        # PR 内把风险调高要生效：实现中发现任务涉及 IPC 权限时会这样做
        raised = checks.parse_spec_table("| T-005 | [b](b.md) | done | high | - |")
        self.assertEqual(review.merge_rows(base, raised)[0]["risk"], "high")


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


def run_block_lines(yml: str) -> list[str]:
    """工作流里所有 run 脚本的行（含 `run: |` 多行块）。"""
    out, indent = [], None
    for line in yml.splitlines():
        stripped = line.lstrip()
        cur = len(line) - len(stripped)
        if indent is not None and (not stripped or cur > indent):
            out.append(line)
            continue
        indent = None
        if stripped.startswith("run:"):
            out.append(line)
            indent = cur
    return out


class WiringTest(unittest.TestCase):
    def read(self, rel):
        return (ROOT / rel).read_text(encoding="utf-8")

    def test_pr_body_workflow_reruns_on_body_and_label_changes(self):
        text = self.read(".github/workflows/pr-body.yml")
        for t in ("edited", "labeled", "unlabeled", "synchronize", "opened"):
            self.assertIn(t, text)
        self.assertIn("PR_BODY: ${{ github.event.pull_request.body }}", text)
        self.assertFalse([l for l in run_block_lines(text) if "${{" in l], "正文只能经 env 传入，不能插值进脚本")

    def test_pr_body_judged_by_base_branch_program(self):
        text = self.read(".github/workflows/pr-body.yml")
        self.assertIn("ref: ${{ github.base_ref }}", text)
        self.assertIn("path: base", text)
        self.assertIn("path: pr", text)
        self.assertIn("python base/harness/bin/hx.py check pr --repo pr", text)
        self.assertEqual(text.count("persist-credentials: false"), 2)

    def test_pre_push_clears_injected_git_location_before_tests(self):
        text = self.read(".githooks/pre-push")
        unset = next(l for l in text.splitlines() if l.startswith("unset "))
        for k in core.GIT_LOCATION_ENV:
            self.assertIn(k, unset.split(), k)
        self.assertLess(text.index("unset GIT_DIR"), text.index("run harness-test"))

    def test_workflows_declare_least_permissions(self):
        for f in sorted((ROOT / ".github" / "workflows").glob("*.yml")):
            text = f.read_text(encoding="utf-8")
            self.assertIn("\npermissions:\n  contents: read\n", text, f.name)

    def test_agent_docs_make_review_trigger_mechanical(self):
        for rel in ("AGENTS.md", "CLAUDE.md", "docs/runbooks/multi-agent.md"):
            text = self.read(rel)
            self.assertIn("hx.py review-needed", text, rel)
            self.assertNotIn("按需调用 reviewer", text, rel)
        self.assertIn("--body-file", self.read("AGENTS.md"))


if __name__ == "__main__":
    unittest.main()
