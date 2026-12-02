"""钩子按会话 cwd 定位工作区根与按本轮开始时间判定 Stop 的回归测试。"""
from __future__ import annotations

import contextlib
import io
import json
import os
import sys
import tempfile
import time
from datetime import datetime, timezone
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "harness" / "bin"))
sys.path.insert(0, str(ROOT / "harness" / "hooks"))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import hook  # noqa: E402
from git_env import IsolatedGitTestCase  # noqa: E402
from lib import core, handoff  # noqa: E402
from test_handoff import POLICY, git_run, init_temp_repo  # noqa: E402


def _iso(ts: float) -> str:
    return datetime.fromtimestamp(ts, tz=timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z")


def _backdated_repo(tmp: str, age: float = 3600) -> Path:
    """初始化测试仓库并把初始提交的作者/提交时间回拨 age 秒，避免被误判为本轮提交。"""
    repo = init_temp_repo(tmp)
    stamp = f"@{int(time.time() - age)} +0000"
    git_run(repo, "commit", "--amend", "--no-edit", "-q",
            env={"GIT_COMMITTER_DATE": stamp, "GIT_AUTHOR_DATE": stamp})
    _age_reflog(repo, age)
    return repo


def _age_reflog(repo: Path, age: float = 3600) -> None:
    """夹具搭建（建仓、切分支）也会写 HEAD reflog，回拨其 mtime，避免被当成本轮的 HEAD 移动。"""
    old = time.time() - age
    os.utime(repo / ".git" / "logs" / "HEAD", (old, old))


def _write_transcript(path: Path, turn_ts: float, tool: dict | None = None) -> Path:
    """写一份最小 Claude 会话日志：本轮用户消息在 turn_ts，随后一次（写）工具调用与文字回复。"""
    content: list[dict] = []
    if tool is not None:
        content.append({"type": "tool_use", "id": "t1", "name": tool["name"], "input": tool.get("input", {})})
    content.append({"type": "text", "text": "完成"})
    lines = [
        {"type": "user", "timestamp": _iso(turn_ts - 600), "message": {"role": "user", "content": "上一轮"}},
        {"type": "assistant", "timestamp": _iso(turn_ts - 590),
         "message": {"role": "assistant", "content": [{"type": "text", "text": "好的"}]}},
        {"type": "user", "timestamp": _iso(turn_ts), "message": {"role": "user", "content": "本轮请求"}},
        {"type": "assistant", "timestamp": _iso(turn_ts + 1), "message": {"role": "assistant", "content": content}},
    ]
    path.write_text("\n".join(json.dumps(x, ensure_ascii=False) for x in lines) + "\n", encoding="utf-8")
    return path


class SessionRootTest(IsolatedGitTestCase):
    def test_resolves_main_checkout_and_linked_worktree_of_same_repo(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            (base / "main").mkdir()
            repo = init_temp_repo(str(base / "main"))
            wt = base / "wt-t004"
            git_run(repo, "worktree", "add", "-b", "task/T-004-runtime", str(wt), "main")
            try:
                self.assertEqual(core.session_root(str(wt / "docs" / "specs"), anchor=repo), wt.resolve())
                self.assertEqual(core.session_root(str(wt), anchor=repo), wt.resolve())
                self.assertEqual(core.session_root(str(repo / "docs"), anchor=repo), repo.resolve())
                # 锚点在 worktree 时同样能回到主检出
                self.assertEqual(core.session_root(str(repo), anchor=wt), repo.resolve())
            finally:
                git_run(repo, "worktree", "remove", "--force", str(wt))

    def test_rejects_foreign_repo_plain_dir_and_bad_input(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            (base / "main").mkdir()
            (base / "other").mkdir()
            (base / "plain").mkdir()
            repo = init_temp_repo(str(base / "main"))
            other = init_temp_repo(str(base / "other"))
            self.assertIsNone(core.session_root(str(other), anchor=repo))
            self.assertIsNone(core.session_root(str(base / "plain"), anchor=repo))
            self.assertIsNone(core.session_root(str(base / "missing"), anchor=repo))
            self.assertIsNone(core.session_root("", anchor=repo))
            self.assertIsNone(core.session_root(None, anchor=repo))

    def test_bind_session_root_uses_claude_cwd_and_ignores_foreign(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            (base / "main").mkdir()
            (base / "other").mkdir()
            repo = init_temp_repo(str(base / "main"))
            other = init_temp_repo(str(base / "other"))
            wt = base / "wt-t004"
            git_run(repo, "worktree", "add", "-b", "task/T-004-runtime", str(wt), "main")
            try:
                with mock.patch.object(core, "ROOT", repo):
                    hook.bind_session_root("claude", {"cwd": str(wt)})
                    self.assertEqual(Path(core.ROOT).resolve(), wt.resolve())
                    self.assertIn("分支：task/T-004-runtime（独立 worktree）", handoff.build_brief(POLICY))
                with mock.patch.object(core, "ROOT", repo):
                    hook.bind_session_root("claude", {"cwd": str(other)})
                    self.assertEqual(Path(core.ROOT).resolve(), repo.resolve())
                    hook.bind_session_root("claude", {})
                    self.assertEqual(Path(core.ROOT).resolve(), repo.resolve())
            finally:
                git_run(repo, "worktree", "remove", "--force", str(wt))

    def test_hook_main_briefs_and_stops_against_session_worktree_not_main_checkout(self):
        """主检出脏且无交接时，worktree 会话的简报与 Stop 不得被主检出状态污染。"""
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            (base / "main").mkdir()
            repo = init_temp_repo(str(base / "main"))
            wt = base / "wt-t004"
            git_run(repo, "worktree", "add", "-b", "task/T-004-runtime", str(wt), "main")
            (repo / "README.md").write_text("主检出里其他会话的未提交改动\n", encoding="utf-8")
            try:
                def run_main(event: str, payload: dict) -> str:
                    buf = io.StringIO()
                    argv = ["hook.py", "--cli", "claude", "--event", event]
                    with mock.patch.object(core, "ROOT", repo), mock.patch.object(sys, "argv", argv), \
                            mock.patch.object(sys, "stdin", io.StringIO(json.dumps(payload))), \
                            contextlib.redirect_stdout(buf):
                        self.assertEqual(hook.main(), 0)
                    return buf.getvalue()

                out = json.loads(run_main("session_start", {"cwd": str(wt), "source": "startup"}))
                brief = out["hookSpecificOutput"]["additionalContext"]
                self.assertIn("分支：task/T-004-runtime（独立 worktree）", brief)
                self.assertNotIn("未提交改动：README.md", brief)

                self.assertEqual(run_main("stop", {"cwd": str(wt)}), "")
                # 对照：不带 cwd 时仍按脚本所在检出判定，主检出的脏改动会拦截
                self.assertIn("hx-handoff", run_main("stop", {}))
            finally:
                git_run(repo, "worktree", "remove", "--force", str(wt))


class TurnScopedStopTest(IsolatedGitTestCase):
    def test_stop_check_skips_changes_older_than_turn_start(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = _backdated_repo(tmp)
            git_run(repo, "checkout", "-b", "task/T-004")
            _age_reflog(repo)
            src = repo / "README.md"
            src.write_text("其他会话留下的旧改动\n", encoding="utf-8")
            old = time.time() - 300
            os.utime(src, (old, old))
            with mock.patch.object(core, "ROOT", repo):
                # 不给本轮时间：保持原有严格判定
                self.assertFalse(handoff.stop_check(POLICY)[0])
                # 本轮开始晚于改动：本轮没改任何东西，放行
                ok, reason = handoff.stop_check(POLICY, since=time.time() - 10)
                self.assertTrue(ok, reason)
                # 本轮开始早于改动：仍要求交接
                ok2, reason2 = handoff.stop_check(POLICY, since=old - 60)
                self.assertFalse(ok2)
                self.assertIn(".handoffs/task__T-004.md", reason2)

    def test_commit_in_this_turn_still_requires_handoff_after_commit(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = _backdated_repo(tmp)
            git_run(repo, "checkout", "-b", "task/T-004")
            _age_reflog(repo)
            hf = repo / ".handoffs" / "task__T-004.md"
            hf.parent.mkdir()
            turn_start = time.time() - 30
            hf.write_text("# 交接：T-004\n\n- 状态：进行中\n", encoding="utf-8")
            (repo / "README.md").write_text("v2\n", encoding="utf-8")
            git_run(repo, "add", "README.md")
            git_run(repo, "commit", "-m", "feat: 本轮提交")
            # 交接写在提交之前 -> 拦截并提示提交后覆写
            before = turn_start + 1
            os.utime(hf, (before, before))
            with mock.patch.object(core, "ROOT", repo):
                ok, reason = handoff.stop_check(POLICY, since=turn_start)
                self.assertFalse(ok)
                self.assertIn("最新提交晚于", reason)
                self.assertIn("提交后", reason)
                after = time.time() + 2
                os.utime(hf, (after, after))
                ok2, reason2 = handoff.stop_check(POLICY, since=turn_start)
                self.assertTrue(ok2, reason2)
                # 提交早于本轮开始（如上一轮或其他会话的提交）且本轮未写交接 -> 不再拦截
                stale = time.time() - 600
                os.utime(hf, (stale, stale))
                ok3, reason3 = handoff.stop_check(POLICY, since=time.time() + 30)
                self.assertTrue(ok3, reason3)

    def test_oversized_handoff_blocks_only_when_touched_this_turn(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = _backdated_repo(tmp)
            hf = repo / ".handoffs" / "main.md"
            hf.parent.mkdir()
            hf.write_text("\n".join(f"- 行 {i}" for i in range(POLICY["handoff"]["max_lines"] + 5)), encoding="utf-8")
            old = time.time() - 300
            os.utime(hf, (old, old))
            with mock.patch.object(core, "ROOT", repo):
                self.assertTrue(handoff.stop_check(POLICY, since=time.time() - 10)[0])
                ok, reason = handoff.stop_check(POLICY, since=old - 60)
                self.assertFalse(ok)
                self.assertIn("超出预算", reason)

    def test_turn_start_parsed_from_transcript_and_passed_to_stop_check(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            (base / "repo").mkdir()
            repo = _backdated_repo(str(base / "repo"))
            git_run(repo, "checkout", "-b", "task/T-004")
            _age_reflog(repo)
            src = repo / "README.md"
            src.write_text("旧改动\n", encoding="utf-8")
            old = time.time() - 300
            os.utime(src, (old, old))
            edit = {"name": "Edit", "input": {"file_path": str(src)}}

            t_now = _write_transcript(base / "now.jsonl", time.time() - 5, edit)
            started = hook.claude_turn_started_at(str(t_now))
            self.assertIsNotNone(started)
            self.assertAlmostEqual(started, time.time() - 5, delta=3)

            with mock.patch.object(core, "ROOT", repo):
                # 本轮调用了写工具但仓库状态在本轮开始前就已存在 -> 放行
                self.assertIsNone(hook.on_stop("claude", {"transcript_path": str(t_now)}, POLICY))
                # 本轮开始早于改动 -> 拦截
                t_old = _write_transcript(base / "old.jsonl", old - 60, edit)
                out = hook.on_stop("claude", {"transcript_path": str(t_old)}, POLICY)
                self.assertEqual(out["decision"], "block")

    def test_unparseable_turn_start_falls_back_to_strict_check(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            bad = base / "bad.jsonl"
            bad.write_text(
                json.dumps({"type": "user", "timestamp": "不是时间", "message": {"role": "user", "content": "x"}}) + "\n",
                encoding="utf-8",
            )
            self.assertIsNone(hook.claude_turn_started_at(str(bad)))
            missing_ts = base / "missing.jsonl"
            missing_ts.write_text(json.dumps({"type": "user", "message": {"role": "user", "content": "x"}}) + "\n",
                                  encoding="utf-8")
            self.assertIsNone(hook.claude_turn_started_at(str(missing_ts)))
            self.assertIsNone(hook.claude_turn_started_at(None))
            self.assertIsNone(hook.claude_turn_started_at(str(base / "nope.jsonl")))
            with mock.patch.object(handoff, "stop_check", return_value=(False, "请更新交接")) as spy:
                out = hook.on_stop("claude", {"transcript_path": str(bad)}, POLICY)
                self.assertEqual(out, {"decision": "block", "reason": "请更新交接"})
                self.assertIsNone(spy.call_args.kwargs.get("since"))


def _entry(kind: str, ts: float, content, **extra) -> dict:
    return {"type": kind, "timestamp": _iso(ts), "message": {"role": kind, "content": content}, **extra}


def _lines(path: Path, entries: list[dict]) -> Path:
    path.write_text("\n".join(json.dumps(x, ensure_ascii=False) for x in entries) + "\n", encoding="utf-8")
    return path


def _tool_result(tool_id: str, ts: float) -> dict:
    return _entry("user", ts, [{"type": "tool_result", "tool_use_id": tool_id, "content": "ok"}])


class TurnBoundaryReviewFixTest(IsolatedGitTestCase):
    """回合起点只认真人消息：压缩摘要、isMeta、后台通知、中断标记等自动记录不得把起点后移。"""

    def _dirty_repo(self, base: Path, edit_ts: float) -> Path:
        (base / "repo").mkdir()
        repo = _backdated_repo(str(base / "repo"))
        git_run(repo, "checkout", "-b", "task/T-004")
        _age_reflog(repo)
        src = repo / "README.md"
        src.write_text("本轮前半段的改动\n", encoding="utf-8")
        os.utime(src, (edit_ts, edit_ts))
        return repo

    def test_automated_user_records_do_not_move_turn_start(self):
        t0 = time.time() - 3600
        edit = [{"type": "tool_use", "id": "e1", "name": "Edit", "input": {"file_path": "README.md"}}]
        tail = [{"type": "tool_use", "id": "b1", "name": "Bash", "input": {"command": "cargo test"}},
                {"type": "text", "text": "完成"}]
        automated = {
            "compact": _entry("user", t0 + 2400, "压缩摘要", isCompactSummary=True),
            "meta": _entry("user", t0 + 2400, "<local-command-caveat>x</local-command-caveat>", isMeta=True),
            "notify": _entry("user", t0 + 2400, "<task-notification>\n<status>completed</status>\n</task-notification>"),
            "reminder_only": _entry("user", t0 + 2400,
                                    [{"type": "text", "text": "<system-reminder>\n状态\n</system-reminder>"}]),
            "ci": _entry("user", t0 + 2400, "<ci-monitor-event>CI 失败</ci-monitor-event>"),
            "interrupt": _entry("user", t0 + 2400, [{"type": "text", "text": "[Request interrupted by user]"}]),
        }
        for name, record in automated.items():
            with self.subTest(name=name), tempfile.TemporaryDirectory() as tmp:
                base = Path(tmp)
                repo = self._dirty_repo(base, t0 + 300)
                t = _lines(base / "t.jsonl", [
                    _entry("user", t0, "真人请求"),
                    _entry("assistant", t0 + 5, edit),
                    _tool_result("e1", t0 + 6),
                    record,
                    _entry("assistant", t0 + 2401, tail),
                ])
                started = hook.claude_turn_started_at(str(t))
                if name == "compact":
                    # 本轮内发生压缩：不信任时间边界，回退严格判定
                    self.assertIsNone(started)
                else:
                    self.assertAlmostEqual(started, t0, delta=1)
                with mock.patch.object(core, "ROOT", repo):
                    out = hook.on_stop("claude", {"transcript_path": str(t)}, POLICY)
                self.assertEqual((out or {}).get("decision"), "block", name)

    def test_readonly_tail_after_automated_record_still_checks_whole_turn(self):
        t0 = time.time() - 3600
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            repo = self._dirty_repo(base, t0 + 300)
            t = _lines(base / "t.jsonl", [
                _entry("user", t0, "真人请求"),
                _entry("assistant", t0 + 5, [{"type": "tool_use", "id": "e1", "name": "Edit", "input": {}}]),
                _tool_result("e1", t0 + 6),
                _entry("user", t0 + 2400, "<task-notification>\n</task-notification>"),
                _entry("assistant", t0 + 2401, [{"type": "tool_use", "id": "r1", "name": "Read", "input": {}},
                                                {"type": "text", "text": "看完了"}]),
            ])
            with mock.patch.object(core, "ROOT", repo):
                out = hook.on_stop("claude", {"transcript_path": str(t)}, POLICY)
            self.assertEqual((out or {}).get("decision"), "block")

    def test_new_human_prompt_still_resets_turn_start(self):
        t0 = time.time() - 3600
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            repo = self._dirty_repo(base, t0 + 300)
            t = _lines(base / "t.jsonl", [
                _entry("user", t0, "上一轮真人请求"),
                _entry("assistant", t0 + 5, [{"type": "tool_use", "id": "e1", "name": "Edit", "input": {}}]),
                _tool_result("e1", t0 + 6),
                _entry("assistant", t0 + 7, [{"type": "text", "text": "改完了"}]),
                _entry("user", t0 + 2400, [{"type": "text", "text": "<system-reminder>\n状态\n</system-reminder>"},
                                           {"type": "text", "text": "这一轮只是问个问题"}]),
                _entry("assistant", t0 + 2401, [{"type": "tool_use", "id": "b1", "name": "Bash",
                                                 "input": {"command": "cargo test"}},
                                                {"type": "text", "text": "答复"}]),
            ])
            self.assertAlmostEqual(hook.claude_turn_started_at(str(t)), t0 + 2400, delta=1)
            with mock.patch.object(core, "ROOT", repo):
                self.assertIsNone(hook.on_stop("claude", {"transcript_path": str(t)}, POLICY))

    def test_compact_boundary_after_turn_start_falls_back_to_strict(self):
        t0 = time.time() - 3600
        with tempfile.TemporaryDirectory() as tmp:
            t = _lines(Path(tmp) / "t.jsonl", [
                _entry("user", t0, "真人请求"),
                {"type": "system", "subtype": "compact_boundary", "timestamp": _iso(t0 + 2000)},
                _entry("user", t0 + 2001, "摘要", isCompactSummary=True),
            ])
            self.assertIsNone(hook.claude_turn_started_at(str(t)))


FIXTURE = Path(__file__).resolve().parent / "fixtures" / "claude_user_records.jsonl"


class HumanTurnFixtureTest(IsolatedGitTestCase):
    """按真实 Claude 日志脱敏样例逐条约束真人回合判定；增删自动前缀须同步修改样例表。"""

    def test_fixture_table(self):
        rows = [json.loads(x) for x in FIXTURE.read_text(encoding="utf-8").splitlines() if x.strip()]
        self.assertGreaterEqual(len(rows), 18)
        self.assertTrue(any(r["expect_human"] for r in rows))
        self.assertTrue(any(not r["expect_human"] for r in rows))
        for row in rows:
            with self.subTest(note=row["note"]):
                self.assertIs(hook._is_claude_human_turn(row["record"]), row["expect_human"])

    def test_slash_command_turn_with_readonly_tools_is_not_blocked_by_old_changes(self):
        t0 = time.time() - 60
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            (base / "repo").mkdir()
            repo = _backdated_repo(str(base / "repo"))
            git_run(repo, "checkout", "-b", "task/T-004")
            _age_reflog(repo)
            src = repo / "README.md"
            src.write_text("其他会话留下的旧改动\n", encoding="utf-8")
            os.utime(src, (t0 - 600, t0 - 600))
            t = _lines(base / "t.jsonl", [
                _entry("user", t0, "<command-message>code-review</command-message>\n"
                                   "<command-name>/code-review</command-name>\n<command-args></command-args>"),
                _entry("user", t0, "展开的命令提示词", isMeta=True),
                _entry("assistant", t0 + 1, [{"type": "tool_use", "id": "r1", "name": "Grep", "input": {}}]),
                _tool_result("r1", t0 + 2),
                _entry("assistant", t0 + 3, [{"type": "tool_use", "id": "b1", "name": "Bash",
                                              "input": {"command": "cargo test"}},
                                             {"type": "text", "text": "审查完毕"}]),
            ])
            self.assertAlmostEqual(hook.claude_turn_started_at(str(t)), t0, delta=1)
            with mock.patch.object(core, "ROOT", repo):
                self.assertIsNone(hook.on_stop("claude", {"transcript_path": str(t)}, POLICY))


class ChangeSignalReviewFixTest(IsolatedGitTestCase):
    def test_commit_only_in_this_turn_requires_handoff_refresh(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = _backdated_repo(tmp)
            git_run(repo, "checkout", "-b", "task/T-004")
            _age_reflog(repo)
            since = time.time() - 30
            hf = repo / ".handoffs" / "task__T-004.md"
            hf.parent.mkdir()
            hf.write_text("# 交接：T-004\n\n- 状态：进行中\n", encoding="utf-8")
            os.utime(hf, (since - 600, since - 600))
            (repo / "README.md").write_text("v2\n", encoding="utf-8")
            git_run(repo, "add", "README.md")
            git_run(repo, "commit", "-m", "feat: 本轮提交")
            # 屏蔽 reflog 信号，单独约束“HEAD 提交时间”这一路
            with mock.patch.object(core, "ROOT", repo), \
                    mock.patch.object(handoff, "_head_reflog_mtime", return_value=None):
                ok, reason = handoff.stop_check(POLICY, since=since)
                self.assertFalse(ok)
                self.assertIn("最新提交晚于", reason)
                after = time.time() + 2
                os.utime(hf, (after, after))
                self.assertTrue(handoff.stop_check(POLICY, since=since)[0])

    def test_git_mv_in_this_turn_is_detected(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = _backdated_repo(tmp)
            git_run(repo, "checkout", "-b", "task/T-004")
            _age_reflog(repo)
            old = time.time() - 600
            for p in (repo / "README.md", repo / "docs", repo):
                os.utime(p, (old, old))
            since = time.time() - 5
            git_run(repo, "mv", "README.md", "docs/README-moved.md")
            os.utime(repo / "docs" / "README-moved.md", (old, old))
            with mock.patch.object(core, "ROOT", repo), \
                    mock.patch.object(handoff, "_head_reflog_mtime", return_value=None):
                ok, reason = handoff.stop_check(POLICY, since=since)
            self.assertFalse(ok)
            self.assertIn(".handoffs/task__T-004.md", reason)

    def test_head_move_in_this_turn_is_detected_via_reflog(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = _backdated_repo(tmp)
            git_run(repo, "checkout", "-b", "task/T-005")
            stamp = f"@{int(time.time() - 3000)} +0000"
            (repo / "README.md").write_text("T-005 旧提交\n", encoding="utf-8")
            git_run(repo, "commit", "-am", "feat: 旧提交",
                    env={"GIT_COMMITTER_DATE": stamp, "GIT_AUTHOR_DATE": stamp})
            git_run(repo, "checkout", "main")
            since = time.time() - 5
            git_run(repo, "switch", "task/T-005")
            old = time.time() - 600
            for p in (repo / "README.md", repo):
                os.utime(p, (old, old))
            with mock.patch.object(core, "ROOT", repo):
                ok, reason = handoff.stop_check(POLICY, since=since)
                self.assertFalse(ok)
                self.assertIn("task__T-005.md", reason)
                # 本轮起点在切换之后（只读查询不写 reflog）则放行
                self.assertTrue(handoff.stop_check(POLICY, since=time.time() + 5)[0])


class SessionAnchorReviewFixTest(IsolatedGitTestCase):
    def test_cd_into_worktree_does_not_move_session_root(self):
        """会话从主检出启动、中途 cd 进 worktree，Stop 仍按会话起始工作区判定。"""
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            (base / "main").mkdir()
            repo = init_temp_repo(str(base / "main"))
            wt = base / "wt-t016"
            git_run(repo, "worktree", "add", "-b", "task/T-016", str(wt), "main")
            try:
                t0 = time.time() - 60
                t = _lines(base / "t.jsonl", [
                    {**_entry("user", t0, "真人请求"), "cwd": str(repo)},
                    {**_entry("assistant", t0 + 1, [{"type": "tool_use", "id": "e1", "name": "Edit", "input": {}}]),
                     "cwd": str(repo)},
                    {**_tool_result("e1", t0 + 2), "cwd": str(wt)},
                ])
                (repo / "README.md").write_text("主检出本轮改动\n", encoding="utf-8")
                payload = {"cwd": str(wt), "transcript_path": str(t)}
                with mock.patch.object(core, "ROOT", repo):
                    hook.bind_session_root("claude", payload)
                    self.assertEqual(Path(core.ROOT).resolve(), repo.resolve())
                    out = hook.on_stop("claude", payload, POLICY)
                self.assertEqual((out or {}).get("decision"), "block")
                self.assertIn(".handoffs/main.md", out["reason"])
                # 日志读不到 cwd 时退回载荷 cwd
                empty = _lines(base / "empty.jsonl", [_entry("user", t0, "x")])
                with mock.patch.object(core, "ROOT", repo):
                    hook.bind_session_root("claude", {"cwd": str(wt), "transcript_path": str(empty)})
                    self.assertEqual(Path(core.ROOT).resolve(), wt.resolve())
            finally:
                git_run(repo, "worktree", "remove", "--force", str(wt))
