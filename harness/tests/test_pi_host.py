"""标准 pi CLI（@mariozechner/pi-coding-agent）宿主钩子、子代理同步与扩展接线自测。"""
from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(ROOT / "harness" / "bin"))
sys.path.insert(0, str(ROOT / "harness" / "hooks"))

import ci_scope  # noqa: E402
import hook  # noqa: E402
import hx  # noqa: E402
from lib import core, handoff  # noqa: E402
from test_handoff import POLICY, RepoTestCase, _template_repo, git_run, run_hook, touch_later  # noqa: E402

EXTENSION = ROOT / ".pi" / "extensions" / "hx" / "index.ts"
SHA = "eba11f38cd4a594b6c1c3ddf880ba3707420427d"


def _pi_tool(tool_name: str, tool_input: object) -> dict:
    return {"type": "tool_call", "toolName": tool_name, "toolCallId": "tc-1", "input": tool_input}


class PiGuardTest(unittest.TestCase):
    def test_command_tools_deny_high_risk_and_allow_safe(self):
        deny_cmds = (
            "git push --force origin feat",
            "git push origin main",
            "git commit --no-verify -m x",
            "git reset --hard HEAD~1",
            "rm -rf /",
            "cat .env",
            "gh pr merge 12 --squash",
            f"gh pr merge 12 --squash --admin --match-head-commit {SHA}",
        )
        for tool in ("bash", "powershell"):
            for cmd in deny_cmds:
                with self.subTest(tool=tool, cmd=cmd):
                    out = hook.decide("pi", _pi_tool(tool, {"command": cmd}), POLICY)
                    self.assertIs(out.get("block"), True, out)
                    self.assertTrue(out.get("reason"), out)
        allow_cmds = (
            "git status",
            "bun run test",
            "cat .env.example",
            f"gh pr merge 12 --squash --delete-branch --match-head-commit {SHA}",
        )
        for tool in ("bash", "powershell"):
            for cmd in allow_cmds:
                with self.subTest(tool=tool, cmd=cmd):
                    self.assertEqual(hook.decide("pi", _pi_tool(tool, {"command": cmd}), POLICY), {})

    def test_read_ls_find_grep_secret_paths_and_globs_are_blocked(self):
        deny_cases = (
            ("read", {"path": ".env"}),
            ("read", {"path": "apps/api/.env.local"}),
            ("read", {"path": "secrets/token.txt"}),
            ("read", {"path": "certs/server.pem"}),
            ("ls", {"path": "secrets"}),
            ("ls", {"path": "apps/api/secrets"}),
            ("find", {"path": "secrets", "pattern": "*"}),
            ("find", {"pattern": "*.pem"}),
            ("find", {"pattern": "**/.env*"}),
            ("find", {"pattern": "secrets/**"}),
            ("find", {"pattern": "prod.k?y"}),
            ("grep", {"pattern": "KEY", "path": ".env"}),
            ("grep", {"pattern": "KEY", "path": "secrets"}),
            ("grep", {"pattern": "KEY", "glob": "*.pem"}),
            ("grep", {"pattern": "KEY", "glob": ".env*"}),
            ("grep", {"pattern": "KEY", "glob": "prod.k?y"}),
        )
        for tool, inp in deny_cases:
            with self.subTest(tool=tool, inp=inp):
                out = hook.decide("pi", _pi_tool(tool, inp), POLICY)
                self.assertIs(out.get("block"), True, out)
                self.assertTrue(out.get("reason"), out)

        allow_cases = (
            ("read", {"path": "AGENTS.md"}),
            ("read", {"path": "docs/secrets_guide.md"}),
            ("read", {"path": "mysecrets/readme.md"}),
            ("ls", {}),
            ("ls", {"path": "src"}),
            ("find", {"pattern": "*.ts"}),
            ("find", {"pattern": "src/**/*.rs", "path": "crates"}),
            ("find", {"pattern": "!*.pem"}),
            ("grep", {"pattern": "App", "path": "src"}),
            ("grep", {"pattern": "App", "glob": "*.tsx"}),
            ("grep", {"pattern": "App", "glob": "!*.pem"}),
            ("edit", {"path": "harness/policy.json"}),
            ("write", {"path": "AGENTS.md"}),
        )
        for tool, inp in allow_cases:
            with self.subTest(tool=tool, inp=inp):
                self.assertEqual(hook.decide("pi", _pi_tool(tool, inp), POLICY), {})

    def test_malformed_payloads_and_cross_host_tool_names_do_not_crash_or_leak(self):
        for payload in (
            {},
            {"toolName": 123, "input": {"command": "rm -rf /"}},
            {"toolName": "bash", "input": "not-a-dict"},
            {"toolName": "bash", "input": {"command": 42}},
            {"toolName": "read", "input": {"path": ["not-a-string"]}},
            {"toolName": "find", "input": {"pattern": 99}},
            # 宿主工具名隔离：pi 宿主不认 Claude/Antigravity 的工具名
            {"toolName": "Bash", "input": {"command": "git reset --hard"}},
            {"toolName": "Read", "input": {"file_path": ".env"}},
        ):
            with self.subTest(payload=payload):
                self.assertEqual(hook.decide("pi", payload, POLICY), {})

        # 反向隔离：Claude 宿主不认 pi 的小写工具名
        self.assertIsNone(hook.decide("claude", {"tool_name": "bash", "tool_input": {"command": "git reset --hard"}}, POLICY))
        self.assertIsNone(hook.decide("claude", {"tool_name": "read", "tool_input": {"path": ".env"}}, POLICY))

    def test_subagent_is_still_subject_to_pre_tool_guard(self):
        for flag in ({"isSubagent": True}, {"subagent": True}, {"agentType": "explorer"}, {"parentSessionId": "s-1"}):
            with self.subTest(flag=flag):
                out = hook.decide("pi", {**_pi_tool("bash", {"command": "cat .env"}), **flag}, POLICY)
                self.assertIs(out.get("block"), True, out)
                out_read = hook.decide("pi", {**_pi_tool("read", {"path": ".env"}), **flag}, POLICY)
                self.assertIs(out_read.get("block"), True, out_read)

    def test_pi_decisions_match_claude_and_agy_on_shared_cases(self):
        cases = (
            ("read", "Read", "read_file", {"path": ".env"}, {"file_path": ".env"}, {"Path": ".env"}),
            ("read", "Read", "read_file", {"path": "AGENTS.md"}, {"file_path": "AGENTS.md"}, {"Path": "AGENTS.md"}),
            ("grep", "Grep", "grep_search", {"pattern": "K", "glob": "*.pem"},
             {"pattern": "K", "glob": "*.pem"}, {"Query": "K", "Includes": ["*.pem"]}),
            ("grep", "Grep", "grep_search", {"pattern": "K", "glob": "*.rs"},
             {"pattern": "K", "glob": "*.rs"}, {"Query": "K", "Includes": ["*.rs"]}),
            ("bash", "Bash", "run_command", {"command": "git push --force"},
             {"command": "git push --force"}, {"CommandLine": "git push --force"}),
            ("bash", "Bash", "run_command", {"command": "git status"},
             {"command": "git status"}, {"CommandLine": "git status"}),
        )
        for pi_t, cl_t, agy_t, pi_in, cl_in, agy_in in cases:
            with self.subTest(tool=pi_t, inp=pi_in):
                pi_denied = hook.decide("pi", _pi_tool(pi_t, pi_in), POLICY).get("block") is True
                cl_out = hook.decide("claude", {"tool_name": cl_t, "tool_input": cl_in}, POLICY)
                cl_denied = (cl_out or {}).get("hookSpecificOutput", {}).get("permissionDecision") == "deny"
                agy_denied = hook.decide("agy", {"toolCall": {"name": agy_t, "args": agy_in}}, POLICY)["decision"] == "deny"
                self.assertEqual(pi_denied, cl_denied)
                self.assertEqual(pi_denied, agy_denied)


class PiLifecycleTest(RepoTestCase):
    def test_session_start_returns_brief_for_main_and_empty_for_subagent(self):
        out = hook.on_session_start("pi", {"cwd": str(self.repo)}, POLICY)
        self.assertIn("[会话启动简报]", out["brief"])
        self.assertIn("分支：main", out["brief"])
        for flag in (
            {"isSubagent": True},
            {"subagent": True},
            {"agentType": "reviewer"},
            {"parentSessionId": "s-1"},
            {"parentConversationId": "c-1"},
        ):
            with self.subTest(flag=flag):
                self.assertEqual(hook.on_session_start("pi", {"cwd": str(self.repo), **flag}, POLICY), {})

    def test_stop_blocks_dirty_tracked_tree_and_respects_loop_breakers_abort_and_subagent(self):
        self.assertEqual(hook.on_stop("pi", {}, POLICY), {})
        (self.repo / "untracked.txt").write_text("草稿\n", encoding="utf-8")
        self.assertEqual(hook.on_stop("pi", {}, POLICY), {})

        (self.repo / "README.md").write_text("半成品\n", encoding="utf-8")
        blocked = hook.on_stop("pi", {}, POLICY)
        self.assertEqual(blocked["decision"], "block")
        self.assertIn("[hx-handoff]", blocked["reason"])
        self.assertIn(".handoffs/main.md", blocked["reason"])

        # 正常结束的 stopReason（stop / length）仍会拦截（上方已验证真仓脏树拦截，这里只测 stopReason 分派）
        with mock.patch.object(handoff, "stop_check", return_value=(False, "[hx-handoff] dirty")):
            for reason in ("stop", "length", ""):
                with self.subTest(stop_reason=reason):
                    self.assertEqual(hook.on_stop("pi", {"stopReason": reason}, POLICY)["decision"], "block")

        # 续跑防死循环、异常/中断终止与子代理一律放行
        for payload in (
            {"continuationActive": True},
            {"stopReason": "aborted"},
            {"stopReason": "error"},
            {"isSubagent": True},
            {"subagent": True},
            {"agentType": "explorer"},
            {"parentSessionId": "s-1"},
            {"parentConversationId": "c-1"},
        ):
            with self.subTest(payload=payload):
                self.assertEqual(hook.on_stop("pi", payload, POLICY), {})

        # 写入更新的交接文件后放行
        hf = self.repo / ".handoffs" / "main.md"
        hf.parent.mkdir(exist_ok=True)
        hf.write_text("# 交接\n- 下一步：继续\n", encoding="utf-8")
        touch_later(hf, 5)
        self.assertEqual(hook.on_stop("pi", {}, POLICY), {})

    def test_session_root_binds_worktree_cwd_only_for_same_repo(self):
        wt = self.repo.parent / f"{self.repo.name}-pi-wt"
        git_run(self.repo, "worktree", "add", "-b", "task/T-099-pi", str(wt), "main")

        hook.bind_session_root("pi", {"cwd": str(wt)})
        self.assertEqual(Path(core.ROOT).resolve(), wt.resolve())
        self.assertIn("分支：task/T-099-pi", handoff.build_brief(POLICY))

        with tempfile.TemporaryDirectory() as other:
            other_repo = Path(other) / "other"
            shutil.copytree(_template_repo(), other_repo)
            with mock.patch.object(core, "ROOT", self.repo):
                hook.bind_session_root("pi", {"cwd": str(other_repo)})
                self.assertEqual(Path(core.ROOT).resolve(), self.repo.resolve())
                hook.bind_session_root("pi", {})
                self.assertEqual(Path(core.ROOT).resolve(), self.repo.resolve())


class PiHookSubprocessTest(unittest.TestCase):
    def test_subprocess_cli_io_and_crash_fallback(self):
        jobs = (
            ("pi", "pre_tool", _pi_tool("bash", {"command": "cat .env"})),
            ("pi", "pre_tool", _pi_tool("bash", {"command": "git status"})),
            ("pi", "session_start", {}),
            ("pi", "stop", {"continuationActive": True}),
        )
        with ThreadPoolExecutor(max_workers=4) as pool:
            r_deny, r_allow, r_start, r_stop = list(pool.map(lambda j: run_hook(*j), jobs))
        self.assertEqual(r_deny.returncode, 0, r_deny.stderr)
        self.assertIs(json.loads(r_deny.stdout)["block"], True)
        self.assertEqual((r_allow.returncode, json.loads(r_allow.stdout)), (0, {}))
        self.assertEqual(r_start.returncode, 0, r_start.stderr)
        self.assertIn("[会话启动简报]", json.loads(r_start.stdout)["brief"])
        self.assertEqual((r_stop.returncode, json.loads(r_stop.stdout)), (0, {}))

        # 异常降级：pi 侧 fail-open 返回空对象且退出码 0
        out_buf, err_buf = io.StringIO(), io.StringIO()
        argv = ["hook.py", "--cli", "pi", "--event", "pre_tool"]
        with mock.patch.object(sys, "argv", argv), \
                mock.patch.object(sys, "stdin", io.StringIO(json.dumps(_pi_tool("bash", {"command": "ls"})))), \
                mock.patch.object(sys, "stdout", out_buf), \
                mock.patch.object(sys, "stderr", err_buf), \
                mock.patch.dict(hook.HANDLERS, {"pre_tool": mock.Mock(side_effect=RuntimeError("boom"))}):
            rc = hook.main()
        self.assertEqual((rc, json.loads(out_buf.getvalue())), (0, {}))
        self.assertIn("boom", err_buf.getvalue())


class PiAgentsAndWiringTest(unittest.TestCase):
    def test_pi_agents_rendered_without_hardcoded_model(self):
        roles = core.read_json(ROOT / "harness" / "agents" / "roles.json")
        rendered = hx.render_agents()
        for name in ("planner", "explorer", "reviewer"):
            self.assertIsInstance(roles[name].get("pi"), dict, name)
            self.assertNotIn("model", roles[name]["pi"], f"{name} 不应硬编码 pi model")
            path = ROOT / ".pi" / "agents" / f"{name}.md"
            self.assertIn(path, rendered)
            self.assertTrue(path.is_file(), path)
            text = path.read_text(encoding="utf-8")
            self.assertEqual(text, rendered[path])
            self.assertIn(hx.GEN_NOTE.strip(), text)
            self.assertNotIn("\nmodel:", text)
            self.assertIn(f"tools: {roles[name]['pi']['tools']}\n", text)
        self.assertIn("thinking: high\n", (ROOT / ".pi" / "agents" / "reviewer.md").read_text(encoding="utf-8"))
        self.assertIn("thinking: high\n", (ROOT / ".pi" / "agents" / "planner.md").read_text(encoding="utf-8"))
        self.assertIn("thinking: low\n", (ROOT / ".pi" / "agents" / "explorer.md").read_text(encoding="utf-8"))

    def test_extension_wiring_and_toolchain_registration(self):
        self.assertTrue(EXTENSION.is_file(), f"缺少 pi 扩展入口：{EXTENSION}")
        self.assertTrue(EXTENSION.with_name("index.test.ts").is_file(), "缺少 pi 扩展 Vitest 单测")
        src = EXTENSION.read_text(encoding="utf-8")
        for event in ("session_start", "session_switch", "input", "before_agent_start", "tool_call", "agent_end"):
            with self.subTest(event=event):
                self.assertIn(f'on("{event}"', src)
        self.assertIn('join("harness", "hooks", "hook.py")', src)
        self.assertIn('"--cli", "pi"', src)
        # 规则只在 harness/ 维护，扩展不得复制守卫模式
        for banned in ("permissionDecision", "command_rules", "no-verify"):
            with self.subTest(banned=banned):
                self.assertNotIn(banned, src)

        self.assertIn(".pi/**/*.test.ts", (ROOT / "vite.config.ts").read_text(encoding="utf-8"))
        self.assertIn(".pi/extensions/**/*.ts", (ROOT / "tsconfig.node.json").read_text(encoding="utf-8"))

    def test_ci_scope_classifies_pi_extension_and_agents(self):
        for path in (".pi/extensions/hx/index.ts", ".pi/extensions/hx/index.test.ts", "tsconfig.node.json"):
            self.assertEqual(
                ci_scope.classify_paths([path]),
                {"frontend": True, "e2e": False, "rust": False, "harness": True, "ipc-contract": False},
                path,
            )
        self.assertEqual(
            ci_scope.classify_paths(["vite.config.ts"]),
            {"frontend": True, "e2e": True, "rust": False, "harness": True, "ipc-contract": False},
        )
        for path in (".pi/agents/reviewer.md", ".pi/settings.json"):
            self.assertEqual(
                ci_scope.classify_paths([path]),
                {"frontend": False, "e2e": False, "rust": False, "harness": True, "ipc-contract": False},
                path,
            )


if __name__ == "__main__":
    unittest.main()
