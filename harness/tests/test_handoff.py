"""按分支隔离的会话交接闭环自测：slug、简报聚合、多分支隔离、轻量 Stop 判定、清理与双 CLI 钩子 I/O。"""
from __future__ import annotations

import contextlib
import io
import json
import os
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "harness" / "bin"))
sys.path.insert(0, str(ROOT / "harness" / "hooks"))

import hx  # noqa: E402
from lib import core, handoff  # noqa: E402

HOOK = ROOT / "harness" / "hooks" / "hook.py"
POLICY = core.load_policy()


def git_run(repo: Path, *args: str, env: dict | None = None) -> subprocess.CompletedProcess:
    full_env = {**os.environ, **(env or {})}
    return subprocess.run(
        ["git", *args], cwd=repo, check=True, capture_output=True, text=True, encoding="utf-8", env=full_env,
    )


def init_temp_repo(tmp: str) -> Path:
    repo = Path(tmp)
    git_run(repo, "init", "-b", "main")
    git_run(repo, "config", "user.name", "Test")
    git_run(repo, "config", "user.email", "test@example.com")
    (repo / ".gitignore").write_text(".handoffs/\n", encoding="utf-8")
    (repo / "docs" / "specs").mkdir(parents=True)
    (repo / "docs" / "exec-plans" / "active").mkdir(parents=True)
    (repo / "docs" / "specs" / "README.md").write_text(
        "---\nstatus: active\nupdated: 2026-11-30\n---\n\n"
        "| 任务 | 规格 | 状态 | 风险 | 依赖 |\n"
        "|---|---|---|---|---|\n"
        "| T-001 | [骨架](T-001.md) | done | low | - |\n"
        "| T-004 | [微内核](T-004.md) | doing | medium | T-001 |\n"
        "| T-005 | [双栏UI](T-005.md) | todo | low | T-004 |\n",
        encoding="utf-8",
    )
    (repo / "docs" / "exec-plans" / "active" / "M1-plan.md").write_text(
        "---\nstatus: active\nupdated: 2026-11-30\n---\n\n# M1 桌面助手执行计划\n",
        encoding="utf-8",
    )
    (repo / "README.md").write_text("init\n", encoding="utf-8")
    git_run(repo, "add", ".")
    git_run(repo, "commit", "-m", "chore: 初始化测试仓库")
    return repo


def run_hook(cli: str, event: str, payload: dict) -> subprocess.CompletedProcess:
    env = {**os.environ, "PYTHONDONTWRITEBYTECODE": "1"}
    return subprocess.run(
        [sys.executable, str(HOOK), "--cli", cli, "--event", event],
        input=json.dumps(payload), capture_output=True, text=True, encoding="utf-8", env=env, cwd=ROOT, timeout=60,
    )


class BranchSlugTest(unittest.TestCase):
    def test_branch_slug_mapping_and_safety(self):
        self.assertEqual(handoff.branch_slug("main"), "main")
        self.assertEqual(handoff.branch_slug("task/T-004-runtime"), "task__T-004-runtime")
        self.assertEqual(handoff.branch_slug("feat/a/b c:d"), "feat__a__b-c-d")
        self.assertFalse(handoff.branch_slug("..evil/path").startswith("."))
        self.assertNotIn("/", handoff.branch_slug("..evil/path"))
        self.assertEqual(handoff.branch_slug(""), "HEAD")
        self.assertEqual(handoff.branch_slug("HEAD"), "HEAD")


class BriefAndMultiBranchTest(unittest.TestCase):
    def test_brief_aggregates_git_tasks_plans_and_parallel_branches(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_temp_repo(tmp)
            git_run(repo, "checkout", "-b", "task/T-004-runtime")
            git_run(repo, "checkout", "main")
            git_run(repo, "checkout", "-b", "task/T-005-ui")

            hdir = repo / ".handoffs"
            hdir.mkdir()
            (hdir / "task__T-004-runtime.md").write_text(
                "# 交接：task/T-004-runtime\n\n- 状态：进行中\n\n## 下一步\n1. 补齐中断测试\n",
                encoding="utf-8",
            )
            (hdir / "task__T-005-ui.md").write_text(
                "# 交接：task/T-005-ui\n\n- 状态：待审查\n\n## 当前进展\n- 完成双栏骨架\n\n## 下一步\n1. 跑 e2e 验收\n",
                encoding="utf-8",
            )
            (hdir / "task__T-999-deleted.md").write_text(
                "# 交接：task/T-999-deleted\n\n- 状态：已收尾\n", encoding="utf-8",
            )

            with mock.patch.object(core, "ROOT", repo):
                brief = handoff.build_brief(POLICY)

            self.assertIn("分支：task/T-005-ui", brief)
            self.assertIn("完成双栏骨架", brief)
            self.assertIn("T-004", brief)
            self.assertIn("T-005", brief)
            self.assertNotIn("- T-001", brief)
            self.assertIn("M1 桌面助手执行计划", brief)
            self.assertIn("task/T-004-runtime", brief)
            self.assertIn("补齐中断测试", brief)
            self.assertNotIn("T-999-deleted", brief)
            self.assertIn("--prune", brief)

    def test_prune_removes_only_deleted_branch_handoffs(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_temp_repo(tmp)
            git_run(repo, "checkout", "-b", "task/T-004-runtime")
            hdir = repo / ".handoffs"
            hdir.mkdir()
            active = hdir / "task__T-004-runtime.md"
            main_hf = hdir / "main.md"
            head_hf = hdir / "HEAD.md"
            stale = hdir / "task__T-003-gone.md"
            for p in (active, main_hf, head_hf, stale):
                p.write_text("# 交接\n", encoding="utf-8")

            with mock.patch.object(core, "ROOT", repo):
                removed = handoff.prune_stale(POLICY)

            self.assertEqual([p.name for p in removed], ["task__T-003-gone.md"])
            self.assertTrue(active.exists())
            self.assertTrue(main_hf.exists())
            self.assertTrue(head_hf.exists())
            self.assertFalse(stale.exists())


class StopCheckTest(unittest.TestCase):
    def test_clean_main_and_clean_new_branch_pass_silently(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_temp_repo(tmp)
            with mock.patch.object(core, "ROOT", repo):
                ok, reason = handoff.stop_check(POLICY)
                self.assertTrue(ok, reason)
                git_run(repo, "checkout", "-b", "task/T-004")
                ok2, reason2 = handoff.stop_check(POLICY)
                self.assertTrue(ok2, reason2)

    def test_dirty_workspace_requires_fresh_branch_handoff(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_temp_repo(tmp)
            git_run(repo, "checkout", "-b", "task/T-004")
            src = repo / "README.md"
            src.write_text("changed\n", encoding="utf-8")
            hf = repo / ".handoffs" / "task__T-004.md"

            with mock.patch.object(core, "ROOT", repo):
                ok, reason = handoff.stop_check(POLICY)
                self.assertFalse(ok)
                self.assertIn(".handoffs/task__T-004.md", reason)

                # 交接文件存在但比改动文件旧 -> 仍拦截
                hf.parent.mkdir(exist_ok=True)
                hf.write_text("# 交接：T-004\n", encoding="utf-8")
                old = src.stat().st_mtime - 10
                os.utime(hf, (old, old))
                ok_stale, reason_stale = handoff.stop_check(POLICY)
                self.assertFalse(ok_stale)
                self.assertIn(".handoffs/task__T-004.md", reason_stale)

                # 更新交接文件使其不早于改动文件 -> 放行
                fresh = src.stat().st_mtime + 2
                os.utime(hf, (fresh, fresh))
                ok_fresh, reason_fresh = handoff.stop_check(POLICY)
                self.assertTrue(ok_fresh, reason_fresh)

    def test_feature_branch_commit_ahead_requires_fresh_handoff(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_temp_repo(tmp)
            git_run(repo, "checkout", "-b", "task/T-004")
            (repo / "README.md").write_text("v2\n", encoding="utf-8")
            git_run(repo, "add", "README.md")
            git_run(repo, "commit", "-m", "feat: 新增实现")
            hf = repo / ".handoffs" / "task__T-004.md"

            with mock.patch.object(core, "ROOT", repo):
                ok, reason = handoff.stop_check(POLICY)
                self.assertFalse(ok)
                self.assertIn(".handoffs/task__T-004.md", reason)

                hf.parent.mkdir(exist_ok=True)
                hf.write_text("# 交接：T-004\n- 已提交\n", encoding="utf-8")
                future = time.time() + 5
                os.utime(hf, (future, future))
                ok2, reason2 = handoff.stop_check(POLICY)
                self.assertTrue(ok2, reason2)

    def test_oversized_handoff_is_blocked(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_temp_repo(tmp)
            hf = repo / ".handoffs" / "main.md"
            hf.parent.mkdir(exist_ok=True)
            hf.write_text("\n".join(f"- 行 {i}" for i in range(POLICY["handoff"]["max_lines"] + 5)), encoding="utf-8")
            with mock.patch.object(core, "ROOT", repo):
                ok, reason = handoff.stop_check(POLICY)
                self.assertFalse(ok)
                self.assertIn("超出预算", reason)

                hf.write_text("长" * (POLICY["handoff"]["max_chars"] + 20) + "\n", encoding="utf-8")
                ok_chars, reason_chars = handoff.stop_check(POLICY)
                self.assertFalse(ok_chars)
                self.assertIn("超出预算", reason_chars)

    def test_deleted_file_requires_handoff_and_handoff_dir_ignored_even_without_gitignore(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_temp_repo(tmp)
            (repo / ".gitignore").write_text("", encoding="utf-8")
            git_run(repo, "add", ".gitignore")
            git_run(repo, "commit", "-m", "chore: 清空忽略规则")
            hf = repo / ".handoffs" / "main.md"
            hf.parent.mkdir(exist_ok=True)
            hf.write_text("# 交接：main\n", encoding="utf-8")
            with mock.patch.object(core, "ROOT", repo):
                # 仅存在 .handoffs/ 未跟踪文件时不算业务改动
                ok_only_hf, reason_only_hf = handoff.stop_check(POLICY)
                self.assertTrue(ok_only_hf, reason_only_hf)

                # 删除受跟踪文件但交接文件比父目录旧 -> 拦截
                old = time.time() - 30
                os.utime(hf, (old, old))
                (repo / "README.md").unlink()
                ok_del, reason_del = handoff.stop_check(POLICY)
                self.assertFalse(ok_del)
                self.assertIn(".handoffs/main.md", reason_del)


class HookSessionAndStopIOTest(unittest.TestCase):
    def test_session_start_outputs_for_both_clis(self):
        r_claude = run_hook("claude", "session_start", {})
        self.assertEqual(r_claude.returncode, 0, r_claude.stderr)
        out_c = json.loads(r_claude.stdout)
        self.assertEqual(out_c["hookSpecificOutput"]["hookEventName"], "SessionStart")
        self.assertIn("[会话启动简报]", out_c["hookSpecificOutput"]["additionalContext"])

        r_agy = run_hook("agy", "session_start", {})
        self.assertEqual(r_agy.returncode, 0, r_agy.stderr)
        out_a = json.loads(r_agy.stdout)
        self.assertIn("[会话启动简报]", out_a["injectSteps"][0]["systemMessage"]["systemMessage"])

    def test_stop_anti_loop_flags_always_allow(self):
        r_claude = run_hook("claude", "stop", {"stop_hook_active": True})
        self.assertEqual((r_claude.returncode, r_claude.stdout, r_claude.stderr), (0, "", ""))

        r_agy = run_hook("agy", "stop", {"continuationActive": True, "terminationReason": "NO_TOOL_CALL"})
        self.assertEqual(r_agy.returncode, 0, r_agy.stderr)
        self.assertEqual(json.loads(r_agy.stdout)["decision"], "allow")

        r_err = run_hook("agy", "stop", {"continuationActive": False, "terminationReason": "ERROR"})
        self.assertEqual(json.loads(r_err.stdout)["decision"], "allow")

    def test_stop_block_shapes_for_both_clis(self):
        import hook  # noqa: E402
        with mock.patch.object(handoff, "stop_check", return_value=(False, "请更新交接")):
            out_c = hook.on_stop("claude", {}, POLICY)
            self.assertEqual(out_c, {"decision": "block", "reason": "请更新交接"})
            out_a = hook.on_stop("agy", {"terminationReason": "NO_TOOL_CALL"}, POLICY)
            self.assertEqual(out_a, {"decision": "continue", "reason": "请更新交接"})

    def test_hx_handoff_subcommand_runs_readonly(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_temp_repo(tmp)
            with mock.patch.object(core, "ROOT", repo):
                buf_path, buf_brief = io.StringIO(), io.StringIO()
                with contextlib.redirect_stdout(buf_path):
                    self.assertEqual(hx.main(["handoff", "--path"]), 0)
                with contextlib.redirect_stdout(buf_brief):
                    self.assertEqual(hx.main(["handoff"]), 0)
                self.assertEqual(buf_path.getvalue().strip(), ".handoffs/main.md")
                self.assertIn("[会话启动简报]", buf_brief.getvalue())
                self.assertFalse((repo / ".handoffs").exists())


if __name__ == "__main__":
    unittest.main()
