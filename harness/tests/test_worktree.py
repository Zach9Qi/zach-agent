"""hx worktree 子命令自测：多会话并行 worktree 创建、列举、安全防呆与清理。"""
from __future__ import annotations

import contextlib
import io
import os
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
from git_env import IsolatedGitTestCase, isolated_git_env  # noqa: E402
from lib import core  # noqa: E402


def git_run(repo: Path, *args: str) -> subprocess.CompletedProcess:
    return subprocess.run(
        ["git", *args], cwd=repo, check=True, capture_output=True, text=True, encoding="utf-8",
    )


def init_repo(root: Path) -> Path:
    repo = root / "zach-agent"
    repo.mkdir()
    git_run(repo, "init", "-b", "main")
    git_run(repo, "config", "user.name", "Test")
    git_run(repo, "config", "user.email", "test@example.com")
    (repo / "README.md").write_text("init\n", encoding="utf-8")
    git_run(repo, "add", ".")
    git_run(repo, "commit", "-m", "chore: 初始化测试仓库")
    return repo


class WorktreeCliTest(IsolatedGitTestCase):
    def test_add_list_remove_lifecycle_and_nested_call_uses_main_parent(self):
        with tempfile.TemporaryDirectory() as tmp:
            base_dir = Path(tmp).resolve()
            repo = init_repo(base_dir)
            wt_root = base_dir / "zach-agent-wt"

            with mock.patch.object(core, "ROOT", repo):
                buf = io.StringIO()
                with contextlib.redirect_stdout(buf):
                    rc = hx.main(["worktree", "add", "task/T-011-keychain"])
                self.assertEqual(rc, 0, buf.getvalue())
                wt1 = wt_root / "task__T-011-keychain"
                self.assertTrue(wt1.is_dir())
                self.assertEqual(git_run(wt1, "rev-parse", "--abbrev-ref", "HEAD").stdout.strip(), "task/T-011-keychain")

                # 在已有 worktree 内再次调用 add，应仍落在主仓库同级 <repo>-wt/，不会嵌套
                with mock.patch.object(core, "ROOT", wt1):
                    buf2 = io.StringIO()
                    with contextlib.redirect_stdout(buf2):
                        rc2 = hx.main(["worktree", "add", "task/T-014-openai-chat"])
                    self.assertEqual(rc2, 0, buf2.getvalue())
                wt2 = wt_root / "task__T-014-openai-chat"
                self.assertTrue(wt2.is_dir())
                self.assertFalse((wt_root / "task__T-011-keychain-wt").exists())

                # list 应列出主工作区与两个并行 worktree
                buf_list = io.StringIO()
                with contextlib.redirect_stdout(buf_list):
                    self.assertEqual(hx.main(["worktree", "list"]), 0)
                out_list = buf_list.getvalue()
                self.assertIn("main", out_list)
                self.assertIn("task/T-011-keychain", out_list)
                self.assertIn("task/T-014-openai-chat", out_list)

                # remove 按分支名移除
                buf_rm = io.StringIO()
                with contextlib.redirect_stdout(buf_rm):
                    self.assertEqual(hx.main(["worktree", "remove", "task/T-011-keychain"]), 0)
                self.assertFalse(wt1.exists())

                # remove 按路径移除
                buf_rm2 = io.StringIO()
                with contextlib.redirect_stdout(buf_rm2):
                    self.assertEqual(hx.main(["worktree", "remove", str(wt2)]), 0)
                self.assertFalse(wt2.exists())

    def test_guards_reject_main_branch_duplicate_dir_and_removing_primary(self):
        with tempfile.TemporaryDirectory() as tmp:
            base_dir = Path(tmp).resolve()
            repo = init_repo(base_dir)
            with mock.patch.object(core, "ROOT", repo):
                for bad in ("main", "master", "bad..name"):
                    err = io.StringIO()
                    with contextlib.redirect_stderr(err):
                        rc = hx.main(["worktree", "add", bad])
                    self.assertNotEqual(rc, 0, bad)

                # 禁止移除主工作区（含主工作区切到特性分支后按路径或按分支名移除）
                err_rm = io.StringIO()
                with contextlib.redirect_stderr(err_rm):
                    rc_rm = hx.main(["worktree", "remove", "main"])
                self.assertNotEqual(rc_rm, 0)
                self.assertTrue(repo.is_dir())

                git_run(repo, "checkout", "-b", "feat/primary-active")
                for target in (str(repo), "feat/primary-active"):
                    err_primary = io.StringIO()
                    with contextlib.redirect_stderr(err_primary):
                        rc_primary = hx.main(["worktree", "remove", target])
                    self.assertNotEqual(rc_primary, 0, target)
                self.assertTrue(repo.is_dir())
                git_run(repo, "checkout", "main")

                # 空目标与不存在目标返回非 0
                for missing in ("", "task/not-exist"):
                    err_miss = io.StringIO()
                    with contextlib.redirect_stderr(err_miss):
                        rc_miss = hx.main(["worktree", "remove", missing])
                    self.assertNotEqual(rc_miss, 0, missing)

                # 目标目录已存在时拒绝覆盖
                existing = base_dir / "zach-agent-wt" / "task__T-020-approval"
                existing.mkdir(parents=True)
                err_dup = io.StringIO()
                with contextlib.redirect_stderr(err_dup):
                    rc_dup = hx.main(["worktree", "add", "task/T-020-approval"])
                self.assertNotEqual(rc_dup, 0)

    def test_add_supports_custom_base_path_and_force_remove_dirty_worktree(self):
        with tempfile.TemporaryDirectory() as tmp:
            base_dir = Path(tmp).resolve()
            repo = init_repo(base_dir)
            first_sha = git_run(repo, "rev-parse", "HEAD").stdout.strip()
            (repo / "README.md").write_text("v2\n", encoding="utf-8")
            git_run(repo, "add", "README.md")
            git_run(repo, "commit", "-m", "docs: 第二次提交")

            custom_dest = base_dir / "custom-wt-dir"
            with mock.patch.object(core, "ROOT", repo):
                with contextlib.redirect_stdout(io.StringIO()):
                    rc = hx.main(["worktree", "add", "task/T-016-sqlite", "--base", first_sha, "--path", str(custom_dest)])
                self.assertEqual(rc, 0)
                self.assertTrue(custom_dest.is_dir())
                self.assertEqual(git_run(custom_dest, "rev-parse", "HEAD").stdout.strip(), first_sha)

                # 脏工作区不带 --force 应拒绝移除，带 --force 应成功移除
                (custom_dest / "README.md").write_text("dirty\n", encoding="utf-8")
                with contextlib.redirect_stderr(io.StringIO()):
                    rc_dirty = hx.main(["worktree", "remove", "task/T-016-sqlite"])
                self.assertNotEqual(rc_dirty, 0)
                self.assertTrue(custom_dest.is_dir())

                with contextlib.redirect_stdout(io.StringIO()):
                    rc_force = hx.main(["worktree", "remove", "task/T-016-sqlite", "--force"])
                self.assertEqual(rc_force, 0)
                self.assertFalse(custom_dest.exists())

    def test_add_attaches_existing_local_branch_without_recreating(self):
        with tempfile.TemporaryDirectory() as tmp:
            base_dir = Path(tmp).resolve()
            repo = init_repo(base_dir)
            git_run(repo, "branch", "task/T-015-responses")
            with mock.patch.object(core, "ROOT", repo):
                buf = io.StringIO()
                with contextlib.redirect_stdout(buf):
                    rc = hx.main(["worktree", "add", "task/T-015-responses"])
                self.assertEqual(rc, 0, buf.getvalue())
                wt = base_dir / "zach-agent-wt" / "task__T-015-responses"
                self.assertTrue(wt.is_dir())
                self.assertEqual(git_run(wt, "rev-parse", "--abbrev-ref", "HEAD").stdout.strip(), "task/T-015-responses")
                # 清理避免 Windows 临时目录句柄占用
                with contextlib.redirect_stdout(io.StringIO()):
                    self.assertEqual(hx.main(["worktree", "remove", "task/T-015-responses"]), 0)

    def test_remove_matches_detached_worktree_by_branch_name_or_slug(self):
        """gh pr merge --delete-branch 使 worktree 脱钩/删分支后，按原分支名或目录 slug 仍可移除。"""
        with tempfile.TemporaryDirectory() as tmp:
            base_dir = Path(tmp).resolve()
            repo = init_repo(base_dir)
            with mock.patch.object(core, "ROOT", repo):
                with contextlib.redirect_stdout(io.StringIO()):
                    self.assertEqual(hx.main(["worktree", "add", "task/T-027-tool-fs"]), 0)
                    self.assertEqual(hx.main(["worktree", "add", "task/T-032-tool-ui"]), 0)
                wt1 = base_dir / "zach-agent-wt" / "task__T-027-tool-fs"
                wt2 = base_dir / "zach-agent-wt" / "task__T-032-tool-ui"
                # 模拟合并删分支：worktree 切到 detached HEAD 并删除本地分支
                git_run(wt1, "checkout", "--detach", "HEAD")
                git_run(repo, "branch", "-D", "task/T-027-tool-fs")
                git_run(wt2, "checkout", "--detach", "HEAD")
                git_run(repo, "branch", "-D", "task/T-032-tool-ui")

                buf1, buf2 = io.StringIO(), io.StringIO()
                with contextlib.redirect_stdout(buf1):
                    self.assertEqual(hx.main(["worktree", "remove", "task/T-027-tool-fs"]), 0, buf1.getvalue())
                self.assertFalse(wt1.exists())

                with contextlib.redirect_stdout(buf2):
                    self.assertEqual(hx.main(["worktree", "remove", "task__T-032-tool-ui"]), 0, buf2.getvalue())
                self.assertFalse(wt2.exists())

                # 即使目录名与 slug 相同，仍禁止按 slug 移除主工作区
                err_main = io.StringIO()
                with contextlib.redirect_stderr(err_main):
                    self.assertNotEqual(hx.main(["worktree", "remove", repo.name]), 0)
                self.assertTrue(repo.is_dir())

    def test_isolated_git_env_shields_outer_git_dir_from_temp_repo_fixtures(self):
        with tempfile.TemporaryDirectory() as tmp:
            base_dir = Path(tmp).resolve()
            outer = base_dir / "outer-repo"
            outer.mkdir()
            git_run(outer, "init", "-b", "main")
            git_run(outer, "config", "user.name", "OuterUser")
            git_run(outer, "config", "user.email", "outer@example.com")
            outer_git = outer / ".git"
            outer_cfg_before = (outer_git / "config").read_text(encoding="utf-8")

            leaked = {
                "GIT_DIR": str(outer_git),
                "GIT_WORK_TREE": str(outer),
                "GIT_INDEX_FILE": str(outer_git / "index"),
                "GIT_COMMON_DIR": str(outer_git),
            }
            with mock.patch.dict(os.environ, leaked):
                with isolated_git_env():
                    inner_root = base_dir / "inner-sandbox"
                    inner_root.mkdir()
                    inner = init_repo(inner_root)
                    with mock.patch.object(core, "ROOT", inner):
                        top = core.git("rev-parse", "--show-toplevel").stdout.strip()
                    self.assertEqual(Path(top).resolve(), inner.resolve())

            outer_cfg_after = (outer_git / "config").read_text(encoding="utf-8")
            self.assertEqual(outer_cfg_after, outer_cfg_before)
            self.assertNotIn("bare = true", outer_cfg_after)
            self.assertNotIn("user.name = Test", outer_cfg_after)
            self.assertEqual(git_run(outer, "config", "--local", "user.name").stdout.strip(), "OuterUser")


if __name__ == "__main__":
    unittest.main()
