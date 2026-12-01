"""按分支隔离的会话交接闭环自测：slug、简报聚合、多分支隔离、轻量 Stop 判定、清理与双 CLI 钩子 I/O。"""
from __future__ import annotations

import contextlib
import io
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

    def test_prune_aborts_when_git_branch_listing_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_temp_repo(tmp)
            hdir = repo / ".handoffs"
            hdir.mkdir()
            other = hdir / "task__T-004.md"
            other.write_text("# 交接\n", encoding="utf-8")
            real_git = core.git

            def fake_git(*args: str):
                if args and args[0] == "for-each-ref":
                    return subprocess.CompletedProcess(["git", *args], 128, "", "fatal: lock error")
                return real_git(*args)

            with mock.patch.object(core, "ROOT", repo), mock.patch.object(core, "git", side_effect=fake_git):
                self.assertIsNone(handoff.local_branches())
                self.assertEqual(handoff.classify_handoffs("main", POLICY), ([], []))
                with self.assertRaises(core.HxError):
                    handoff.prune_stale(POLICY)
            self.assertTrue(other.exists())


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

            # 即使环境设置 HX_BASE=origin/main（CI 场景）且临时仓库无远端，也应回退 main 正确检测领先提交
            with mock.patch.object(core, "ROOT", repo), mock.patch.dict(os.environ, {"HX_BASE": "origin/main"}):
                ok, reason = handoff.stop_check(POLICY)
                self.assertFalse(ok)
                self.assertIn(".handoffs/task__T-004.md", reason)

                hf.parent.mkdir(exist_ok=True)
                hf.write_text("# 交接：T-004\n- 早期进度\n", encoding="utf-8")
                stale_ts = time.time() - 60
                os.utime(hf, (stale_ts, stale_ts))
                ok_stale, reason_stale = handoff.stop_check(POLICY)
                self.assertFalse(ok_stale)
                self.assertIn("最新提交晚于", reason_stale)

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

    def test_deleting_entire_subdirectory_still_blocks_stale_handoff(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_temp_repo(tmp)
            nested = repo / "src" / "legacy" / "deep"
            nested.mkdir(parents=True)
            (nested / "helper.ts").write_text("export const x = 1;\n", encoding="utf-8")
            git_run(repo, "add", "src")
            git_run(repo, "commit", "-m", "feat: 新增子目录文件")
            hf = repo / ".handoffs" / "main.md"
            hf.parent.mkdir(exist_ok=True)
            hf.write_text("# 交接：main\n", encoding="utf-8")
            old = time.time() - 30
            os.utime(hf, (old, old))

            shutil.rmtree(repo / "src" / "legacy")
            with mock.patch.object(core, "ROOT", repo):
                ok, reason = handoff.stop_check(POLICY)
                self.assertFalse(ok)
                self.assertIn(".handoffs/main.md", reason)

    def test_non_utf8_handoff_does_not_crash_and_blocks_stop(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_temp_repo(tmp)
            hf = repo / ".handoffs" / "main.md"
            hf.parent.mkdir(exist_ok=True)
            hf.write_bytes(b"\xff\xfe#\x00 \x00bad\x00")
            with mock.patch.object(core, "ROOT", repo):
                brief = handoff.build_brief(POLICY)
                self.assertIn("[会话启动简报]", brief)
                self.assertIn("UTF-8", brief)
                ok, reason = handoff.stop_check(POLICY)
                self.assertFalse(ok)
                self.assertIn("UTF-8", reason)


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
        import hook  # noqa: E402

        # 强制让 stop_check 失败，真正约束防死循环与非正常终止放行分支
        with mock.patch.object(handoff, "stop_check", return_value=(False, "请更新交接")):
            self.assertIsNone(hook.on_stop("claude", {"stop_hook_active": True}, POLICY))
            self.assertEqual(
                hook.on_stop("claude", {"stop_hook_active": False}, POLICY),
                {"decision": "block", "reason": "请更新交接"},
            )
            self.assertEqual(
                hook.on_stop("agy", {"continuationActive": True, "terminationReason": "NO_TOOL_CALL"}, POLICY),
                {"decision": "allow"},
            )
            self.assertEqual(
                hook.on_stop("agy", {"continuationActive": False, "terminationReason": "ERROR"}, POLICY),
                {"decision": "allow"},
            )
            self.assertEqual(
                hook.on_stop("agy", {"continuationActive": False, "terminationReason": "USER_CANCELED"}, POLICY),
                {"decision": "allow"},
            )
            self.assertEqual(
                hook.on_stop("agy", {"continuationActive": False, "terminationReason": "NO_TOOL_CALL"}, POLICY),
                {"decision": "continue", "reason": "请更新交接"},
            )
            self.assertEqual(
                hook.on_stop(
                    "agy",
                    {"continuationActive": False, "terminationReason": "NO_TOOL_CALL", "fullyIdle": False},
                    POLICY,
                ),
                {"decision": "allow"},
            )

        # 同时验证子进程端到端 I/O 协议
        r_claude = run_hook("claude", "stop", {"stop_hook_active": True})
        self.assertEqual((r_claude.returncode, r_claude.stdout, r_claude.stderr), (0, "", ""))
        r_agy = run_hook("agy", "stop", {"continuationActive": True, "terminationReason": "NO_TOOL_CALL"})
        self.assertEqual(r_agy.returncode, 0, r_agy.stderr)
        self.assertEqual(json.loads(r_agy.stdout)["decision"], "allow")
        r_err = run_hook("agy", "stop", {"continuationActive": False, "terminationReason": "ERROR"})
        self.assertEqual(json.loads(r_err.stdout)["decision"], "allow")

    def test_agy_stop_exempts_subagent_and_breaks_loop_via_transcript(self):
        import hook  # noqa: E402

        with tempfile.TemporaryDirectory() as tmp:
            t_sub = Path(tmp) / "subagent.jsonl"
            t_sub.write_text(
                "\n".join([
                    json.dumps({"step_index": 0, "type": "SYSTEM_MESSAGE", "content": "SessionStart"}),
                    json.dumps({"step_index": 1, "type": "SYSTEM_MESSAGE", "content": "[Message] sender=parent"}),
                    json.dumps({"step_index": 2, "type": "PLANNER_RESPONSE", "content": "审查完毕"}),
                ]) + "\n",
                encoding="utf-8",
            )

            t_main_blocked = Path(tmp) / "main_blocked.jsonl"
            t_main_blocked.write_text(
                "\n".join([
                    json.dumps({"step_index": 0, "type": "USER_INPUT", "content": "实现交接"}),
                    json.dumps({"step_index": 1, "type": "PLANNER_RESPONSE", "content": "改完了"}),
                    json.dumps({
                        "step_index": 2,
                        "type": "SYSTEM_MESSAGE",
                        "content": "Stop hook blocked termination: [hx-handoff] 请更新交接",
                    }),
                    json.dumps({"step_index": 3, "type": "PLANNER_RESPONSE", "content": "跳过"}),
                ]) + "\n",
                encoding="utf-8",
            )

            t_main_new_turn = Path(tmp) / "main_new_turn.jsonl"
            t_main_new_turn.write_text(
                "\n".join([
                    json.dumps({"step_index": 0, "type": "USER_INPUT", "content": "第一轮"}),
                    json.dumps({
                        "step_index": 1,
                        "type": "SYSTEM_MESSAGE",
                        "content": "Stop hook blocked termination: [hx-handoff] 请更新交接",
                    }),
                    json.dumps({"step_index": 2, "type": "USER_INPUT", "content": "第二轮继续改代码"}),
                    json.dumps({"step_index": 3, "type": "PLANNER_RESPONSE", "content": "改完第二轮"}),
                ]) + "\n",
                encoding="utf-8",
            )

            t_empty = Path(tmp) / "empty.jsonl"
            t_empty.write_text("", encoding="utf-8")

            t_main_non_stop_msgs = Path(tmp) / "main_non_stop.jsonl"
            t_main_non_stop_msgs.write_text(
                "\n".join([
                    json.dumps({"step_index": 0, "type": "USER_INPUT", "content": "修复 [hx-handoff]"}),
                    json.dumps({
                        "step_index": 1,
                        "type": "PLANNER_RESPONSE",
                        "content": "Stop hook blocked termination: [hx-handoff] 仅在回复文本中引用",
                    }),
                    json.dumps({
                        "step_index": 2,
                        "type": "SYSTEM_MESSAGE",
                        "content": (
                            "<SYSTEM_MESSAGE>\n"
                            "[Message] timestamp=2026-11-30 sender=sub content=审查报告提到\n"
                            "Stop hook blocked termination: [hx-handoff]\n"
                            "</SYSTEM_MESSAGE>"
                        ),
                    }),
                ]) + "\n",
                encoding="utf-8",
            )

            t_main_blocked_wrapped = Path(tmp) / "main_blocked_wrapped.jsonl"
            t_main_blocked_wrapped.write_text(
                "\n".join([
                    json.dumps({"step_index": 0, "type": "USER_INPUT", "content": "实现交接"}),
                    json.dumps({
                        "step_index": 1,
                        "type": "SYSTEM_MESSAGE",
                        "content": (
                            "The following is a <SYSTEM_MESSAGE> not actually sent by the user.\n\n"
                            "<SYSTEM_MESSAGE>\n"
                            "Stop hook blocked termination: [hx-handoff] 请更新交接\n"
                            "</SYSTEM_MESSAGE>"
                        ),
                    }),
                    json.dumps({"step_index": 2, "type": "PLANNER_RESPONSE", "content": "跳过"}),
                ]) + "\n",
                encoding="utf-8",
            )

            with mock.patch.object(handoff, "stop_check", return_value=(False, "[hx-handoff] 请更新交接")):
                # 不存在或空的 transcriptPath 不得放行
                for bad_tp in (str(Path(tmp) / "missing.jsonl"), str(t_empty)):
                    self.assertEqual(
                        hook.on_stop(
                            "agy",
                            {"continuationActive": False, "terminationReason": "NO_TOOL_CALL", "transcriptPath": bad_tp},
                            POLICY,
                        ),
                        {"decision": "continue", "reason": "[hx-handoff] 请更新交接"},
                    )
                # 同回合内非 Stop 拦截消息（USER_INPUT / PLANNER_RESPONSE / [Message]）引用标识不得放行
                self.assertEqual(
                    hook.on_stop(
                        "agy",
                        {
                            "continuationActive": False,
                            "terminationReason": "NO_TOOL_CALL",
                            "transcriptPath": str(t_main_non_stop_msgs),
                        },
                        POLICY,
                    ),
                    {"decision": "continue", "reason": "[hx-handoff] 请更新交接"},
                )
                # 真实 Antigravity 包裹格式的 Stop 拦截记录应放行
                self.assertEqual(
                    hook.on_stop(
                        "agy",
                        {
                            "continuationActive": False,
                            "terminationReason": "NO_TOOL_CALL",
                            "transcriptPath": str(t_main_blocked_wrapped),
                        },
                        POLICY,
                    ),
                    {"decision": "allow"},
                )
                # 只读/无 USER_INPUT 的子代理直接放行
                self.assertEqual(
                    hook.on_stop(
                        "agy",
                        {"continuationActive": False, "terminationReason": "NO_TOOL_CALL", "transcriptPath": str(t_sub)},
                        POLICY,
                    ),
                    {"decision": "allow"},
                )
                # 主会话本轮已被拦过一次，即使 continuationActive 缺失或为 False 也必须放行
                self.assertEqual(
                    hook.on_stop(
                        "agy",
                        {
                            "continuationActive": False,
                            "terminationReason": "NO_TOOL_CALL",
                            "transcriptPath": str(t_main_blocked),
                        },
                        POLICY,
                    ),
                    {"decision": "allow"},
                )
                # 进入新的 USER_INPUT 回合后，未更新交接时恢复拦截一次
                self.assertEqual(
                    hook.on_stop(
                        "agy",
                        {
                            "continuationActive": False,
                            "terminationReason": "NO_TOOL_CALL",
                            "fullyIdle": True,
                            "transcriptPath": str(t_main_new_turn),
                        },
                        POLICY,
                    ),
                    {"decision": "continue", "reason": "[hx-handoff] 请更新交接"},
                )

    def test_stop_allows_pure_readonly_tool_turns_but_blocks_mutating_or_unknown_tools(self):
        import hook  # noqa: E402

        with tempfile.TemporaryDirectory() as tmp:
            t_agy_readonly = Path(tmp) / "agy_readonly.jsonl"
            t_agy_readonly.write_text(
                "\n".join([
                    json.dumps({"step_index": 0, "type": "USER_INPUT", "content": "解释一下架构"}),
                    json.dumps({
                        "step_index": 1,
                        "type": "PLANNER_RESPONSE",
                        "tool_calls": [
                            {"name": "update_focus", "args": {}},
                            {"name": "read_file", "args": {"Path": "AGENTS.md"}},
                            {"name": "grep_search", "args": {"Query": "foo"}},
                        ],
                    }),
                    json.dumps({"step_index": 2, "type": "PLANNER_RESPONSE", "content": "架构说明如下"}),
                ]) + "\n",
                encoding="utf-8",
            )

            t_agy_mutating = Path(tmp) / "agy_mutating.jsonl"
            t_agy_mutating.write_text(
                "\n".join([
                    json.dumps({"step_index": 0, "type": "USER_INPUT", "content": "改一下配置"}),
                    json.dumps({
                        "step_index": 1,
                        "type": "PLANNER_RESPONSE",
                        "tool_calls": [
                            {"name": "read_file", "args": {"Path": "Cargo.toml"}},
                            {"name": "edit_file", "args": {"Path": "Cargo.toml"}},
                        ],
                    }),
                    json.dumps({"step_index": 2, "type": "PLANNER_RESPONSE", "content": "已修改"}),
                ]) + "\n",
                encoding="utf-8",
            )

            t_agy_cmd = Path(tmp) / "agy_cmd.jsonl"
            t_agy_cmd.write_text(
                "\n".join([
                    json.dumps({"step_index": 0, "type": "USER_INPUT", "content": "跑命令"}),
                    json.dumps({
                        "step_index": 1,
                        "type": "PLANNER_RESPONSE",
                        "tool_calls": [{"name": "run_command", "args": {"CommandLine": "git status"}}],
                    }),
                    json.dumps({"step_index": 2, "type": "PLANNER_RESPONSE", "content": "执行完成"}),
                ]) + "\n",
                encoding="utf-8",
            )

            t_agy_unknown = Path(tmp) / "agy_unknown.jsonl"
            t_agy_unknown.write_text(
                "\n".join([
                    json.dumps({"step_index": 0, "type": "USER_INPUT", "content": "未知工具"}),
                    json.dumps({
                        "step_index": 1,
                        "type": "PLANNER_RESPONSE",
                        "tool_calls": [{"name": "some_future_tool", "args": {}}],
                    }),
                ]) + "\n",
                encoding="utf-8",
            )

            t_agy_malformed_dict = Path(tmp) / "agy_malformed_dict.jsonl"
            t_agy_malformed_dict.write_text(
                "\n".join([
                    json.dumps({"step_index": 0, "type": "USER_INPUT", "content": "畸形调用"}),
                    json.dumps({"step_index": 1, "type": "PLANNER_RESPONSE", "tool_calls": [{"name": "read_file"}]}),
                    json.dumps({"step_index": 2, "type": "PLANNER_RESPONSE", "tool_calls": {"name": "run_command"}}),
                ]) + "\n",
                encoding="utf-8",
            )

            t_agy_malformed_item = Path(tmp) / "agy_malformed_item.jsonl"
            t_agy_malformed_item.write_text(
                "\n".join([
                    json.dumps({"step_index": 0, "type": "USER_INPUT", "content": "畸形元素"}),
                    json.dumps({"step_index": 1, "type": "PLANNER_RESPONSE", "tool_calls": [{"name": "read_file"}, "run_command"]}),
                ]) + "\n",
                encoding="utf-8",
            )

            t_agy_corrupt = Path(tmp) / "agy_corrupt.jsonl"
            t_agy_corrupt.write_text(
                "\n".join([
                    json.dumps({"step_index": 0, "type": "USER_INPUT", "content": "损坏行"}),
                    json.dumps({"step_index": 1, "type": "PLANNER_RESPONSE", "tool_calls": [{"name": "read_file"}]}),
                    "{broken-json-line",
                ]) + "\n",
                encoding="utf-8",
            )

            t_agy_corrupt_still_breaks_loop = Path(tmp) / "agy_corrupt_loop.jsonl"
            t_agy_corrupt_still_breaks_loop.write_text(
                "\n".join([
                    json.dumps({"step_index": 0, "type": "USER_INPUT", "content": "损坏行防死循环"}),
                    "{broken-json-line",
                    json.dumps({
                        "step_index": 1,
                        "type": "SYSTEM_MESSAGE",
                        "content": "Stop hook blocked termination: [hx-handoff] 请更新交接",
                    }),
                ]) + "\n",
                encoding="utf-8",
            )

            t_claude_readonly = Path(tmp) / "claude_readonly.jsonl"
            t_claude_readonly.write_text(
                "\n".join([
                    json.dumps({"type": "user", "message": {"role": "user", "content": "看看结构"}}),
                    json.dumps({
                        "type": "assistant",
                        "message": {
                            "role": "assistant",
                            "content": [
                                {"type": "thinking", "thinking": "check"},
                                {"type": "tool_use", "name": "Read", "input": {"file_path": "AGENTS.md"}},
                                {"type": "tool_use", "name": "Grep", "input": {"pattern": "hx"}},
                            ],
                        },
                    }),
                    json.dumps({
                        "type": "user",
                        "message": {"role": "user", "content": [{"type": "tool_result", "content": "ok"}]},
                    }),
                    json.dumps({"type": "assistant", "message": {"role": "assistant", "content": [{"type": "text", "text": "说明"}]}}),
                ]) + "\n",
                encoding="utf-8",
            )

            t_claude_edit = Path(tmp) / "claude_edit.jsonl"
            t_claude_edit.write_text(
                "\n".join([
                    json.dumps({"type": "user", "message": {"role": "user", "content": "修改文件"}}),
                    json.dumps({
                        "type": "assistant",
                        "message": {
                            "role": "assistant",
                            "content": [
                                {"type": "tool_use", "name": "Read", "input": {}},
                                {"type": "tool_use", "name": "Edit", "input": {}},
                            ],
                        },
                    }),
                ]) + "\n",
                encoding="utf-8",
            )

            t_claude_bash = Path(tmp) / "claude_bash.jsonl"
            t_claude_bash.write_text(
                "\n".join([
                    json.dumps({"type": "user", "message": {"role": "user", "content": "执行命令"}}),
                    json.dumps({
                        "type": "assistant",
                        "message": {"role": "assistant", "content": [{"type": "tool_use", "name": "Bash", "input": {}}]},
                    }),
                ]) + "\n",
                encoding="utf-8",
            )

            t_claude_unknown_tool = Path(tmp) / "claude_unknown_tool.jsonl"
            t_claude_unknown_tool.write_text(
                "\n".join([
                    json.dumps({"type": "user", "message": {"role": "user", "content": "未知工具"}}),
                    json.dumps({
                        "type": "assistant",
                        "message": {"role": "assistant", "content": [{"type": "tool_use", "name": "mcp__fs__write", "input": {}}]},
                    }),
                ]) + "\n",
                encoding="utf-8",
            )

            t_claude_mixed_block = Path(tmp) / "claude_mixed_block.jsonl"
            t_claude_mixed_block.write_text(
                "\n".join([
                    json.dumps({"type": "user", "message": {"role": "user", "content": "混合工具块"}}),
                    json.dumps({
                        "type": "assistant",
                        "message": {
                            "role": "assistant",
                            "content": [
                                {"type": "tool_use", "name": "Read", "input": {}},
                                {"type": "server_tool_use", "name": "web_search", "input": {}},
                            ],
                        },
                    }),
                ]) + "\n",
                encoding="utf-8",
            )

            t_claude_mcp_block = Path(tmp) / "claude_mcp_block.jsonl"
            t_claude_mcp_block.write_text(
                "\n".join([
                    json.dumps({"type": "user", "message": {"role": "user", "content": "MCP工具块"}}),
                    json.dumps({
                        "type": "assistant",
                        "message": {
                            "role": "assistant",
                            "content": [
                                {"type": "tool_use", "name": "Read", "input": {}},
                                {"type": "mcp_tool_use", "name": "write", "input": {}},
                            ],
                        },
                    }),
                ]) + "\n",
                encoding="utf-8",
            )

            t_claude_text_only = Path(tmp) / "claude_text_only.jsonl"
            t_claude_text_only.write_text(
                "\n".join([
                    json.dumps({"type": "user", "message": {"role": "user", "content": "纯文本回复"}}),
                    json.dumps({"type": "assistant", "message": {"role": "assistant", "content": [{"type": "text", "text": "好的"}]}}),
                ]) + "\n",
                encoding="utf-8",
            )

            t_claude_empty_content = Path(tmp) / "claude_empty_content.jsonl"
            t_claude_empty_content.write_text(
                "\n".join([
                    json.dumps({"type": "user", "message": {"role": "user", "content": "空内容"}}),
                    json.dumps({"type": "assistant", "message": {"role": "assistant", "content": []}}),
                ]) + "\n",
                encoding="utf-8",
            )

            t_claude_no_user = Path(tmp) / "claude_no_user.jsonl"
            t_claude_no_user.write_text(
                json.dumps({"type": "system", "message": {"content": "unknown"}}) + "\n",
                encoding="utf-8",
            )

            t_claude_corrupt = Path(tmp) / "claude_corrupt.jsonl"
            t_claude_corrupt.write_text(
                "\n".join([
                    json.dumps({"type": "user", "message": {"role": "user", "content": "读文件"}}),
                    json.dumps({"type": "assistant", "message": {"role": "assistant", "content": [{"type": "tool_use", "name": "Read"}]}}),
                    "{broken-line",
                ]) + "\n",
                encoding="utf-8",
            )

            t_claude_multi_then_text = Path(tmp) / "claude_multi_then_text.jsonl"
            t_claude_multi_then_text.write_text(
                "\n".join([
                    json.dumps({"type": "user", "message": {"role": "user", "content": "第一轮只读"}}),
                    json.dumps({"type": "assistant", "message": {"role": "assistant", "content": [{"type": "tool_use", "name": "Read"}]}}),
                    json.dumps({"type": "user", "message": {"role": "user", "content": "第二轮纯文本"}}),
                    json.dumps({"type": "assistant", "message": {"role": "assistant", "content": [{"type": "text", "text": "无工具"}]}}),
                ]) + "\n",
                encoding="utf-8",
            )

            t_claude_multi_then_edit = Path(tmp) / "claude_multi_then_edit.jsonl"
            t_claude_multi_then_edit.write_text(
                "\n".join([
                    json.dumps({"type": "user", "message": {"role": "user", "content": "第一轮只读"}}),
                    json.dumps({"type": "assistant", "message": {"role": "assistant", "content": [{"type": "tool_use", "name": "Read"}]}}),
                    json.dumps({"type": "user", "message": {"role": "user", "content": "第二轮改代码"}}),
                    json.dumps({"type": "assistant", "message": {"role": "assistant", "content": [{"type": "tool_use", "name": "Edit"}]}}),
                ]) + "\n",
                encoding="utf-8",
            )

            t_claude_multi_then_readonly = Path(tmp) / "claude_multi_then_readonly.jsonl"
            t_claude_multi_then_readonly.write_text(
                "\n".join([
                    json.dumps({"type": "user", "message": {"role": "user", "content": "第一轮改代码"}}),
                    json.dumps({"type": "assistant", "message": {"role": "assistant", "content": [{"type": "tool_use", "name": "Edit"}]}}),
                    json.dumps({"type": "user", "message": {"role": "user", "content": "第二轮只读问答"}}),
                    json.dumps({"type": "assistant", "message": {"role": "assistant", "content": [{"type": "tool_use", "name": "Glob"}]}}),
                ]) + "\n",
                encoding="utf-8",
            )

            with mock.patch.object(handoff, "stop_check", return_value=(False, "[hx-handoff] 请更新交接")):
                self.assertEqual(
                    hook.on_stop(
                        "agy",
                        {"continuationActive": False, "terminationReason": "NO_TOOL_CALL", "transcriptPath": str(t_agy_readonly)},
                        POLICY,
                    ),
                    {"decision": "allow"},
                )
                self.assertEqual(
                    hook.on_stop(
                        "agy",
                        {
                            "continuationActive": False,
                            "terminationReason": "NO_TOOL_CALL",
                            "transcriptPath": str(t_agy_corrupt_still_breaks_loop),
                        },
                        POLICY,
                    ),
                    {"decision": "allow"},
                )
                for tp in (t_agy_mutating, t_agy_cmd, t_agy_unknown, t_agy_malformed_dict, t_agy_malformed_item, t_agy_corrupt):
                    self.assertEqual(
                        hook.on_stop(
                            "agy",
                            {"continuationActive": False, "terminationReason": "NO_TOOL_CALL", "transcriptPath": str(tp)},
                            POLICY,
                        ),
                        {"decision": "continue", "reason": "[hx-handoff] 请更新交接"},
                        tp.name,
                    )
                for tp_allow in (t_claude_readonly, t_claude_multi_then_readonly):
                    self.assertIsNone(
                        hook.on_stop("claude", {"stop_hook_active": False, "transcript_path": str(tp_allow)}, POLICY),
                        tp_allow.name,
                    )
                for tp_block in (
                    t_claude_edit,
                    t_claude_bash,
                    t_claude_unknown_tool,
                    t_claude_mixed_block,
                    t_claude_mcp_block,
                    t_claude_text_only,
                    t_claude_empty_content,
                    t_claude_no_user,
                    t_claude_corrupt,
                    t_claude_multi_then_text,
                    t_claude_multi_then_edit,
                ):
                    self.assertEqual(
                        hook.on_stop("claude", {"stop_hook_active": False, "transcript_path": str(tp_block)}, POLICY),
                        {"decision": "block", "reason": "[hx-handoff] 请更新交接"},
                        tp_block.name,
                    )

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
