"""PreToolUse 守卫与钩子 I/O 自测：只拦截读取密钥与高危命令，写文件不拦截，不写任何状态文件。"""
from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
import json
import os
import subprocess
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "harness" / "bin"))
sys.path.insert(0, str(ROOT / "harness" / "hooks"))

import hook  # noqa: E402
from lib import core, guard  # noqa: E402

HOOK = ROOT / "harness" / "hooks" / "hook.py"
POLICY = core.load_policy()


def run_hook(cli: str, payload: dict) -> subprocess.CompletedProcess:
    env = {**os.environ, "PYTHONDONTWRITEBYTECODE": "1"}
    return subprocess.run([sys.executable, str(HOOK), "--cli", cli], input=json.dumps(payload),
                          capture_output=True, text=True, encoding="utf-8", env=env, cwd=ROOT, timeout=60)


def harness_files() -> set[str]:
    return {p.relative_to(ROOT).as_posix() for p in (ROOT / "harness").rglob("*")
            if p.is_file() and "__pycache__" not in p.parts}


class GuardTest(unittest.TestCase):
    def check(self, expected: str, **kw):
        decision, reason = guard.evaluate(policy=POLICY, **kw)
        self.assertEqual(decision, expected, f"{kw} -> {reason}")
        if expected == "deny":
            self.assertTrue(reason)

    def test_command_rules_are_exactly_the_high_risk_set(self):
        ids = {r["id"] for r in POLICY["command_rules"]}
        self.assertEqual(ids, {"no-verify", "force-push", "push-main", "reset-hard", "rm-root", "secrets-shell"})

    def test_command_rules_stay_single_line_and_readable(self):
        # 规则只求可读：超过 200 字符说明又在用正则追各种写法，应改成原生 deny 或 guard.py 里的可读判定
        for rule in POLICY["command_rules"]:
            with self.subTest(rule=rule["id"]):
                self.assertLessEqual(len(rule["pattern"]), 200)

    def test_dangerous_commands_denied(self):
        full_sha = "eba11f38cd4a594b6c1c3ddf880ba3707420427d"
        for c in ["git push --force origin feat", "git push -f origin x", "git push --force-with-lease origin x",
                  "git push -u origin --force feat",
                  "git push origin main", "git push origin HEAD:main", "git push -u origin main", "git push -u origin master",
                  "echo ok && git push origin main", "git push origin feat; git push origin main",
                  "git commit --no-verify -m x", "git config core.hooksPath /dev/null",
                  'git config core.hooksPath ""', "git config core.hookspath /dev/null",
                  "git -c core.hooksPath=/dev/null commit -m x", "git config --unset core.hooksPath",
                  "git config --unset-all core.hooksPath",
                  "HUSKY=0 git commit -m x", "git commit -n -m x", "git commit -nm x", "git commit -m x -n",
                  "git commit -sn -m x", "GIT.EXE commit -n -m x",
                  'git commit -m "x" -n', "git commit -m 'x' -n", "git -C . commit -n",
                  'git -C repo commit -m "ok" -an',
                  "git reset --hard HEAD~1", "git reset --hard",
                  "rm -rf /", "rm -rf .", "rm -rf ~", "rm -rf *", "rm -fr $HOME",
                  "Remove-Item -Recurse -Force .",
                  "bun run test; git push origin main", "bun run test; git commit --no-verify -m x",
                  "gh pr checks 12; gh pr merge 12 --squash",
                  "cat .env", "type .env.local", "Get-Content .env", "head -n 3 secrets/token.txt",
                  "cat ./secrets/prod.json"]:
            self.check("deny", command=c)

    def test_normal_commands_allowed(self):
        full_sha = "eba11f38cd4a594b6c1c3ddf880ba3707420427d"
        for c in ["git status", "git push", "git push -u origin chore/harness-slim", "git push -u origin task/T-003",
                  "git push -u origin task/T-021 && gh pr create --base main --title x",
                  "git push -u origin feat && echo --force",
                  "Set-Location 'C:/wt/task__T-001'; git push -u origin task/T-001",
                  "$env:CARGO_TARGET_DIR='C:/tmp/t'; git push -u origin task/T-001",
                  "bun run test; if ($LASTEXITCODE -eq 0) { git commit -m 'feat: x' }",
                  "cargo test --workspace; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }; git push -u origin task/T-001",
                  "git add a.ts; if ($?) { git commit -m 'feat: x' }",
                  "git add a.ts && git commit -m 'feat: x'",
                  "git commit --amend --no-edit", "git commit -m 'fix(cli): 支持 -n 参数'",
                  'git commit -m "fix(cli): 支持 -n 参数" -m "补充说明"',
                  'git commit -m "fix(guard): block commit -n"',
                  'git commit -m "fix: core.hooksPath check"',
                  'git commit -m "docs: `"use -n`" flag"',
                  'git commit -m "docs: \\"use -n\\" flag"',
                  "git commit -uno -m x", "git commit -mnote", "git commit -cn -m x",
                  "git commit -Fn -m x", "git commit -tn -m x", "git commit -Sn -m x",
                  "python -c \"print('core.hooksPath ===')\"",
                  'git add a.ts && git commit -m "fix(ui): 调整样式; 修复滚动" && git push -u origin task/T-001',
                  'git commit -m "docs: 禁用 bun test; git push"',
                  'git commit -m "docs: 禁用 `"bun test; git push`""',
                  'git commit -m "docs: ""bun test; git push"""',
                  "git commit -m 'docs: it''s bun test; git push'",
                  f"gh pr merge 12 --squash --match-head-commit {full_sha}; echo done",
                  "bun run test", "bun run test:e2e", "cargo clippy --workspace", "cargo test --workspace",
                  "rm -rf node_modules", "rm -rf dist target", "cat .env.example", "ls 2>/dev/null",
                  "git config core.hooksPath", "git config --get core.hooksPath", "git reset HEAD file.txt",
                  "git reset --soft HEAD~1", "python harness/bin/hx.py check slop"]:
            self.check("allow", command=c)

    def test_subshell_quoted_and_flag_bypasses_denied_without_false_positives(self):
        for c in [
            'bash -c "git commit -n"',
            "sh -c 'git config core.hooksPath /tmp'",
            'bash -lc "git commit -m \'ok\' -n"',
            'zsh -euc \'git commit -m "ok" -an\'',
            'pwsh -c "git commit -n"',
            'powershell -Command "git commit -n"',
            "powershell.exe -NoProfile -ExecutionPolicy Bypass -Command 'git config core.hooksPath /tmp'",
            'cmd /c "git commit -n"',
            'cmd.exe /d /s /c "git config core.hooksPath /tmp"',
            'eval "git commit -n"',
            'iex "git commit -n"',
            'Invoke-Expression "git config --unset core.hooksPath"',
            'env FOO=1 bash -c "git commit -n"',
            '& pwsh -c "git commit -n"',
            'bash -c \'sh -c "git commit -n"\'',
            'bash -c "echo ok\ngit commit -n"',
            'git commit \\\n  -n -m x',
            'git commit `\r\n  -n -m x',
            'git config "core.hooksPath" /tmp',
            'git config \'core.hooksPath\' ""',
            'git config --unset "core.hooksPath"',
            'git config set "core.hooksPath" /tmp',
            'git config unset "core.hooksPath"',
            'git config --comment "note" "core.hooksPath" /tmp',
            'git -c "core.hooksPath=/dev/null" commit -m x',
            'git commit "-n" -m "x"',
            "git commit '-an' -m \"x\"",
            'git commit "--no-verify" -m "x"',
            'Set-Location "C:\\wt\\task__T-001\\"; git commit -n -m "x"',
            'echo "a\\" ; git commit -n ; echo "b\\"',
            'bash -O extglob -c "git commit -n"',
            'bash --rcfile /dev/null -c "git commit -n"',
            'sudo -u root bash -c "git commit -n"',
            '! bash -c "git commit -n"',
            'cmd /c"git commit -n"',
            'cmd.exe /d/s/c"git config core.hooksPath /tmp"',
            'iex("git commit -n")',
            'Invoke-Expression("git commit -n")',
            'bash -c "rm -rf /"',
            "sh -c 'rm -rf .'",
            'pwsh -c "Remove-Item -Recurse -Force ."',
            'rm -rf /; echo ok',
            'git -C repo push --force origin feat',
            'git -C "C:/my repo" push origin main',
            'GIT.EXE -C . reset --hard',
        ]:
            with self.subTest(deny=c):
                self.check("deny", command=c)

        for c in [
            'git commit -m \'fix: block bash -c "git commit -n"\'',
            'git commit -m "fix(guard): block bash -c \\"git commit -n\\""',
            'echo \'bash -c "git commit -n"\'',
            'bash -c "git commit -m \'fix commit -n\'"',
            'bash -c \'git commit -m "fix commit -n"\'',
            'bash -c "git commit -m \\"fix commit -n\\""',
            'bash -c "echo \'git commit -n\'"',
            'pwsh -c "git commit -m \'fix commit -n\'"',
            'pwsh -c \'git commit -m "fix commit -n"\'',
            'pwsh -c "git commit -m `"fix commit -n`""',
            "pwsh -c 'git commit -m ''fix commit -n'''",
            'cmd /c "git commit -m \\"fix commit -n\\""',
            'cmd /c"git commit -m \\"fix commit -n\\""',
            'iex("git commit -m \'fix commit -n\'")',
            'git commit -m "-n"',
            'git commit --message "-n"',
            'git commit -m x -- "-n"',
            'git config "core.hooksPath"',
            'git config --get "core.hooksPath"',
            'git config get "core.hooksPath"',
        ]:
            with self.subTest(allow=c):
                self.check("allow", command=c)

        # 直接校验 no_verify_violation 与拒绝原因，确保钩子外直调入口同样封堵子 shell 绕过
        self.assertTrue(guard.no_verify_violation('bash -c "git commit -n"'))
        self.assertFalse(guard.no_verify_violation('git commit -m \'fix: block bash -c "git commit -n"\''))
        self.assertEqual(guard.evaluate(command='pwsh -Command "git commit -n"', policy=POLICY), ("deny", guard.NO_VERIFY_MESSAGE))

    def test_unguarded_semicolon_chain_is_left_to_pre_commit(self):
        # unsafe-ps-chain 已删除：`;` 前的检查失败时，git commit 仍会触发 pre-commit 门禁并拦下提交
        full_sha = "eba11f38cd4a594b6c1c3ddf880ba3707420427d"
        for c in ["bun run test; git commit -m 'feat: x'", "git add -A; git commit -m 'feat: x'",
                  "cargo test --workspace; git push -u origin task/T-001",
                  'Set-Location "C:\\wt\\task__T-001\\"; bun run test; git commit -m "feat: x"',
                  f"gh pr checks 12; gh pr merge 12 --squash --match-head-commit {full_sha}"]:
            self.check("allow", command=c)

    def test_merge_lock_reason_names_the_rule(self):
        _, reason = guard.evaluate(command="gh pr merge 12 --squash", policy=POLICY)
        self.assertTrue(reason.startswith("[merge-lock]"), reason)

    def test_writes_to_former_protected_paths_are_allowed(self):
        # 本地自锁已移除：harness/、.claude/、AGENTS.md 等改动交给 PR 审查
        for c in ["echo x > harness/policy.json", "sed -i s/a/b/ .claude/settings.json",
                  "cp x.json .github/workflows/ci.yml", "python -c \"open('AGENTS.md','w').write('x')\"",
                  "git rm -r harness/state"]:
            self.check("allow", command=c)

    def test_former_relaxed_rules_no_longer_block(self):
        full_sha = "eba11f38cd4a594b6c1c3ddf880ba3707420427d"
        for c in ["git tag -l", f"gh pr merge 12 --squash --match-head-commit {full_sha}", "git config --global user.name x"]:
            self.check("allow", command=c)

    def test_secret_reads_denied(self):
        for p in [".env", ".env.production", "apps/api/.env", "apps/api/.env.local", str(ROOT / ".env"),
                  "secrets/token.txt", "apps/api/secrets/token.txt", str(ROOT / "secrets" / "a" / "b.json"),
                  "certs/server.pem", "id.key", "certs/client.p12", "certs/client.pfx"]:
            self.check("deny", read_path=p)
        for p in ["AGENTS.md", str(ROOT / "harness" / "policy.json"), "src/main.tsx",
                  "docs/secrets_guide.md", "mysecrets/readme.md"]:
            self.check("allow", read_path=p)

    def test_guard_has_no_write_path_parameter(self):
        with self.assertRaises(TypeError):
            guard.evaluate(path="harness/policy.json", policy=POLICY)  # type: ignore[call-arg]


class HookIOTest(unittest.TestCase):
    _io_smoke: dict[str, subprocess.CompletedProcess] = {}

    @classmethod
    def setUpClass(cls) -> None:
        super().setUpClass()
        # 4 条完全只读的 CLI 端到端 I/O 协议冒烟并发执行，避免串行拉起 4 次 Python 进程
        jobs = (
            ("claude_deny", "claude", {"tool_name": "Bash", "tool_input": {"command": "git push --force"}}),
            ("claude_allow", "claude", {"tool_name": "Bash", "tool_input": {"command": "git status"}}),
            ("agy_deny", "agy", {"toolCall": {"name": "run_command", "args": {"CommandLine": "git reset --hard"}}}),
            ("agy_allow", "agy", {"toolCall": {"name": "run_command", "args": {"CommandLine": "bun run test"}}}),
        )
        with ThreadPoolExecutor(max_workers=4) as pool:
            cls._io_smoke = {k: r for (k, _, _), r in zip(jobs, pool.map(lambda j: run_hook(j[1], j[2]), jobs))}

    def test_claude_deny_shape(self):
        r = self._io_smoke["claude_deny"]
        self.assertEqual(r.returncode, 0, r.stderr)
        out = json.loads(r.stdout)
        self.assertEqual(out["hookSpecificOutput"]["hookEventName"], "PreToolUse")
        self.assertEqual(out["hookSpecificOutput"]["permissionDecision"], "deny")
        self.assertIn("force-push", out["hookSpecificOutput"]["permissionDecisionReason"])

    def test_claude_allow_is_silent(self):
        r = self._io_smoke["claude_allow"]
        self.assertEqual((r.returncode, r.stdout, r.stderr), (0, "", ""))

    def test_claude_read_secret_denied(self):
        out = hook.decide("claude", {"tool_name": "Read", "tool_input": {"file_path": str(ROOT / ".env")}}, POLICY)
        self.assertEqual(out["hookSpecificOutput"]["permissionDecision"], "deny")

    def test_claude_write_to_harness_not_blocked(self):
        for tool in ("Edit", "Write"):
            out = hook.decide("claude", {"tool_name": tool, "tool_input": {"file_path": str(ROOT / "AGENTS.md")}}, POLICY)
            self.assertIsNone(out, tool)

    def test_agy_shapes(self):
        for key, expected in (("agy_deny", "deny"), ("agy_allow", "allow")):
            r = self._io_smoke[key]
            self.assertEqual((r.returncode, json.loads(r.stdout)["decision"]), (0, expected), key)

        cases = [
            ({"name": "run_command", "args": {"CommandLine": "git reset --hard"}}, "deny"),
            ({"name": "run_command", "args": {"CommandLine": "bun run test"}}, "allow"),
            ({"name": "read_file", "args": {"Path": str(ROOT / ".env")}}, "deny"),
            ({"name": "view_file", "args": {"AbsolutePath": str(ROOT / "secrets" / "t.txt")}}, "deny"),
            ({"name": "view_file", "args": {"AbsolutePath": str(ROOT / "AGENTS.md")}}, "allow"),
            ({"name": "grep_search", "args": {"SearchPath": str(ROOT / ".env"), "Query": "KEY"}}, "deny"),
            ({"name": "grep_search", "args": {"SearchPath": str(ROOT / "secrets"), "Query": "token"}}, "deny"),
            ({"name": "grep_search", "args": {"SearchPath": str(ROOT), "Query": "BEGIN", "Includes": ["*.pem"]}}, "deny"),
            ({"name": "grep_search", "args": {"SearchPath": str(ROOT), "Query": "x", "Includes": ["!*.pem", "*.ts"]}}, "allow"),
            ({"name": "grep_search", "args": {"SearchPath": str(ROOT / "src"), "Query": "App"}}, "allow"),
            ({"name": "write_to_file", "args": {"TargetFile": str(ROOT / "harness" / "policy.json")}}, "allow"),
        ]
        for call, expected in cases:
            out = hook.decide("agy", {"toolCall": call}, POLICY)
            self.assertEqual(out["decision"], expected, call)

    def test_hook_configs_register_expected_events(self):
        claude = core.read_json(ROOT / ".claude" / "settings.json")
        self.assertEqual(set(claude["hooks"]), {"SessionStart", "PreToolUse", "Stop"})
        matcher = claude["hooks"]["PreToolUse"][0]["matcher"].split("|")
        self.assertEqual(set(matcher), {"Bash", "PowerShell", "Read", "Grep", "Glob"})
        self.assertIn("--event pre_tool", claude["hooks"]["PreToolUse"][0]["hooks"][0]["command"])
        self.assertIn("--event session_start", claude["hooks"]["SessionStart"][0]["hooks"][0]["command"])
        self.assertIn("--event stop", claude["hooks"]["Stop"][0]["hooks"][0]["command"])

        agy = core.read_json(ROOT / ".agents" / "hooks.json")
        events = {ev for group in agy.values() for ev in group}
        self.assertEqual(events, {"SessionStart", "PreToolUse"})
        self.assertNotIn("Stop", agy.get("hx-handoff", {}))
        self.assertEqual(len(agy["hx-guard"]["PreToolUse"]), 1)
        self.assertEqual(agy["hx-guard"]["PreToolUse"][0]["matcher"], "run_command")
        self.assertIn("--event pre_tool", agy["hx-guard"]["PreToolUse"][0]["hooks"][0]["command"])
        self.assertIn("--event session_start", agy["hx-handoff"]["SessionStart"][0]["command"])

    def test_claude_permissions_align_with_policy(self):
        perms = core.read_json(ROOT / ".claude" / "settings.json")["permissions"]
        self.assertIn("Bash(git push)", perms["allow"])
        self.assertIn("Bash(git push -u origin *)", perms["allow"])
        self.assertNotIn("Bash(git push -u origin task/*)", perms["allow"])
        expected_deny = {
            f"Read(**/{p}**)" if p.endswith("/") else f"Read(**/{p})"
            for p in POLICY["secrets"]
        }
        self.assertTrue(expected_deny.issubset(set(perms["deny"])),
                        f"missing: {sorted(expected_deny - set(perms['deny']))}")
        for old in ("Read(./.env)", "Read(./.env.*)", "Read(./secrets/**)"):
            self.assertNotIn(old, perms["deny"])
        # 原生 deny 优先：强推（含 --force-with-lease）、硬重置、绕过钩子、--admin 合并不靠钩子正则也会被拒
        for rule in ("Bash(git push --force*)", "Bash(git push *--force*)", "Bash(git reset --hard*)",
                     "Bash(*--no-verify*)", "Bash(git commit -n*)", "Bash(gh pr merge *--admin*)"):
            self.assertIn(rule, perms["deny"])
        gitignore_lines = {line.strip() for line in (ROOT / ".gitignore").read_text(encoding="utf-8").splitlines()}
        for secret_pat in POLICY["secrets"]:
            self.assertIn(secret_pat, gitignore_lines, f".gitignore 缺少密钥模式：{secret_pat}")


class NoStateTest(unittest.TestCase):
    """钩子与 hx 不再维护 harness/state/；测试和运行都不能往仓库里写记账文件。"""

    def test_sources_do_not_reference_state_dir(self):
        for f in list((ROOT / "harness" / "bin").rglob("*.py")) + [HOOK]:
            text = f.read_text(encoding="utf-8")
            self.assertNotIn("harness/state", text, f)
            self.assertNotIn('"state"', text, f)

    def test_hook_and_hx_runs_leave_harness_untouched(self):
        before = harness_files()
        env = {**os.environ, "PYTHONDONTWRITEBYTECODE": "1", "HX_NO_GH": "1"}
        jobs: list[tuple[list[str], str | None]] = [
            ([sys.executable, str(HOOK), "--cli", "claude"], json.dumps({"tool_name": "Bash", "tool_input": {"command": "git push --force"}})),
            ([sys.executable, str(HOOK), "--cli", "agy"], json.dumps({"toolCall": {"name": "run_command", "args": {"CommandLine": "ls"}}})),
            ([sys.executable, str(HOOK), "--cli", "pi"], json.dumps({"toolName": "bash", "input": {"command": "git status"}})),
        ]
        for cli in ("claude", "agy", "pi"):
            for ev in ("session_start", "stop"):
                p = {"stop_hook_active": True} if (cli == "claude" and ev == "stop") else {"continuationActive": True}
                jobs.append(([sys.executable, str(HOOK), "--cli", cli, "--event", ev], json.dumps(p)))
        jobs.append(([sys.executable, str(ROOT / "harness" / "bin" / "hx.py"), "check", "pr-size"], None))
        jobs.append(([sys.executable, str(ROOT / "harness" / "bin" / "hx.py"), "sync-agents", "--check"], None))

        def run_job(item: tuple[list[str], str | None]) -> subprocess.CompletedProcess:
            cmd, stdin = item
            return subprocess.run(
                cmd, input=stdin, capture_output=True, text=True, encoding="utf-8", env=env, cwd=ROOT, timeout=60
            )

        with ThreadPoolExecutor(max_workers=len(jobs)) as pool:
            for job, res in zip(jobs, pool.map(run_job, jobs)):
                self.assertEqual(res.returncode, 0, f"{job[0]} -> {res.stdout}{res.stderr}")
        self.assertEqual(harness_files(), before)


if __name__ == "__main__":
    unittest.main()
