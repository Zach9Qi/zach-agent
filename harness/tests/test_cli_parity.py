"""Claude Code 与 Antigravity 两侧 harness 行为对齐，以及代理自行合并的守卫约束。"""
from __future__ import annotations

import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "harness" / "bin"))
sys.path.insert(0, str(ROOT / "harness" / "hooks"))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import hook  # noqa: E402
from lib import core, guard  # noqa: E402
from test_handoff import POLICY  # noqa: E402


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
            # pr 与 merge 之间只认选项：其他子命令参数里出现 merge 一词不是合并
            'gh pr create --base main --title "fix: merge lock 误拦" --body x',
            'gh pr comment 12 --body "LGTM, ready to merge"',
            "gh pr edit 12 --add-label merge-queue",
            'gh issue comment 5 --body "see pr merge flow"',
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

    def test_merge_guard_blocks_subshell_comment_and_quoted_pin_spoofing(self):
        s = self.SHA
        for c in [
            'bash -c "gh pr merge 12 --squash"',
            "sh -c 'gh pr merge 12 --squash'",
            'pwsh -c "gh pr merge 12 --squash"',
            'powershell -NoProfile -Command "gh pr merge 12 --squash"',
            'cmd /c "gh pr merge 12 --squash"',
            'cmd /c"gh pr merge 12 --squash"',
            'iex("gh pr merge 12 --squash")',
            'bash -O extglob -c "gh pr merge 12 --squash"',
            'sudo -u root bash -c "gh pr merge 12 --squash"',
            '! bash -c "gh pr merge 12 --squash"',
            f'bash -c "gh pr merge 12 --squash" -- --match-head-commit {s}',
            f'pwsh -Command "gh pr merge 12 --squash --admin --match-head-commit {s}"',
            'bash -c \'sh -c "gh pr merge 12 --squash"\'',
            f"gh pr merge 12 --squash # --match-head-commit {s}",
            f'gh pr merge 12 --squash --body "--match-head-commit {s}"',
            f'gh pr merge 12 --squash --body "foo \\`" --match-head-commit {s}"',
            f'sh -c \'gh pr merge 12 --squash --body "--match-head-commit {s}"\'',
            f'python -c "os.system(\'gh pr merge 12 --squash\')" -- --match-head-commit {s}',
        ]:
            with self.subTest(deny=c):
                self.check("deny", c)
        for c in [
            f'bash -c "gh pr merge 12 --squash --match-head-commit {s}"',
            f"sh -c 'gh pr merge 12 --squash --delete-branch --match-head-commit {s}'",
            f'pwsh -Command "gh pr merge 12 --squash --match-head-commit \'{s}\'"',
            f'gh pr merge 12 --squash --body "Fixes #12" --match-head-commit {s}',
            f'gh pr merge 12 --squash --match-head-commit "{s}"',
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

    def test_claude_and_pi_keep_full_guards_while_agy_narrows_to_run_command(self):
        claude = core.read_json(ROOT / ".claude" / "settings.json")
        self.assertEqual(set(claude["hooks"]), {"SessionStart", "PreToolUse", "Stop"})
        matcher = claude["hooks"]["PreToolUse"][0]["matcher"].split("|")
        for tool in ("Bash", "PowerShell", "Read", "Grep", "Glob"):
            self.assertIn(tool, matcher)

        pi_ext = (ROOT / ".pi" / "extensions" / "hx" / "index.ts").read_text(encoding="utf-8")
        for snippet in (
            'on("session_start"',
            'on("tool_call"',
            'on("agent_end"',
            'CMD_TOOLS = new Set(["bash", "powershell"])',
            'PATH_TOOLS = new Set(["read", "grep", "find", "ls"])',
        ):
            self.assertIn(snippet, pi_ext)

        agy = core.read_json(ROOT / ".agents" / "hooks.json")
        agy_events = {ev for group in agy.values() for ev in group}
        self.assertEqual(agy_events, {"SessionStart", "PreToolUse"})
        self.assertNotIn("Stop", agy.get("hx-handoff", {}))
        self.assertEqual(agy["hx-guard"]["PreToolUse"][0]["matcher"], "run_command")

        # CODEOWNERS 须与受保护规则目录对齐，含 /.pi/；settings.json 不再残留 pnpm
        codeowners = (ROOT / ".github" / "CODEOWNERS").read_text(encoding="utf-8")
        self.assertIn("/.pi/", codeowners)
        self.assertNotIn("Bash(pnpm *)", claude["permissions"]["allow"])

    def test_glob_find_and_list_dir_secret_blocking_parity_across_claude_and_agy(self):
        for inp in (
            {"pattern": "*.pem"},
            {"pattern": "**/.env*"},
            {"pattern": "*", "path": "secrets"},
        ):
            with self.subTest(claude_glob=inp):
                out = hook.decide("claude", {"tool_name": "Glob", "tool_input": inp}, POLICY)
                self.assertEqual((out or {}).get("hookSpecificOutput", {}).get("permissionDecision"), "deny")
        self.assertIsNone(hook.decide("claude", {"tool_name": "Glob", "tool_input": {"pattern": "*.ts", "path": "src"}}, POLICY))

        for call in (
            {"name": "find_by_name", "args": {"SearchDirectory": "secrets", "Pattern": "*"}},
            {"name": "find_by_name", "args": {"SearchDirectory": ".", "Pattern": "*.pem"}},
            {"name": "find_by_name", "args": {"SearchDirectory": ".", "Extensions": ["pem"]}},
            {"name": "list_dir", "args": {"DirectoryPath": "secrets"}},
            {"name": "list_dir", "args": {"DirectoryPath": "apps/api/secrets"}},
        ):
            with self.subTest(agy_deny=call):
                self.assertEqual(hook.decide("agy", {"toolCall": call}, POLICY)["decision"], "deny")
        for call in (
            {"name": "find_by_name", "args": {"SearchDirectory": "src", "Pattern": "*.tsx"}},
            {"name": "find_by_name", "args": {"SearchDirectory": "src", "Extensions": ["ts", "tsx"]}},
            {"name": "list_dir", "args": {"DirectoryPath": "src"}},
        ):
            with self.subTest(agy_allow=call):
                self.assertEqual(hook.decide("agy", {"toolCall": call}, POLICY)["decision"], "allow")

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
            # 字面前缀已含点、后缀用通配写出
            "prod.k?y", "server.p[e]m", "id.ke?", "id.ke[y]", "certs/client.p1?", "a.pf[x]",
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
            "server.*", "*.py", "prod.k*.md",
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


if __name__ == "__main__":
    unittest.main()
