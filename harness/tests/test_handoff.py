"""git 即交接自测：启动简报、Stop 只拦未提交的已跟踪改动、子代理与防死循环、双 CLI 钩子 I/O。"""
from __future__ import annotations

import atexit
from concurrent.futures import ThreadPoolExecutor
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(ROOT / "harness" / "bin"))
sys.path.insert(0, str(ROOT / "harness" / "hooks"))

import hook  # noqa: E402
from git_env import IsolatedGitTestCase, clone_empty_git_repo, isolated_git_env  # noqa: E402
from lib import core, handoff  # noqa: E402

HOOK = ROOT / "harness" / "hooks" / "hook.py"
POLICY = core.load_policy()
REAL_PR_LABEL = handoff.pr_label


def git_run(repo: Path, *args: str) -> subprocess.CompletedProcess:
    return subprocess.run(["git", *args], cwd=repo, check=True, capture_output=True, text=True, encoding="utf-8")


def init_temp_repo(tmp: str) -> Path:
    repo = clone_empty_git_repo(Path(tmp))
    (repo / ".gitignore").write_text(".handoffs/\n", encoding="utf-8")
    specs = repo / "docs" / "specs"
    specs.mkdir(parents=True)
    rows = [("T-001", "骨架", "done"), ("T-005", "双栏UI", "todo"), ("T-004", "微内核", "doing"),
            ("T-006", "设置", "blocked"), ("T-007", "存储", "todo")]
    for tid, _, status in rows:
        (specs / f"{tid}.md").write_text(f"---\nstatus: {status}\nupdated: 2026-12-05\n---\n", encoding="utf-8")
    (specs / "README.md").write_text(
        "| 任务 | 规格 | 风险 | 依赖 |\n|---|---|---|---|\n"
        + "".join(f"| {tid} | [{title}]({tid}.md) | low | - |\n" for tid, title, _ in rows), encoding="utf-8")
    (repo / "README.md").write_text("init\n", encoding="utf-8")
    git_run(repo, "add", ".")
    git_run(repo, "commit", "-m", "chore: 初始化测试仓库")
    return repo


def run_hook(cli: str, event: str, payload: dict) -> subprocess.CompletedProcess:
    env = {**os.environ, "PYTHONDONTWRITEBYTECODE": "1", "HX_NO_GH": "1"}
    return subprocess.run([sys.executable, str(HOOK), "--cli", cli, "--event", event], input=json.dumps(payload),
                          capture_output=True, text=True, encoding="utf-8", env=env, cwd=ROOT, timeout=60)


def touch_later(path: Path, seconds: float) -> None:
    os.utime(path, (time.time() + seconds, time.time() + seconds))


_TEMPLATE_TMP: tempfile.TemporaryDirectory[str] | None = None
_TEMPLATE_REPO: Path | None = None


def _cleanup_template_repo() -> None:
    global _TEMPLATE_TMP, _TEMPLATE_REPO
    if _TEMPLATE_TMP is not None:
        _TEMPLATE_TMP.cleanup()
        _TEMPLATE_TMP = None
        _TEMPLATE_REPO = None


def _template_repo() -> Path:
    """跨测试模块只初始化一次模板 git 仓库，各用例通过 copytree 隔离复本，避免重复拉起 git 进程。"""
    global _TEMPLATE_TMP, _TEMPLATE_REPO
    if _TEMPLATE_REPO is None or not _TEMPLATE_REPO.is_dir():
        _TEMPLATE_TMP = tempfile.TemporaryDirectory()
        atexit.register(_cleanup_template_repo)
        with isolated_git_env():
            _TEMPLATE_REPO = init_temp_repo(_TEMPLATE_TMP.name)
    return _TEMPLATE_REPO


class RepoTestCase(IsolatedGitTestCase):
    def setUp(self) -> None:
        super().setUp()
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.repo = Path(tmp.name) / "repo"
        shutil.copytree(_template_repo(), self.repo)
        for p in (mock.patch.object(core, "ROOT", self.repo), mock.patch.object(handoff, "pr_label", lambda _b: "")):
            p.start()
            self.addCleanup(p.stop)

    def write_handoff(self, branch: str, text: str = "# 交接\n- 下一步：接 UI\n") -> Path:
        hf = self.repo / ".handoffs" / f"{handoff.branch_slug(branch)}.md"
        hf.parent.mkdir(exist_ok=True)
        hf.write_text(text, encoding="utf-8")
        return hf


class BranchSlugTest(unittest.TestCase):
    def test_branch_slug_mapping_and_safety(self):
        self.assertEqual(handoff.branch_slug("task/T-004-runtime"), "task__T-004-runtime")
        self.assertEqual(handoff.branch_slug("feat/a/b c:d"), "feat__a__b-c-d")
        self.assertNotIn("/", handoff.branch_slug("..evil/path"))
        self.assertFalse(handoff.branch_slug("..evil/path").startswith("."))
        self.assertEqual(handoff.branch_slug(""), "HEAD")


class BriefTest(RepoTestCase):
    def test_main_brief_lists_recent_commits_and_first_three_pending_tasks_in_table_order(self):
        brief = handoff.build_brief(POLICY)
        self.assertIn("分支：main", brief)
        self.assertIn("未提交的已跟踪改动：0 个", brief)
        self.assertIn("chore: 初始化测试仓库", brief)
        pending = [line for line in brief.splitlines() if line.startswith("- T-")]
        self.assertEqual([line.split()[1] for line in pending], ["T-005", "T-004", "T-006"])
        self.assertNotIn("T-001", brief)
        self.assertNotIn("## 交接", brief)
        self.assertEqual(REAL_PR_LABEL("main"), "")
        with mock.patch.dict(os.environ, {"HX_NO_GH": "1"}):
            self.assertEqual(REAL_PR_LABEL("task/T-004"), "")

    def test_feature_branch_brief_shows_branch_commits_current_task_and_whole_handoff(self):
        git_run(self.repo, "checkout", "-b", "task/T-004-core")
        (self.repo / "a.txt").write_text("a\n", encoding="utf-8")
        git_run(self.repo, "add", "a.txt")
        git_run(self.repo, "commit", "-m", "feat(core): 加入 a")
        (self.repo / "README.md").write_text("改了\n", encoding="utf-8")
        self.write_handoff("task/T-004-core", "# 交接\n- 卡点：等人类定 Schema\n- 下一步：接 UI\n")
        with mock.patch.object(core, "base_ref", return_value=git_run(self.repo, "rev-parse", "main").stdout.strip()):
            brief = handoff.build_brief(POLICY)
        self.assertNotIn("初始化测试仓库", brief)
        for want in ("本分支相对 main 的最近提交", "feat(core): 加入 a", "当前任务：T-004 [doing] 微内核",
                     "未提交的已跟踪改动：1 个", "## 交接（.handoffs/task__T-004-core.md）", "卡点：等人类定 Schema",
                     "下一步：接 UI"):
            self.assertIn(want, brief)

    def test_clean_tree_skips_handoff_older_than_head_commit_but_keeps_fresh_or_dirty(self):
        hf = self.write_handoff("main", "# 交接：main\n- 过期内容：旧分支残留\n")
        # 干净工作区 + 交接早于 HEAD 提交时间：不注入过期交接正文
        touch_later(hf, -120)
        brief_stale = handoff.build_brief(POLICY)
        self.assertNotIn("## 交接", brief_stale)
        self.assertNotIn("旧分支残留", brief_stale)
        # 工作区有未提交已跟踪改动时，即使交接较旧仍照常展示供续作参考
        (self.repo / "README.md").write_text("半成品\n", encoding="utf-8")
        brief_dirty = handoff.build_brief(POLICY)
        self.assertIn("## 交接（.handoffs/main.md）", brief_dirty)
        self.assertIn("旧分支残留", brief_dirty)
        # 提交后工作区恢复干净，此时与 HEAD 同秒或晚于 HEAD 的交接仍应展示
        git_run(self.repo, "commit", "-am", "chore: 提交半成品")
        head_ts = handoff._head_commit_ts()
        self.assertIsNotNone(head_ts)
        os.utime(hf, (head_ts, head_ts))
        self.assertIn("## 交接（.handoffs/main.md）", handoff.build_brief(POLICY))
        touch_later(hf, 60)
        brief_fresh = handoff.build_brief(POLICY)
        self.assertIn("## 交接（.handoffs/main.md）", brief_fresh)
        self.assertIn("旧分支残留", brief_fresh)
        # git 报错或非数值时间戳时 _head_commit_ts 返回 None，且无提交空仓库保守展示交接
        for fake in (subprocess.CompletedProcess(["git"], 128, "", "bad"), subprocess.CompletedProcess(["git"], 0, "invalid\n", "")):
            with mock.patch.object(core, "git", return_value=fake):
                self.assertIsNone(handoff._head_commit_ts())
        with tempfile.TemporaryDirectory() as empty_tmp:
            empty_repo = clone_empty_git_repo(Path(empty_tmp))
            empty_hf = empty_repo / ".handoffs" / "main.md"
            empty_hf.parent.mkdir()
            empty_hf.write_text("# 交接\n- 空仓库草稿\n", encoding="utf-8")
            touch_later(empty_hf, -120)
            with mock.patch.object(core, "ROOT", empty_repo):
                self.assertIsNone(handoff._head_commit_ts())
                brief_empty = handoff.build_brief(POLICY)
            self.assertIn("## 交接（.handoffs/main.md）", brief_empty)
            self.assertIn("空仓库草稿", brief_empty)
        # stat 或读取交接文件触发 OSError 时安全跳过交接段，不中断简报
        real_stat, real_read = Path.stat, Path.read_text
        stat_calls = 0
        read_called = False

        def fail_second_stat(p: Path, *a, **kw):
            nonlocal stat_calls
            if p == hf:
                stat_calls += 1
                if stat_calls >= 2:  # 第 1 次由 is_file() 触发，第 2 次命中 mtime 读取
                    raise OSError("gone")
            return real_stat(p, *a, **kw)

        def fail_hf_read(p: Path, *a, **kw):
            nonlocal read_called
            if p == hf:
                read_called = True
                raise OSError("denied")
            return real_read(p, *a, **kw)

        with mock.patch.object(handoff, "dirty_files", return_value=[]), \
                mock.patch.object(handoff, "_head_commit_ts", return_value=head_ts), \
                mock.patch.object(core, "git", return_value=subprocess.CompletedProcess(["git"], 0, "", "")):
            with mock.patch.object(Path, "stat", fail_second_stat):
                self.assertNotIn("## 交接", handoff.build_brief(POLICY))
            self.assertGreaterEqual(stat_calls, 2)
            with mock.patch.object(Path, "read_text", fail_hf_read):
                self.assertNotIn("## 交接", handoff.build_brief(POLICY))
            self.assertTrue(read_called)

    def test_brief_surfaces_prefetch_path_for_current_and_pending_tasks_across_worktrees(self):
        # 非法任务号拒绝返回路径，防止路径穿越
        for bad in ("", "../T-004", "T-abc", "T-004/extra"):
            self.assertIsNone(handoff.prefetch_path(bad))

        pf_dir = self.repo / ".git" / "hx-prefetch"
        pf_dir.mkdir(parents=True)
        for tid in ("T-001", "T-004", "T-005"):
            (pf_dir / f"{tid}.md").write_text(f"# {tid} 调研\n", encoding="utf-8")

        # 主检出简报在未完成任务列表中标注 [已预取: ...]，已完成 T-001 不出现
        brief_main = handoff.build_brief(POLICY)
        self.assertIn("T-005 [todo]", brief_main)
        self.assertIn("[已预取:", brief_main)
        self.assertIn("hx-prefetch/T-005.md", brief_main)
        self.assertIn("hx-prefetch/T-004.md", brief_main)
        self.assertNotIn("hx-prefetch/T-001.md", brief_main)

        # linked worktree 经共享 common_dir 自动感知主检出写入的预取调研
        wt = self.repo.parent / "wt-t004"
        git_run(self.repo, "worktree", "add", "-b", "task/T-004-core", str(wt))
        with mock.patch.object(core, "ROOT", wt):
            brief_wt = handoff.build_brief(POLICY)
        self.assertIn("当前任务：T-004 [doing] 微内核", brief_wt)
        self.assertIn("预取调研：", brief_wt)
        self.assertIn("hx-prefetch/T-004.md", brief_wt)


class StopCheckTest(RepoTestCase):
    def test_clean_tree_and_untracked_only_pass(self):
        self.assertEqual(handoff.stop_check(POLICY), (True, ""))
        (self.repo / "new.txt").write_text("草稿\n", encoding="utf-8")
        self.assertEqual(handoff.stop_check(POLICY), (True, ""))

    def test_tracked_change_blocks_until_committed_or_handoff_is_newer(self):
        git_run(self.repo, "checkout", "-b", "task/T-005")
        readme = self.repo / "README.md"
        readme.write_text("半成品\n", encoding="utf-8")
        ok, reason = handoff.stop_check(POLICY)
        self.assertFalse(ok)
        for want in ("[hx-handoff]", ".handoffs/task__T-005.md", "WIP"):
            self.assertIn(want, reason)
        hf = self.write_handoff("task/T-005")
        touch_later(hf, 5)
        self.assertEqual(handoff.stop_check(POLICY), (True, ""))
        touch_later(readme, 10)  # 写完交接后又改了文件：交接已过期
        self.assertFalse(handoff.stop_check(POLICY)[0])
        git_run(self.repo, "commit", "-am", "chore(wip): T-005 半成品")
        self.assertEqual(handoff.stop_check(POLICY), (True, ""))

    def test_staged_rename_and_deletion_count_and_main_hint_says_branch_first(self):
        git_run(self.repo, "mv", "README.md", "README2.md")
        self.assertEqual(handoff.dirty_files(), ["README2.md"])
        git_run(self.repo, "rm", "-q", "docs/specs/T-001.md")
        ok, reason = handoff.stop_check(POLICY)
        self.assertFalse(ok)
        self.assertIn("2 个", reason)
        self.assertIn("先拉任务分支", reason)

    def test_deletions_only_still_block_a_stale_handoff(self):
        git_run(self.repo, "checkout", "-b", "task/T-005")
        hf = self.write_handoff("task/T-005")
        touch_later(hf, -30)  # 上一个会话留下的旧交接
        for delete in (lambda: (self.repo / "README.md").unlink(), lambda: shutil.rmtree(self.repo / "docs" / "specs")):
            delete()
            self.assertFalse(handoff.stop_check(POLICY)[0])
            touch_later(hf, 5)  # 重写交接后放行
            self.assertEqual(handoff.stop_check(POLICY), (True, ""))
            touch_later(hf, -30)


class HookTest(RepoTestCase):
    def test_session_start_and_stop_io_shapes_for_both_clis(self):
        # 子进程只验证与仓库状态无关的 I/O 协议，并行拉起减少 Windows 进程启动开销；拦截判定在进程内验证
        io_jobs = (
            ("claude", "session_start", {}),
            ("agy", "session_start", {}),
            ("claude", "stop", {"stop_hook_active": True}),
            ("agy", "stop", {"continuationActive": True}),
        )
        with ThreadPoolExecutor(max_workers=4) as pool:
            r_cs, r_as, r, r_astop = list(pool.map(lambda j: run_hook(*j), io_jobs))
        c = json.loads(r_cs.stdout)
        self.assertIn("[会话启动简报]", c["hookSpecificOutput"]["additionalContext"])
        a = json.loads(r_as.stdout)
        self.assertIn("[会话启动简报]", a["injectSteps"][0]["systemMessage"]["systemMessage"])
        self.assertEqual((r.returncode, r.stdout, r.stderr), (0, "", ""))
        self.assertEqual(json.loads(r_astop.stdout), {"decision": "allow"})
        self.assertIsNone(hook.on_stop("claude", {}, POLICY))
        (self.repo / "README.md").write_text("改\n", encoding="utf-8")
        self.assertEqual(hook.on_stop("claude", {}, POLICY)["decision"], "block")
        self.assertEqual(hook.on_stop("agy", {}, POLICY)["decision"], "continue")
        self.assertIsNone(hook.on_stop("claude", {"stop_hook_active": True}, POLICY))

    def test_session_root_binds_worktree_of_same_repo_only(self):
        wt = self.repo.parent / f"{self.repo.name}-wt"
        git_run(self.repo, "worktree", "add", "-b", "task/T-004", str(wt), "main")
        for cli, p in (("claude", {"cwd": str(wt)}), ("agy", {"workspacePaths": [str(wt)]})):
            with mock.patch.object(core, "ROOT", self.repo):
                hook.bind_session_root(cli, p)
                self.assertEqual(Path(core.ROOT).resolve(), wt.resolve())
        with tempfile.TemporaryDirectory() as other, mock.patch.object(core, "ROOT", self.repo):
            for cli, p in (("claude", {"cwd": other}), ("agy", {"workspacePaths": [str(wt), str(self.repo)]})):
                hook.bind_session_root(cli, p)
                self.assertEqual(Path(core.ROOT).resolve(), self.repo.resolve())


class HookDispatchTest(unittest.TestCase):
    def test_subagents_get_no_brief_and_are_never_blocked(self):
        with tempfile.TemporaryDirectory() as tmp, \
                mock.patch.object(handoff, "build_brief", return_value="[会话启动简报] 分支：main"), \
                mock.patch.object(handoff, "stop_check", return_value=(False, "[hx-handoff] 有未提交改动")):
            sub = Path(tmp) / "sub.jsonl"
            sub.write_text(json.dumps({"type": "SYSTEM_MESSAGE", "content": "[Message] sender=parent"}) + "\n{bad\n",
                           encoding="utf-8")
            main = Path(tmp) / "main.jsonl"
            main.write_text(json.dumps({"type": "USER_INPUT", "content": "开始"}) + "\n", encoding="utf-8")
            self.assertIsNone(hook.on_session_start("claude", {"agent_type": "reviewer"}, POLICY))
            for p in ({"isSubagent": True}, {"agentType": "reviewer"}, {"parentConversationId": "c1"},
                      {"transcriptPath": str(sub)}, {"conversationId": "s", "lastUserInput": ""}):
                self.assertEqual(hook.on_session_start("agy", p, POLICY), {}, p)
                self.assertEqual(hook.on_stop("agy", p, POLICY), {"decision": "allow"}, p)
            agy_sample = Path(__file__).resolve().parent / "fixtures" / "agy_transcript_sample.jsonl"  # 真实日志脱敏
            for p in ({"transcriptPath": str(main)}, {"transcriptPath": str(agy_sample)},
                      {"conversationId": "m", "lastUserInput": "帮我看看"}, {}):
                self.assertIn("injectSteps", hook.on_session_start("agy", p, POLICY), p)
                self.assertEqual(hook.on_stop("agy", p, POLICY)["decision"], "continue", p)

    def test_stop_loop_breakers_and_abnormal_termination_allow(self):
        with mock.patch.object(handoff, "stop_check", return_value=(False, "[hx-handoff] 有未提交改动")):
            for p in ({"continuationActive": True}, {"fullyIdle": False}, {"terminationReason": "ERROR"}):
                self.assertEqual(hook.on_stop("agy", p, POLICY), {"decision": "allow"}, p)
            with tempfile.TemporaryDirectory() as tmp:
                t = Path(tmp) / "t.jsonl"
                steps = [{"type": "USER_INPUT"}, {"type": "SYSTEM_MESSAGE", "content": "[hx-handoff] 有未提交改动"}]
                t.write_text("\n".join(json.dumps(s) for s in steps), encoding="utf-8")
                self.assertEqual(hook.on_stop("agy", {"transcriptPath": str(t)}, POLICY), {"decision": "allow"})
                t.write_text("\n".join(json.dumps(s) for s in [*steps, {"type": "USER_INPUT"}]), encoding="utf-8")
                self.assertEqual(hook.on_stop("agy", {"transcriptPath": str(t)}, POLICY)["decision"], "continue")
                # 子代理回执里引用拦截原因不算“本轮已拦”
                quoted = [{"type": "USER_INPUT"}, {"type": "SYSTEM_MESSAGE", "content": "[Message] sender=reviewer [hx-handoff] x"}]
                t.write_text("\n".join(json.dumps(s) for s in quoted), encoding="utf-8")
                self.assertEqual(hook.on_stop("agy", {"transcriptPath": str(t)}, POLICY)["decision"], "continue")
                # Antigravity 实际写入日志的拦截消息格式，以及包装形式，都算本轮已拦
                for content in ("前言\n<SYSTEM_MESSAGE>\n[hx-handoff] 有未提交改动",
                                "Stop hook blocked termination: [hx-handoff] 有未提交改动"):
                    t.write_text("\n".join(json.dumps(s) for s in [quoted[0], {"type": "SYSTEM_MESSAGE", "content": content}]),
                                 encoding="utf-8")
                    self.assertEqual(hook.on_stop("agy", {"transcriptPath": str(t)}, POLICY), {"decision": "allow"}, content)
                relayed = {"type": "SYSTEM_MESSAGE", "content": "[Message] sender=reviewer Stop hook blocked termination: x"}
                t.write_text("\n".join(json.dumps(s) for s in [quoted[0], relayed]), encoding="utf-8")
                self.assertEqual(hook.on_stop("agy", {"transcriptPath": str(t)}, POLICY)["decision"], "continue")


if __name__ == "__main__":
    import unittest
    unittest.main()
