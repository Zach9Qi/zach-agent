"""Claude Code 与 Antigravity 两侧 harness 行为对齐，以及代理自行合并的守卫约束（pi 侧见 test_pi_host.py）。"""
from __future__ import annotations

import json
import os
import sys
import tempfile
import time
import unittest
from datetime import datetime, timezone
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "harness" / "bin"))
sys.path.insert(0, str(ROOT / "harness" / "hooks"))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import hook  # noqa: E402
from git_env import IsolatedGitTestCase  # noqa: E402
from lib import core, guard  # noqa: E402
from test_handoff import POLICY, git_run, init_temp_repo  # noqa: E402
from test_session_root import _age_reflog, _backdated_repo  # noqa: E402


def _agy_ts(ts: float) -> str:
    return datetime.fromtimestamp(ts, tz=timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def _agy_transcript(path: Path, turn_ts: float, tool: str = "edit_file") -> Path:
    steps = [
        {"step_index": "0", "source": "USER_EXPLICIT", "type": "USER_INPUT", "created_at": _agy_ts(turn_ts - 900),
         "content": "<USER_REQUEST>\n上一轮\n</USER_REQUEST>"},
        {"step_index": "1", "source": "MODEL", "type": "PLANNER_RESPONSE", "created_at": _agy_ts(turn_ts - 890),
         "content": "好的"},
        {"step_index": "2", "source": "USER_EXPLICIT", "type": "USER_INPUT", "created_at": _agy_ts(turn_ts),
         "content": "<USER_REQUEST>\n本轮请求\n</USER_REQUEST>"},
        {"step_index": "3", "source": "SYSTEM_SDK", "type": "SYSTEM_MESSAGE", "created_at": _agy_ts(turn_ts + 1),
         "content": "系统提示"},
        {"step_index": "4", "source": "MODEL", "type": "PLANNER_RESPONSE", "created_at": _agy_ts(turn_ts + 2),
         "tool_calls": [{"name": tool, "args": {"TargetFile": "README.md"}}]},
        {"step_index": "5", "source": "MODEL", "type": "PLANNER_RESPONSE", "created_at": _agy_ts(turn_ts + 3),
         "content": "完成"},
    ]
    path.write_text("\n".join(json.dumps(s, ensure_ascii=False) for s in steps) + "\n", encoding="utf-8")
    return path


class MergeGuardTest(unittest.TestCase):
    SHA = "eba11f38cd4a594b6c1c3ddf880ba3707420427d"

    def check(self, expected: str, command: str) -> None:
        decision, reason = guard.evaluate(command=command, policy=POLICY)
        self.assertEqual(decision, expected, f"{command} -> {reason}")

    def test_merge_must_pin_verified_head_and_never_use_admin(self):
        s = self.SHA
        for c in [
            "gh pr merge 12 --squash",
            "gh pr merge --auto 12",
            "cd repo && gh pr merge 3 --squash --delete-branch",
            "gh pr merge 12 --squash && echo --match-head-commit",
            f"gh pr merge 12 --squash --admin --match-head-commit {s}",
            f"gh  pr  merge 12 --match-head-commit {s} --admin",
            # GitHub GraphQL expectedHeadOid 要求完整 40 位 SHA，拒绝短 SHA 或非 40 位串
            "gh pr merge 12 --squash --delete-branch --match-head-commit abc1234",
            f"gh pr merge 12 --squash --match-head-commit {s[:39]}",
            f"gh pr merge 12 --squash --match-head-commit {s}a",
        ]:
            with self.subTest(c=c):
                self.check("deny", c)
        for c in [
            f"gh pr merge 12 --squash --delete-branch --match-head-commit {s}",
            f"gh pr merge 12 --match-head-commit={s} --squash && git pull --ff-only",
            "gh pr view 12 --json mergeStateStatus",
            "gh pr checks 12",
        ]:
            with self.subTest(c=c):
                self.check("allow", c)

    def test_merge_guard_review_round1_bypasses_and_continuations(self):
        s = self.SHA
        for c in [
            f"gh pr merge 12 --squash --match-head-commit {s} \\\n  --admin",
            f"gh pr -R o/r merge 12 --admin --match-head-commit {s}",
            "gh -R o/r pr merge 12 --squash",
            "gh pr merge 12 --match-head-commit $(gh pr view 12 --json headRefOid -q .headRefOid)",
            "gh pr merge 12 --match-head-commit `git rev-parse HEAD`",
            "gh pr merge 12 --match-head-commit HEAD",
        ]:
            with self.subTest(c=c):
                self.check("deny", c)
        for c in [
            f"gh pr merge 12 --squash --delete-branch \\\n  --match-head-commit {s}",
            f"gh pr -R o/r merge 12 --squash --match-head-commit {s}",
            f"gh pr merge 12 --squash --match-head-commit '{s}'",
        ]:
            with self.subTest(c=c):
                self.check("allow", c)
        # 已知局限（护栏而非安全边界）：--match-head-commit 只出现在 --body 引号文本里时无法识别

    def test_merge_guard_handles_powershell_backtick_continuation(self):
        s = self.SHA
        for c in [
            f"gh pr merge 12 --squash --match-head-commit {s} `\r\n  --admin",
            f"gh pr merge 12 --squash --match-head-commit {s} `\n  --admin",
            "gh pr \\\n  merge 12 --squash",
            f"gh pr `\r\n  merge 12 --admin --match-head-commit {s}",
            "gh `\r\n  pr `\r\n  merge 12 --squash",
            f"gh pr merge 12 --squash --match-head-commit\n{s}",
            "gh.exe pr merge 12 --squash",
            f"gh.exe pr merge 12 --admin --match-head-commit {s}",
            "GH.EXE pr merge 12 --squash",
            f"gh pr merge 12 --squash && echo --match-head-commit {s}",
            f"gh pr merge 12 --squash; echo --match-head-commit {s}",
            f"gh pr merge 12 --squash | cat --match-head-commit {s}",
        ]:
            with self.subTest(deny=c):
                self.check("deny", c)
        for c in [
            f"gh pr merge 12 --squash --delete-branch `\r\n  --match-head-commit {s}",
            f"gh pr merge 12 --squash --delete-branch `\n  --match-head-commit {s}",
            f"gh pr merge 12 --squash --match-head-commit \\\n  {s}",
            f"gh pr merge 12 --squash --match-head-commit `\r\n  {s}",
            f"gh pr \\\n  merge 12 --squash --match-head-commit {s}",
            f"gh.exe pr merge 12 --squash --match-head-commit {s}",
            f"gh pr merge 12 --squash --match-head-commit {s} && echo --admin",
            f"gh pr merge 12 --squash --match-head-commit {s}; echo --admin",
        ]:
            with self.subTest(allow=c):
                self.check("allow", c)

    def test_merge_rule_reason_tells_the_right_command(self):
        _, reason = guard.evaluate(command="gh pr merge 12 --squash", policy=POLICY)
        self.assertIn("--match-head-commit", reason)
        self.assertIn("--admin", reason)
        self.assertIn("40", reason)


class ConfigParityTest(unittest.TestCase):
    def test_claude_allows_pinned_self_merge_and_denies_admin(self):
        perms = core.read_json(ROOT / ".claude" / "settings.json")["permissions"]
        self.assertIn("Bash(gh pr merge *)", perms["allow"])
        self.assertNotIn("Bash(gh pr merge --auto *)", perms["allow"])
        self.assertIn("Bash(gh pr merge *--admin*)", perms["deny"])

    def test_agents_md_states_self_merge_conditions(self):
        text = (ROOT / "AGENTS.md").read_text(encoding="utf-8")
        self.assertIn("--match-head-commit", text)
        self.assertIn("自行", text)
        self.assertNotIn("CI 全绿再请求合并", text)

    def test_claude_guard_matcher_covers_grep_like_agy(self):
        claude = core.read_json(ROOT / ".claude" / "settings.json")
        matcher = claude["hooks"]["PreToolUse"][0]["matcher"].split("|")
        agy = core.read_json(ROOT / ".agents" / "hooks.json")
        agy_matcher = agy["hx-guard"]["PreToolUse"][0]["matcher"].split("|")
        self.assertIn("Grep", matcher)
        self.assertIn("grep_search", agy_matcher)

    def test_claude_grep_on_secret_is_denied(self):
        out = hook.decide("claude", {"tool_name": "Grep", "tool_input": {"pattern": "KEY", "path": ".env"}}, POLICY)
        self.assertEqual(out["hookSpecificOutput"]["permissionDecision"], "deny")
        self.assertIsNone(hook.decide("claude", {"tool_name": "Grep", "tool_input": {"pattern": "x", "path": "src"}},
                                      POLICY))
        # 与 agy grep_search 的 Includes 对等：glob 指向密钥类文件同样拒绝
        for inp in ({"pattern": "PRIVATE KEY", "path": ".", "glob": "*.pem"}, {"pattern": "K", "glob": ".env"}):
            with self.subTest(inp=inp):
                out = hook.decide("claude", {"tool_name": "Grep", "tool_input": inp}, POLICY)
                self.assertEqual(out["hookSpecificOutput"]["permissionDecision"], "deny")
        self.assertIsNone(hook.decide("claude", {"tool_name": "Grep", "tool_input": {"pattern": "x", "glob": "*.rs"}},
                                      POLICY))

    def test_grep_glob_is_matched_as_pattern_on_both_clis(self):
        """glob/Includes 是匹配模式：能覆盖密钥文件的写法都要拒绝，纯通配与普通源码模式放行。"""
        deny_globs = (
            ".env*", "*.env", "*.env.local", ".env*.local", "[.]env.local", ".?nv.local",
            ".*.local", "**/[.]env.local", "*.{pem,key}", "*.{pem}", "*.{rs,{pem,key}}",
            "prod*.k?y", "prod*.[k]ey", "secrets/**", "secrets/*.yml", "[s]ecrets/**",
            "s?crets/**", "**/*.pem", "./.env.local", ".ENV*",
            "{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}{a,b}",
        )
        for glob_pat in deny_globs:
            with self.subTest(glob=glob_pat):
                out = hook.decide("claude", {"tool_name": "Grep", "tool_input": {"pattern": "K", "glob": glob_pat}},
                                  POLICY)
                self.assertEqual((out or {}).get("hookSpecificOutput", {}).get("permissionDecision"), "deny")
                agy = hook.decide("agy", {"toolCall": {"name": "grep_search",
                                                       "args": {"Query": "K", "SearchPath": "src",
                                                                "Includes": [glob_pat]}}}, POLICY)
                self.assertEqual(agy["decision"], "deny")
        allow_globs = (
            "*.rs", "src/**/*.ts", "*", "**/*", "*.{md,toml}", "config/prod.key.md",
            "!*.pem", "*.d.ts", "*.vue", "*.[ch]", "*.local", "*_test.rs",
        )
        for glob_pat in allow_globs:
            with self.subTest(glob=glob_pat):
                self.assertIsNone(hook.decide("claude", {"tool_name": "Grep",
                                                         "tool_input": {"pattern": "K", "glob": glob_pat}}, POLICY))
                agy = hook.decide("agy", {"toolCall": {"name": "grep_search",
                                                       "args": {"Query": "K", "SearchPath": "src",
                                                                "Includes": [glob_pat]}}}, POLICY)
                self.assertEqual(agy["decision"], "allow")
        # 仍保留按路径判定：Includes 写成具体密钥文件路径时拒绝
        agy = hook.decide("agy", {"toolCall": {"name": "grep_search",
                                               "args": {"Query": "K", "Includes": ["config/prod.key"]}}}, POLICY)
        self.assertEqual(agy["decision"], "deny")

    def test_human_merge_list_covers_every_guard_config(self):
        """交人类合并的清单须覆盖全部守卫配置与第 6 步本身，任何一项缩水都在提交时失败。"""
        keys = ("pre-commit", "policy.json", "settings.json", "hooks.json", "test-waivers", "第 6 步")
        agents = (ROOT / "AGENTS.md").read_text(encoding="utf-8")
        step6 = next(line for line in agents.splitlines() if line.startswith("6. "))
        guide = (ROOT / "docs" / "runbooks" / "human-guide.md").read_text(encoding="utf-8")
        section = guide.split("## 改 harness 本身", 1)[1].split("\n## ", 1)[0]
        for key in keys:
            with self.subTest(key=key):
                self.assertIn(key, step6)
                self.assertIn(key, section)

    def test_self_merge_scope_is_consistent_across_docs(self):
        """合并授权与 ADR-0004、人类手册、CODEOWNERS 不得再分叉：harness PR 也自行合并，放宽门禁交人类。"""
        agents = (ROOT / "AGENTS.md").read_text(encoding="utf-8")
        step6 = next(line for line in agents.splitlines() if line.startswith("6. "))
        self.assertIn("test-waivers", step6)
        self.assertIn("放宽门禁", step6)
        adr4 = (ROOT / "docs" / "architecture" / "adr" / "0004-harness-slimming.md").read_text(encoding="utf-8")
        self.assertNotIn("人类合并前要看这些路径的 diff", adr4)
        self.assertIn("AGENTS.md 第 6 步", adr4)
        guide = (ROOT / "docs" / "runbooks" / "human-guide.md").read_text(encoding="utf-8")
        self.assertNotIn("必须经过 Code Owners 审查", guide)
        owners = (ROOT / ".github" / "CODEOWNERS").read_text(encoding="utf-8")
        self.assertNotIn("只能由人类批准改动", owners)


class AgyTurnScopedStopTest(IsolatedGitTestCase):
    def _repo_with_old_change(self, tmp: str, change_ts: float) -> Path:
        repo = _backdated_repo(tmp)
        git_run(repo, "checkout", "-b", "task/T-004")
        _age_reflog(repo)
        src = repo / "README.md"
        src.write_text("其他会话留下的改动\n", encoding="utf-8")
        os.utime(src, (change_ts, change_ts))
        return repo

    def test_agy_turn_start_parsed_from_last_user_input(self):
        with tempfile.TemporaryDirectory() as tmp:
            t = _agy_transcript(Path(tmp) / "t.jsonl", time.time() - 30)
            self.assertAlmostEqual(hook.agy_turn_started_at(str(t)), time.time() - 30, delta=3)
            bad = Path(tmp) / "bad.jsonl"
            bad.write_text(json.dumps({"type": "USER_INPUT", "created_at": "坏时间"}) + "\n", encoding="utf-8")
            self.assertIsNone(hook.agy_turn_started_at(str(bad)))
            self.assertIsNone(hook.agy_turn_started_at(None))

    def test_agy_turn_start_rejects_naive_and_future_timestamps(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            naive = base / "naive.jsonl"
            naive.write_text(json.dumps({"type": "USER_INPUT", "created_at": "2026-12-02T10:00:00"}) + "\n",
                             encoding="utf-8")
            self.assertIsNone(hook.agy_turn_started_at(str(naive)))
            future = _agy_transcript(base / "future.jsonl", time.time() + 3600)
            self.assertIsNone(hook.agy_turn_started_at(str(future)))
            # 起点不可信时回退严格判定：本轮新改动、无交接 -> continue
            (base / "repo").mkdir()
            repo = _backdated_repo(str(base / "repo"))
            git_run(repo, "checkout", "-b", "task/T-004")
            (repo / "README.md").write_text("本轮改动\n", encoding="utf-8")
            with mock.patch.object(core, "ROOT", repo):
                out = hook.on_stop("agy", {"transcriptPath": str(future), "terminationReason": "NO_TOOL_CALL"}, POLICY)
            self.assertEqual(out["decision"], "continue")

    def test_agy_turn_start_parses_real_log_sample(self):
        """按本机真实 Antigravity 日志格式脱敏的 USER_INPUT 样例锁定解析结果。"""
        sample = Path(__file__).resolve().parent / "fixtures" / "agy_transcript_sample.jsonl"
        expected = datetime(2026, 12, 2, 6, 40, 58, tzinfo=timezone.utc).timestamp()
        self.assertEqual(hook.agy_turn_started_at(str(sample)), expected)

    def test_agy_stop_skips_changes_older_than_turn_and_blocks_fresh_ones(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            (base / "repo").mkdir()
            turn = time.time() - 30
            repo = self._repo_with_old_change(str(base / "repo"), turn - 600)
            t = _agy_transcript(base / "t.jsonl", turn)
            payload = {"transcriptPath": str(t), "terminationReason": "NO_TOOL_CALL"}
            with mock.patch.object(core, "ROOT", repo):
                self.assertEqual(hook.on_stop("agy", payload, POLICY), {"decision": "allow"})
                fresh = time.time()
                os.utime(repo / "README.md", (fresh, fresh))
                out = hook.on_stop("agy", payload, POLICY)
            self.assertEqual(out["decision"], "continue")
            self.assertIn("task__T-004.md", out["reason"])


class AgyWorkspaceRootTest(IsolatedGitTestCase):
    def test_agy_binds_single_workspace_path_of_same_repo(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            (base / "main").mkdir()
            repo = init_temp_repo(str(base / "main"))
            wt = base / "wt"
            git_run(repo, "worktree", "add", "-b", "task/T-004", str(wt), "main")
            try:
                with mock.patch.object(core, "ROOT", repo):
                    hook.bind_session_root("agy", {"workspacePaths": [str(wt)]})
                    self.assertEqual(Path(core.ROOT).resolve(), wt.resolve())
                with mock.patch.object(core, "ROOT", repo):
                    # 多工作区或缺失时无法确定会话所在工作区，保持脚本所在检出
                    hook.bind_session_root("agy", {"workspacePaths": [str(wt), str(repo)]})
                    self.assertEqual(Path(core.ROOT).resolve(), repo.resolve())
                    hook.bind_session_root("agy", {})
                    self.assertEqual(Path(core.ROOT).resolve(), repo.resolve())
            finally:
                git_run(repo, "worktree", "remove", "--force", str(wt))


if __name__ == "__main__":
    unittest.main()
