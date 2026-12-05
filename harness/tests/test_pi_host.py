"""pi（`@earendil-works/pi-coding-agent`）宿主：钩子载荷映射、判定与 Claude/Antigravity 对齐、扩展入口与门禁覆盖。"""
from __future__ import annotations

import io
import json
import os
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "harness" / "bin"))
sys.path.insert(0, str(ROOT / "harness" / "hooks"))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import ci_scope  # noqa: E402
import hook  # noqa: E402
from git_env import IsolatedGitTestCase  # noqa: E402
from lib import core, handoff  # noqa: E402
from test_handoff import POLICY, git_run, init_temp_repo  # noqa: E402
from test_session_root import _age_reflog, _backdated_repo  # noqa: E402

EXTENSION = ROOT / ".pi" / "extensions" / "hx" / "index.ts"


def _pi_payload(tool: str, args: dict) -> dict:
    return {"cwd": str(ROOT), "toolName": tool, "toolCallId": "call-1", "input": args}


def _verdict(cli: str, out: dict | None) -> str:
    """把三种 CLI 的输出压成统一的 allow / deny。"""
    if cli == "claude":
        return "allow" if out is None else out["hookSpecificOutput"]["permissionDecision"]
    if cli == "pi":
        return "deny" if (out or {}).get("block") else "allow"
    return (out or {}).get("decision", "allow")


class PiPreToolTest(unittest.TestCase):
    def test_secret_read_and_dangerous_commands_are_blocked(self):
        for command in ("cat .env", "git push origin main", "git reset --hard", "gh pr merge 12 --squash"):
            with self.subTest(command=command):
                out = hook.decide("pi", _pi_payload("bash", {"command": command}), POLICY)
                self.assertIs(out["block"], True)
                self.assertTrue(out["reason"].strip())

    def test_allowlisted_command_and_non_command_tools_pass(self):
        self.assertEqual(hook.decide("pi", _pi_payload("bash", {"command": "git status --short"}), POLICY), {})
        # edit / write 不设守卫：受保护路径的改动交给 PR 审查（与 Claude 侧一致）
        for tool, args in (("edit", {"path": ".env"}), ("write", {"path": "secrets/key.pem"}),
                           ("codemode", {"code": "return 1"}), ("subagent", {"prompt": "x"})):
            with self.subTest(tool=tool):
                self.assertEqual(hook.decide("pi", _pi_payload(tool, args), POLICY), {})

    def test_read_paths_and_grep_glob_are_guarded(self):
        for tool, args in (("read", {"path": ".env"}), ("read", {"path": "config/prod.key"}),
                           ("grep", {"pattern": "KEY", "path": ".env"}),
                           ("grep", {"pattern": "PRIVATE KEY", "path": ".", "glob": "*.pem"}),
                           ("grep", {"pattern": "K", "path": "src", "glob": ".env*"})):
            with self.subTest(tool=tool, args=args):
                self.assertIs(hook.decide("pi", _pi_payload(tool, args), POLICY)["block"], True)
        for tool, args in (("read", {"path": "src/app.ts"}), ("ls", {"path": "src"}),
                           ("find", {"pattern": "*.ts", "path": "src"}),
                           ("grep", {"pattern": "x", "path": "src", "glob": "*.rs"})):
            with self.subTest(tool=tool, args=args):
                self.assertEqual(hook.decide("pi", _pi_payload(tool, args), POLICY), {})

    def test_powershell_tool_uses_same_command_rules(self):
        self.assertIs(hook.decide("pi", _pi_payload("powershell", {"command": "Get-Content .env"}), POLICY)["block"],
                      True)
        self.assertEqual(hook.decide("pi", _pi_payload("powershell", {"command": "git status"}), POLICY), {})

    def test_pi_verdicts_match_claude_and_agy(self):
        cases = (
            "cat .env", "Get-Content secrets/key.pem", "git status", "git log --oneline",
            "git push --force origin task/T-035", "git push origin main", "git reset --hard",
            "gh pr merge 12 --squash", "gh pr view 12", "rm -rf /", "bun run test",
        )
        for command in cases:
            with self.subTest(command=command):
                pi = _verdict("pi", hook.decide("pi", _pi_payload("bash", {"command": command}), POLICY))
                claude = _verdict("claude", hook.decide(
                    "claude", {"tool_name": "Bash", "tool_input": {"command": command}}, POLICY))
                agy = _verdict("agy", hook.decide(
                    "agy", {"toolCall": {"name": "run_command", "args": {"CommandLine": command}}}, POLICY))
                self.assertEqual((pi, claude, agy), (pi, pi, pi))


class PiSessionStartTest(unittest.TestCase):
    def test_brief_is_returned_for_main_session(self):
        out = hook.on_session_start("pi", {"cwd": str(ROOT)}, POLICY)
        self.assertIn("分支：", out["brief"])
        self.assertNotIn("injectSteps", out)

    def test_subagent_payload_gets_nothing(self):
        for payload in ({"isSubagent": True}, {"subagent": True}, {"agentType": "explorer"}):
            with self.subTest(payload=payload):
                self.assertEqual(hook.on_session_start("pi", payload, POLICY), {})


class PiStopTest(IsolatedGitTestCase):
    def _repo(self, tmp: str) -> Path:
        base = Path(tmp)
        (base / "repo").mkdir()
        repo = _backdated_repo(str(base / "repo"))
        git_run(repo, "checkout", "-b", "task/T-035-pi-host-hooks")
        _age_reflog(repo)
        return repo

    def test_reminder_only_when_handoff_is_missing_or_stale(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = self._repo(tmp)
            (repo / "README.md").write_text("本轮改动\n", encoding="utf-8")
            with mock.patch.object(core, "ROOT", repo):
                out = hook.on_stop("pi", {"cwd": str(repo)}, POLICY)
                self.assertIn("reminder", out)
                self.assertIn(".handoffs/", out["reminder"])

                hf = handoff.handoff_path("task/T-035-pi-host-hooks", POLICY)
                hf.parent.mkdir(parents=True, exist_ok=True)
                hf.write_text("# 交接\n\n- 分支 task/T-035-pi-host-hooks：已记录\n", encoding="utf-8")
                stamp = time.time()
                os.utime(hf, (stamp, stamp))
                self.assertEqual(hook.on_stop("pi", {"cwd": str(repo)}, POLICY), {})

            # 让改动晚于交接：此时只有 turnStartedAt 能决定放不放行，才真正锁住 since 语义
            newer = time.time() + 30
            os.utime(repo / "README.md", (newer, newer))
            with mock.patch.object(core, "ROOT", repo):
                self.assertIn("reminder", hook.on_stop("pi", {"cwd": str(repo)}, POLICY))
                self.assertEqual(hook.on_stop("pi", {"cwd": str(repo), "turnStartedAt": time.time() + 120},
                                              POLICY), {})
                # 布尔不是 epoch 秒：不能因为 true 就当成 1970 年而每轮都提醒
                self.assertIn("reminder", hook.on_stop("pi", {"cwd": str(repo), "turnStartedAt": True}, POLICY))
                # NaN / Infinity 同理：都不能被当成“本轮起点”，否则交接检查永久放行
                for bad in (float("nan"), float("inf"), float("-inf")):
                    with self.subTest(turnStartedAt=bad):
                        out = hook.on_stop("pi", {"cwd": str(repo), "turnStartedAt": bad}, POLICY)
                        self.assertIn("reminder", out)

    def test_stop_without_changes_does_not_nag(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = self._repo(tmp)
            with mock.patch.object(core, "ROOT", repo):
                self.assertEqual(hook.on_stop("pi", {"cwd": str(repo)}, POLICY), {})

    def test_subagent_stop_gets_no_author_handoff_reminder(self):
        """扩展把子代理标识透传进 stop 载荷，hook 侧必须据此跳过作者交接提醒。

        未接线时子代理会话会收到作者分支的交接要求，而被要求写的是别人的交接文件。
        """
        with tempfile.TemporaryDirectory() as tmp:
            repo = self._repo(tmp)
            # 先确认这组载荷下主会话确实会提醒，否则下面的断言等于空转
            (repo / "README.md").write_text("本轮改动\n", encoding="utf-8")
            with mock.patch.object(core, "ROOT", repo):
                self.assertIn("reminder", hook.on_stop("pi", {"cwd": str(repo)}, POLICY))
                for flag in ({"isSubagent": True}, {"subagent": True}, {"agentType": "explorer"},
                             {"parentSessionId": "parent-1"}, {"parentConversationId": "conv-0"}):
                    with self.subTest(flag=flag):
                        self.assertEqual(hook.on_stop("pi", {"cwd": str(repo), **flag}, POLICY), {})


class PiSessionRootTest(IsolatedGitTestCase):
    def test_binds_worktree_cwd_and_ignores_foreign_repo(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            (base / "main").mkdir()
            (base / "other").mkdir()
            repo = init_temp_repo(str(base / "main"))
            other = init_temp_repo(str(base / "other"))
            wt = base / "wt-t035"
            git_run(repo, "worktree", "add", "-b", "task/T-035-pi-host-hooks", str(wt), "main")
            try:
                with mock.patch.object(core, "ROOT", repo):
                    hook.bind_session_root("pi", {"cwd": str(wt)})
                    self.assertEqual(Path(core.ROOT).resolve(), wt.resolve())
                    self.assertIn("分支：task/T-035-pi-host-hooks（独立 worktree）", handoff.build_brief(POLICY))
                with mock.patch.object(core, "ROOT", repo):
                    hook.bind_session_root("pi", {"cwd": str(other)})
                    self.assertEqual(Path(core.ROOT).resolve(), repo.resolve())
                    hook.bind_session_root("pi", {})
                    self.assertEqual(Path(core.ROOT).resolve(), repo.resolve())
            finally:
                git_run(repo, "worktree", "remove", "--force", str(wt))


class PiHookMainTest(unittest.TestCase):
    def _run(self, event: str, payload: dict) -> tuple[int, str]:
        buf = io.StringIO()
        argv = ["hook.py", "--cli", "pi", "--event", event]
        with mock.patch.object(sys, "argv", argv), mock.patch.object(sys, "stdin", io.StringIO(json.dumps(payload))), \
                mock.patch.object(sys, "stdout", buf):
            code = hook.main()
        return code, buf.getvalue()

    def test_main_emits_block_and_exits_zero(self):
        code, out = self._run("pre_tool", _pi_payload("bash", {"command": "cat .env"}))
        self.assertEqual(code, 0)
        self.assertIs(json.loads(out)["block"], True)

    def test_main_passes_through_on_crash(self):
        err = io.StringIO()
        with mock.patch.dict(hook.HANDLERS, {"pre_tool": mock.Mock(side_effect=RuntimeError("boom"))}), \
                mock.patch.object(sys, "stderr", err):
            code, out = self._run("pre_tool", _pi_payload("bash", {"command": "git status"}))
        self.assertEqual((code, json.loads(out)), (0, {}))
        self.assertIn("boom", err.getvalue())


class PiExtensionSourceTest(unittest.TestCase):
    """源码锚点：只守住“扩展还在、入口没被替换、规则没被复制”，行为由 index.test.ts 覆盖。"""

    def test_extension_registers_every_hooked_event(self):
        self.assertTrue(EXTENSION.is_file(), f"缺少 pi 扩展入口：{EXTENSION}")
        text = EXTENSION.read_text(encoding="utf-8")
        for event in ("tool_call", "session_start", "before_agent_start"):
            with self.subTest(event=event):
                self.assertIn(f'on("{event}"', text)
        # 必须走同一个 Python 入口，规则不得在扩展里复制一份
        self.assertIn('join("harness", "hooks", "hook.py")', text)
        self.assertIn('"--cli", "pi"', text)
        for banned in ("permissionDecision", "command_rules", "no-verify"):
            with self.subTest(banned=banned):
                self.assertNotIn(banned, text)

    def test_extension_behaviour_is_covered_by_vitest(self):
        """扩展的行为由 vitest 覆盖；这里只守住“用例还在、且被 vitest 纳入”这两件事。"""
        spec = EXTENSION.with_name("index.test.ts")
        self.assertTrue(spec.is_file(), f"缺少扩展行为单测：{spec}")
        config = (ROOT / "vite.config.ts").read_text(encoding="utf-8")
        self.assertIn(".pi/**/*.test.ts", config)


class PiScopeTest(unittest.TestCase):
    def test_pi_files_run_harness_checks(self):
        """pi 扩展是 TypeScript：前端域（lint/typecheck/vitest）与 harness 域都要跑。"""
        for path in (".pi/extensions/hx/index.ts", ".pi/extensions/hx/package.json", ".pi/settings.json"):
            with self.subTest(path=path):
                self.assertEqual(ci_scope.classify_paths([path]),
                                 {"frontend": True, "rust": False, "harness": True})


if __name__ == "__main__":
    unittest.main()
