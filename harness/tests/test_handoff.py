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
sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(ROOT / "harness" / "bin"))
sys.path.insert(0, str(ROOT / "harness" / "hooks"))

import hx  # noqa: E402
from git_env import IsolatedGitTestCase  # noqa: E402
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


class BriefAndMultiBranchTest(IsolatedGitTestCase):
    def test_feature_branch_brief_is_thin_by_default_and_expands_on_flags(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_temp_repo(tmp)
            git_run(repo, "checkout", "-b", "task/T-004-runtime")
            git_run(repo, "checkout", "main")
            git_run(repo, "checkout", "-b", "task/T-005-ui")
            (repo / "README.md").write_text("feature commit\n", encoding="utf-8")
            git_run(repo, "add", "README.md")
            git_run(repo, "commit", "-m", "feat(ui): 搭建双栏基础布局")

            hdir = repo / ".handoffs"
            hdir.mkdir()
            (hdir / "task__T-004-runtime.md").write_text(
                "# 交接：task/T-004-runtime\n\n- 状态：进行中\n\n## 下一步\n1. 补齐中断测试\n",
                encoding="utf-8",
            )
            (hdir / "task__T-005-ui.md").write_text(
                "# 交接：task/T-005-ui\n\n"
                "- 更新时间：2026-12-01 16:00\n"
                "- 状态：待审查\n\n"
                "## 当前进展\n"
                "- 已提交历史明细：完成双栏骨架与 455 项旧测试\n\n"
                "## 现场与阻塞\n"
                "- 待确认顶栏拖拽区高度\n\n"
                "## 下一步\n"
                "1. 跑 e2e 验收\n\n"
                "## 待人类决定\n"
                "- 确认暗色主题分割线透明度\n",
                encoding="utf-8",
            )
            (hdir / "task__T-999-deleted.md").write_text(
                "# 交接：task/T-999-deleted\n\n- 状态：已收尾\n", encoding="utf-8",
            )

            with mock.patch.object(core, "ROOT", repo):
                brief = handoff.build_brief(POLICY)
                brief_full = handoff.build_brief(POLICY, full=True)
                brief_all = handoff.build_brief(POLICY, include_all=True)

            # 默认薄简报：只含本分支锚点、未合并提交、匹配到的自身 spec、交接核心摘要与按需指针
            self.assertIn("分支：task/T-005-ui", brief)
            self.assertNotIn("（独立 worktree）", brief)
            self.assertIn("feat(ui): 搭建双栏基础布局", brief)
            self.assertNotIn("chore: 初始化测试仓库", brief)
            self.assertIn("T-005", brief)
            self.assertIn("docs/specs/T-005.md", brief)
            self.assertNotIn("T-004", brief)
            self.assertNotIn("M1 桌面助手执行计划", brief)
            self.assertIn("待审查", brief)
            self.assertIn("待确认顶栏拖拽区高度", brief)
            self.assertIn("跑 e2e 验收", brief)
            self.assertIn("确认暗色主题分割线透明度", brief)
            self.assertNotIn("已提交历史明细", brief)
            self.assertNotIn("补齐中断测试", brief)
            self.assertNotIn("T-999-deleted", brief)
            self.assertIn("--full", brief)
            self.assertIn("--all", brief)
            self.assertIn("--prune", brief)

            # --full 展开当前分支完整交接正文
            self.assertIn("已提交历史明细", brief_full)
            self.assertNotIn("补齐中断测试", brief_full)

            # --all 展开同工作区其他活跃分支摘要与全局待办/执行计划
            self.assertIn("task/T-004-runtime", brief_all)
            self.assertIn("补齐中断测试", brief_all)
            self.assertIn("T-004", brief_all)
            self.assertIn("M1 桌面助手执行计划", brief_all)
            self.assertNotIn("T-999-deleted", brief_all)

    def test_digest_ignores_none_placeholders_and_caps_branch_commits(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_temp_repo(tmp)
            git_run(repo, "checkout", "-b", "chore/many-commits")
            for idx in range(1, 5):
                (repo / "README.md").write_text(f"v{idx}\n", encoding="utf-8")
                git_run(repo, "add", "README.md")
                git_run(repo, "commit", "-m", f"chore: 提交第 {idx} 步")
            hdir = repo / ".handoffs"
            hdir.mkdir()
            (hdir / "chore__many-commits.md").write_text(
                "# 交接：chore/many-commits\n\n"
                "- 状态：进行中\n\n"
                "## 现场与阻塞\n"
                "- 无\n\n"
                "## 下一步\n"
                "1. 跑完门禁\n\n"
                "## 待人类决定\n"
                "- 无\n",
                encoding="utf-8",
            )
            with mock.patch.object(core, "ROOT", repo):
                brief = handoff.build_brief(POLICY)

            self.assertIn("共 4 条，仅列最近 3 条", brief)
            self.assertIn("提交第 4 步", brief)
            self.assertNotIn("提交第 1 步", brief)
            self.assertNotIn("现场与阻塞", brief)
            self.assertNotIn("待人类决定", brief)
            self.assertIn("跑完门禁", brief)

            # 自由格式交接回退提取前两行
            digest = handoff.extract_handoff_digest("# 随手记\n\n- 待查并发锁问题\n- 明日补集成测试\n")
            self.assertEqual(digest, ["- 待查并发锁问题", "- 明日补集成测试"])

            # 下划线分隔的任务分支名也能匹配对应 spec，粘连字母数字不得误匹配
            with mock.patch.object(core, "ROOT", repo):
                for matched_branch in ("task/T-005_ui", "feat/v1_T-005"):
                    row = handoff.match_branch_task(matched_branch)
                    self.assertIsNotNone(row, matched_branch)
                    self.assertEqual(row["id"], "T-005")
                for unmatched_branch in ("feat/AT-005", "task/T-005x"):
                    self.assertIsNone(handoff.match_branch_task(unmatched_branch), unmatched_branch)

    def test_brief_marks_complete_handoff_without_reread_prompt_and_flags_omissions(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_temp_repo(tmp)
            hdir = repo / ".handoffs"
            hdir.mkdir()
            hf = hdir / "main.md"

            # 1. 精简交接：所有实质内容都已完整呈现，不得诱导重读或 --full
            hf.write_text(
                "# 交接：main\n\n"
                "- 更新时间：2026-12-01 19:00\n"
                "- 状态：已收尾（PR #21 已合并）\n\n"
                "## 现场与阻塞\n"
                "- 工作区干净，5 项独立任务待开工。\n\n"
                "## 下一步\n"
                "1. 推进 T-011\n"
                "2. 并行开 worktree 推进 T-014\n\n"
                "## 待人类决定\n"
                "- 无\n",
                encoding="utf-8",
            )
            with mock.patch.object(core, "ROOT", repo):
                complete_brief = handoff.build_brief(POLICY)
            self.assertIn("已完整展示，无需重读 .handoffs/main.md", complete_brief)
            self.assertNotIn("--full", complete_brief)

            # 1b. 自由格式短交接（无二级标题且未超限）也属于完整展示
            hf.write_text("# 随手记\n\n- 待查并发锁问题\n- 明日补集成测试\n", encoding="utf-8")
            with mock.patch.object(core, "ROOT", repo):
                freeform_brief = handoff.build_brief(POLICY)
            self.assertIn("已完整展示，无需重读 .handoffs/main.md", freeform_brief)
            self.assertNotIn("--full", freeform_brief)

            # 2. 各类省略场景：覆盖所有段落的超长截断、超条数、历史段、头部备注、非首行一级标题与三级标题 -> 必须提示 --full
            omitted_cases = {
                "long_status": f"# 交接：main\n\n- 状态：{'超长状态说明' * 25}\n",
                "duplicate_status": "# 交接：main\n\n- 状态：进行中\n- 状态：补充说明\n",
                "long_block": (
                    "# 交接：main\n\n- 状态：进行中\n\n## 现场与阻塞\n"
                    f"- {'超长现场细节' * 25}\n"
                ),
                "too_many_blocks": (
                    "# 交接：main\n\n- 状态：进行中\n\n## 现场与阻塞\n"
                    "- 阻塞一\n- 阻塞二\n- 阻塞三\n"
                ),
                "long_next": (
                    "# 交接：main\n\n- 状态：进行中\n\n## 下一步\n"
                    f"1. {'超长下一步计划' * 25}\n"
                ),
                "too_many_next": (
                    "# 交接：main\n\n- 状态：进行中\n\n## 下一步\n"
                    "1. 第一步\n2. 第二步\n3. 第三步\n4. 第四步\n"
                ),
                "long_decision": (
                    "# 交接：main\n\n- 状态：进行中\n\n## 待人类决定\n"
                    f"- {'超长待决事项' * 25}\n"
                ),
                "too_many_decisions": (
                    "# 交接：main\n\n- 状态：进行中\n\n## 待人类决定\n"
                    "- 决定一\n- 决定二\n- 决定三\n- 决定四\n"
                ),
                "long_fallback": f"# 随手记\n\n- {'超长自由备注' * 20}\n",
                "too_many_fallback": "# 随手记\n\n- 第一条\n- 第二条\n- 第三条\n",
                "history_section": (
                    "# 交接：main\n\n- 状态：进行中\n\n## 当前进展\n"
                    "- 旧提交历史详情\n\n## 下一步\n1. 继续实现\n"
                ),
                "head_extra_note": (
                    "# 交接：main\n\n- 状态：进行中\n- 头部额外备注\n\n## 下一步\n1. 继续实现\n"
                ),
                "mid_body_h1": (
                    "# 交接：main\n\n- 状态：进行中\n\n## 现场与阻塞\n"
                    "# 注意先清 cache 再复现\n- 端口被占用\n"
                ),
                "second_h1": "# 交接：main\n# 补充主标题\n\n- 状态：进行中\n",
                "sub_heading": (
                    "# 交接：main\n\n- 状态：进行中\n\n## 现场与阻塞\n### 子分组\n- 阻塞一\n"
                ),
            }
            for name, content in omitted_cases.items():
                hf.write_text(content, encoding="utf-8")
                with mock.patch.object(core, "ROOT", repo):
                    omitted_brief = handoff.build_brief(POLICY)
                self.assertIn("--full", omitted_brief, name)
                self.assertNotIn("无需重读", omitted_brief, name)

            # 公开 extract_handoff_digest 保持返回 list[str] 兼容
            self.assertIsInstance(handoff.extract_handoff_digest(hf.read_text(encoding="utf-8")), list)

    def test_main_branch_brief_shows_single_head_and_omits_empty_tasks(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_temp_repo(tmp)
            (repo / "README.md").write_text("second\n", encoding="utf-8")
            git_run(repo, "add", "README.md")
            git_run(repo, "commit", "-m", "chore: 第二条主干提交")

            with mock.patch.object(core, "ROOT", repo):
                brief_with_tasks = handoff.build_brief(POLICY)

            self.assertIn("分支：main", brief_with_tasks)
            self.assertNotIn("（独立 worktree）", brief_with_tasks)
            self.assertIn("chore: 第二条主干提交", brief_with_tasks)
            self.assertNotIn("chore: 初始化测试仓库", brief_with_tasks)
            self.assertIn("T-004", brief_with_tasks)
            self.assertIn("M1 桌面助手执行计划", brief_with_tasks)

            # 所有任务完成后，不再输出空的待办占位段落
            (repo / "docs" / "specs" / "README.md").write_text(
                "---\nstatus: active\nupdated: 2026-12-01\n---\n\n"
                "| 任务 | 规格 | 状态 | 风险 | 依赖 |\n"
                "|---|---|---|---|---|\n"
                "| T-001 | [骨架](T-001.md) | done | low | - |\n",
                encoding="utf-8",
            )
            with mock.patch.object(core, "ROOT", repo):
                brief_done = handoff.build_brief(POLICY)
            self.assertNotIn("待办任务", brief_done)
            self.assertNotIn("无（已登记任务全部完成）", brief_done)

    def test_compact_brief_is_minimal_anchor(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_temp_repo(tmp)
            hdir = repo / ".handoffs"
            hdir.mkdir()
            (hdir / "main.md").write_text(
                "# 交接：main\n\n- 状态：等待拆 spec\n\n## 当前进展\n- 很长的历史明细\n\n## 下一步\n1. 拆写 T-011\n",
                encoding="utf-8",
            )
            with mock.patch.object(core, "ROOT", repo):
                compact = handoff.build_brief(POLICY, compact=True)
            self.assertIn("[会话启动简报]", compact)
            self.assertIn("等待拆 spec", compact)
            self.assertIn("拆写 T-011", compact)
            self.assertNotIn("很长的历史明细", compact)
            self.assertNotIn("M1 桌面助手执行计划", compact)
            self.assertNotIn("T-004", compact)
            self.assertNotIn("chore: 初始化测试仓库", compact)

    def test_dirty_files_list_and_truncation_differ_between_default_and_compact(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_temp_repo(tmp)
            for idx in range(1, 13):
                (repo / f"file_{idx:02d}.txt").write_text(f"d{idx}\n", encoding="utf-8")
            with mock.patch.object(core, "ROOT", repo):
                normal = handoff.build_brief(POLICY)
                compact = handoff.build_brief(POLICY, compact=True)

            self.assertIn("工作区：12 个改动文件", normal)
            self.assertIn("未提交改动：", normal)
            self.assertIn("file_10.txt", normal)
            self.assertNotIn("file_11.txt", normal)
            self.assertIn("其余 2 个略", normal)

            self.assertIn("工作区：12 个改动文件", compact)
            self.assertIn("未提交改动：", compact)
            self.assertIn("file_05.txt", compact)
            self.assertNotIn("file_06.txt", compact)
            self.assertIn("其余 7 个略", compact)

    def test_worktree_handoffs_are_isolated_per_worktree(self):
        with tempfile.TemporaryDirectory() as tmp:
            base_dir = Path(tmp)
            main_dir = base_dir / "main-repo"
            main_dir.mkdir()
            repo = init_temp_repo(str(main_dir))
            main_hdir = repo / ".handoffs"
            main_hdir.mkdir()
            (main_hdir / "main.md").write_text(
                "# 交接：main\n\n- 状态：主工作区状态\n\n## 下一步\n1. 主工作区下一步\n",
                encoding="utf-8",
            )
            stale_in_main = main_hdir / "task__T-999-deleted.md"
            stale_in_main.write_text("# 交接：已删分支\n", encoding="utf-8")

            wt_dir = base_dir / "wt-t004"
            git_run(repo, "worktree", "add", "-b", "task/T-004-runtime", str(wt_dir), "main")
            try:
                with mock.patch.object(core, "ROOT", wt_dir):
                    self.assertEqual(handoff.handoff_dir(POLICY), wt_dir / ".handoffs")
                    brief_wt = handoff.build_brief(POLICY)
                    self.assertIn("分支：task/T-004-runtime（独立 worktree）", brief_wt)
                    self.assertNotIn("主工作区状态", brief_wt)
                    self.assertNotIn("主工作区下一步", brief_wt)
                    self.assertNotIn("--all", brief_wt)
                    self.assertNotIn("--prune", brief_wt)

                    # 子 worktree 改动文件后，仅检查子 worktree 自己的 .handoffs/
                    (wt_dir / "README.md").write_text("wt change\n", encoding="utf-8")
                    ok_missing, reason_missing = handoff.stop_check(POLICY)
                    self.assertFalse(ok_missing)
                    self.assertIn(".handoffs/task__T-004-runtime.md", reason_missing)

                    wt_hf = wt_dir / ".handoffs" / "task__T-004-runtime.md"
                    wt_hf.parent.mkdir(exist_ok=True)
                    wt_hf.write_text("# 交接：T-004\n\n- 状态：进行中\n\n## 下一步\n1. 写单测\n", encoding="utf-8")
                    ok_done, reason_done = handoff.stop_check(POLICY)
                    self.assertTrue(ok_done, reason_done)

                    # 子 worktree 的 prune 不得触碰主工作区的旧交接
                    removed_wt = handoff.prune_stale(POLICY)
                    self.assertEqual(removed_wt, [])

                self.assertFalse((main_hdir / "task__T-004-runtime.md").exists())
                self.assertTrue(stale_in_main.exists())
            finally:
                git_run(repo, "worktree", "remove", "--force", str(wt_dir))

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


class StopCheckTest(IsolatedGitTestCase):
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


class HookSessionAndStopIOTest(IsolatedGitTestCase):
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

    def test_session_start_skips_subagents_and_handles_compact_source(self):
        import hook  # noqa: E402

        with tempfile.TemporaryDirectory() as tmp:
            t_sub = Path(tmp) / "sub.jsonl"
            t_sub.write_text(
                json.dumps({"step_index": 0, "type": "SYSTEM_MESSAGE", "content": "[Message] sender=parent"}) + "\n",
                encoding="utf-8",
            )
            t_main = Path(tmp) / "main.jsonl"
            t_main.write_text(
                json.dumps({"step_index": 0, "type": "USER_INPUT", "content": "开始任务"}) + "\n",
                encoding="utf-8",
            )
            t_main_corrupt = Path(tmp) / "main_corrupt.jsonl"
            t_main_corrupt.write_text(
                json.dumps({"step_index": 0, "type": "USER_INPUT", "content": "开始任务"}) + "\n{bad-json\n",
                encoding="utf-8",
            )
            t_empty = Path(tmp) / "empty.jsonl"
            t_empty.write_text("", encoding="utf-8")
            t_corrupt = Path(tmp) / "corrupt.jsonl"
            t_corrupt.write_text(
                json.dumps({"step_index": 0, "type": "SYSTEM_MESSAGE", "content": "init"}) + "\n{bad-json\n",
                encoding="utf-8",
            )
            missing_tp = str(Path(tmp) / "missing.jsonl")

            # Claude Code 子代理（含 reviewer / explorer）必须静默跳过，防止作者交接污染独立审查
            for agent_type in ("reviewer", "explorer", "planner"):
                self.assertIsNone(hook.on_session_start("claude", {"agent_type": agent_type, "source": "startup"}, POLICY))
            r_sub = run_hook("claude", "session_start", {"agent_type": "reviewer", "source": "startup"})
            self.assertEqual((r_sub.returncode, r_sub.stdout, r_sub.stderr), (0, "", ""))

            # Claude Code 常规启动（startup/resume/空白 agent_type/空载荷）必须走 compact=False，compact 才走 compact=True
            for normal_payload in (
                {"source": "startup"},
                {"source": "resume"},
                {"agent_type": "   ", "source": "startup"},
                {},
            ):
                with mock.patch.object(handoff, "build_brief", wraps=handoff.build_brief) as spy:
                    out_normal = hook.on_session_start("claude", normal_payload, POLICY)
                    self.assertEqual(out_normal["hookSpecificOutput"]["hookEventName"], "SessionStart")
                    self.assertIn("[会话启动简报]", out_normal["hookSpecificOutput"]["additionalContext"])
                    spy.assert_called_once_with(POLICY, compact=False)

            with mock.patch.object(handoff, "build_brief", wraps=handoff.build_brief) as spy:
                out_compact = hook.on_session_start("claude", {"source": "compact"}, POLICY)
                self.assertEqual(out_compact["hookSpecificOutput"]["hookEventName"], "SessionStart")
                spy.assert_called_once_with(POLICY, compact=True)

            # Antigravity 显式子代理标识，或真实运行时载荷中无 USER_INPUT（含 step 0 尚未创建/空/损坏 transcript），一律跳过
            for payload in (
                {"isSubagent": True, "lastUserInput": "不应注入"},
                {"subagent": True},
                {"agentType": "reviewer"},
                {"parentConversationId": "parent-conv-1"},
                {"conversationId": "sub-1", "transcriptPath": missing_tp, "hookEventName": "SessionStart"},
                {"conversationId": "sub-2", "transcriptPath": str(t_empty), "lastUserInput": ""},
                {"conversationId": "sub-3", "transcriptPath": str(t_sub)},
                {"conversationId": "sub-4", "transcriptPath": str(t_corrupt)},
                {"transcriptPath": missing_tp},
                {"transcriptPath": str(t_empty)},
                {"transcriptPath": str(t_sub)},
                {"transcriptPath": str(t_corrupt)},
                {"lastUserInput": ""},
            ):
                self.assertEqual(hook.on_session_start("agy", payload, POLICY), {}, payload)

            # Antigravity 真实主会话（有非空 lastUserInput 或 transcript 含 USER_INPUT）与最小 {} 冒烟载荷正常注入
            for payload in (
                {"conversationId": "main-1", "transcriptPath": missing_tp, "lastUserInput": "帮我分析下"},
                {"conversationId": "main-2", "transcriptPath": str(t_main), "lastUserInput": ""},
                {"conversationId": "main-3", "transcriptPath": str(t_main_corrupt)},
                {"transcriptPath": str(t_main)},
                {},
            ):
                with mock.patch.object(handoff, "build_brief", wraps=handoff.build_brief) as spy:
                    out = hook.on_session_start("agy", payload, POLICY)
                    self.assertIn("injectSteps", out, payload)
                    self.assertIn("[会话启动简报]", out["injectSteps"][0]["systemMessage"]["systemMessage"])
                    spy.assert_called_once_with(POLICY, compact=False)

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
                    json.dumps({
                        "step_index": 1,
                        "type": "PLANNER_RESPONSE",
                        "tool_calls": [{"name": "edit_file", "args": {"Path": "src/app.ts"}}],
                    }),
                    json.dumps({"step_index": 2, "type": "PLANNER_RESPONSE", "content": "改完了"}),
                    json.dumps({
                        "step_index": 3,
                        "type": "SYSTEM_MESSAGE",
                        "content": "Stop hook blocked termination: [hx-handoff] 请更新交接",
                    }),
                    json.dumps({"step_index": 4, "type": "PLANNER_RESPONSE", "content": "跳过"}),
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
                    json.dumps({
                        "step_index": 3,
                        "type": "PLANNER_RESPONSE",
                        "tool_calls": [{"name": "edit_file", "args": {"Path": "src/app.ts"}}],
                    }),
                    json.dumps({"step_index": 4, "type": "PLANNER_RESPONSE", "content": "改完第二轮"}),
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
                        "tool_calls": [{"name": "edit_file", "args": {"Path": "harness/hooks/hook.py"}}],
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
                        "type": "PLANNER_RESPONSE",
                        "tool_calls": [{"name": "edit_file", "args": {"Path": "src/app.ts"}}],
                    }),
                    json.dumps({
                        "step_index": 2,
                        "type": "SYSTEM_MESSAGE",
                        "content": (
                            "The following is a <SYSTEM_MESSAGE> not actually sent by the user.\n\n"
                            "<SYSTEM_MESSAGE>\n"
                            "Stop hook blocked termination: [hx-handoff] 请更新交接\n"
                            "</SYSTEM_MESSAGE>"
                        ),
                    }),
                    json.dumps({"step_index": 3, "type": "PLANNER_RESPONSE", "content": "跳过"}),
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
                    json.dumps({"step_index": 0, "type": "USER_INPUT", "content": "跑测试命令"}),
                    json.dumps({
                        "step_index": 1,
                        "type": "PLANNER_RESPONSE",
                        "tool_calls": [{"name": "run_command", "args": {"CommandLine": "cargo test"}}],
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
                for tp_allow in (
                    t_claude_readonly,
                    t_claude_multi_then_readonly,
                    t_claude_text_only,
                    t_claude_multi_then_text,
                ):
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
                    t_claude_empty_content,
                    t_claude_no_user,
                    t_claude_corrupt,
                    t_claude_multi_then_edit,
                ):
                    self.assertEqual(
                        hook.on_stop("claude", {"stop_hook_active": False, "transcript_path": str(tp_block)}, POLICY),
                        {"decision": "block", "reason": "[hx-handoff] 请更新交接"},
                        tp_block.name,
                    )

    def test_stop_allows_text_only_and_strict_readonly_git_commands(self):
        import hook  # noqa: E402

        readonly_git_cmds = [
            "git status",
            "git status -s",
            "git status --porcelain=v1",
            "git ls-files docs/specs harness",
            "git log -n 5 --oneline main",
            "git log '--format=%h %s' -n 3",
            'git log "--format=%h,%s" -n 3',
            "git diff --stat main..HEAD",
            "git diff --name-only --cached",
            "git show HEAD:AGENTS.md",
            "git rev-parse --abbrev-ref HEAD",
            "git merge-base main HEAD",
            "git rev-list --count main..HEAD",
            "git ls-tree -r --name-only HEAD",
            "git branch",
            "git branch --show-current",
            "git branch -a",
            "git branch -vv",
            "git branch --list",
        ]
        blocked_cmds = [
            "",
            "   ",
            "git",
            "cargo test",
            "bun run test",
            "ls",
            "cat README.md",
            "git commit -m 'feat: test'",
            "git add .",
            "git checkout main",
            "git switch main",
            "git reset --soft HEAD~1",
            "git push",
            "git fetch origin",
            "git pull",
            "git tag v1",
            "git format-patch HEAD~1",
            "git stash",
            "git worktree add chore/x",
            "git branch new-feature",
            "git branch -D old-branch",
            "git branch -d old-branch",
            "git branch -m a b",
            "git branch -f main",
            "git branch --set-upstream-to=origin/main",
            "git branch --list 'feat/*'",
            "git -c core.pager=sh status",
            "git -c diff.external=evil diff",
            "git --config-env=foo=BAR status",
            "git -C /tmp status",
            "git --git-dir=.git status",
            "git diff --output=out.txt",
            "git diff --output out.txt",
            "git diff --out=out.txt",
            "git diff '--output=out.txt'",
            "git log --output=log.txt",
            "git show --output=show.txt",
            "git diff --ext-diff",
            "git log --ext-diff",
            "git diff --textconv",
            "git log --exec=evil",
            "FOO=1 git status",
            "git status && rm -rf tmp",
            "git status || echo x",
            "git status; echo x",
            "git status | cat",
            "git status > out.txt",
            "git status >> out.txt",
            "git status < in.txt",
            "git status $(whoami)",
            "git status `whoami`",
            "git status $HOME",
            "git status\necho hi",
            "git status\n",
            "git status\recho hi",
            "git status\x0c",
            "git status\x0c -s",
            "git status &",
            "git diff (HEAD)",
            "git log {1..3}",
            "git status @splat",
            "git diff --out\\put=x",
            'git status "unclosed',
            "git diff '--stat','--output=leak.txt'",
            "git diff ,'--output=leak.txt'",
            "git diff ,'--ext-diff'",
            "git diff '-s'--output=leak.txt",
            "git diff '--patch'--ext-diff",
            "git log --grep='a --ext-diff b'",
            "git log 'foo \" --ext-diff \"'",
            "git diff --% %GIT_EVIL_ARG%",
            'git diff "--%" %GIT_EVIL_ARG%',
            "git diff a\u00a0--output=leak.txt",
            "git status\u2028rm -rf tmp",
        ]
        for cmd in readonly_git_cmds:
            self.assertTrue(hook._is_readonly_command(cmd), cmd)
        for cmd in blocked_cmds:
            self.assertFalse(hook._is_readonly_command(cmd), cmd)

        with tempfile.TemporaryDirectory() as tmp:
            def write_jsonl(name: str, records: list[dict | str]) -> str:
                p = Path(tmp) / name
                lines = [r if isinstance(r, str) else json.dumps(r, ensure_ascii=False) for r in records]
                p.write_text("\n".join(lines) + "\n", encoding="utf-8")
                return str(p)

            # Antigravity：纯文字零工具（无 tool_calls / 空 tool_calls / 改代码后的新纯问答轮）应放行
            agy_allow_cases = {
                "agy_text_only": write_jsonl("agy_text_only.jsonl", [
                    {"step_index": 0, "type": "USER_INPUT", "content": "解释下 spec 清理机制"},
                    {"step_index": 1, "type": "PLANNER_RESPONSE", "content": "目前没有自动清理机制。"},
                ]),
                "agy_empty_tool_calls_with_text": write_jsonl("agy_empty_tc.jsonl", [
                    {"step_index": 0, "type": "USER_INPUT", "content": "总结一下"},
                    {"step_index": 1, "type": "PLANNER_RESPONSE", "tool_calls": [], "content": "结论如下。"},
                ]),
                "agy_edit_then_next_turn_text": write_jsonl("agy_edit_then_text.jsonl", [
                    {"step_index": 0, "type": "USER_INPUT", "content": "第一轮改代码"},
                    {"step_index": 1, "type": "PLANNER_RESPONSE", "tool_calls": [{"name": "edit_file", "args": {"Path": "a.py"}}]},
                    {"step_index": 2, "type": "USER_INPUT", "content": "第二轮只提问"},
                    {"step_index": 3, "type": "PLANNER_RESPONSE", "content": "直接文字答复。"},
                ]),
                "agy_readonly_git_plain": write_jsonl("agy_git_plain.jsonl", [
                    {"step_index": 0, "type": "USER_INPUT", "content": "查状态"},
                    {"step_index": 1, "type": "PLANNER_RESPONSE", "tool_calls": [
                        {"name": "read_file", "args": {"Path": "AGENTS.md"}},
                        {"name": "run_command", "args": {"CommandLine": "git status -s"}},
                    ]},
                    {"step_index": 2, "type": "PLANNER_RESPONSE", "content": "状态如下。"},
                ]),
                "agy_readonly_git_double_encoded": write_jsonl("agy_git_double.jsonl", [
                    {"step_index": 0, "type": "USER_INPUT", "content": "列出 specs 文件"},
                    {"step_index": 1, "type": "PLANNER_RESPONSE", "tool_calls": [
                        {"name": "run_command", "args": {"CommandLine": json.dumps("git ls-files docs/specs harness")}},
                    ]},
                    {"step_index": 2, "type": "PLANNER_RESPONSE", "content": "共 15 份 spec。"},
                ]),
            }

            # Antigravity：无回复/空回复/损坏行/同轮含写工具/危险命令/缺参 run_command 必须 fail-closed
            agy_block_cases = {
                "agy_no_reply_yet": write_jsonl("agy_no_reply.jsonl", [
                    {"step_index": 0, "type": "USER_INPUT", "content": "只有输入"},
                ]),
                "agy_blank_reply": write_jsonl("agy_blank_reply.jsonl", [
                    {"step_index": 0, "type": "USER_INPUT", "content": "空白回复"},
                    {"step_index": 1, "type": "PLANNER_RESPONSE", "content": "   ", "thinking": "only thinking"},
                ]),
                "agy_text_with_corrupt": write_jsonl("agy_text_corrupt.jsonl", [
                    {"step_index": 0, "type": "USER_INPUT", "content": "损坏日志"},
                    {"step_index": 1, "type": "PLANNER_RESPONSE", "content": "正常回复"},
                    "{broken-json",
                ]),
                "agy_mixed_readonly_and_mutating_cmd": write_jsonl("agy_mixed_cmd.jsonl", [
                    {"step_index": 0, "type": "USER_INPUT", "content": "先查再跑测试"},
                    {"step_index": 1, "type": "PLANNER_RESPONSE", "tool_calls": [
                        {"name": "run_command", "args": {"CommandLine": "git status"}},
                        {"name": "run_command", "args": {"CommandLine": "cargo test"}},
                    ]},
                    {"step_index": 2, "type": "PLANNER_RESPONSE", "content": "完成"},
                ]),
                "agy_double_encoded_dangerous_cmd": write_jsonl("agy_double_danger.jsonl", [
                    {"step_index": 0, "type": "USER_INPUT", "content": "绕过尝试"},
                    {"step_index": 1, "type": "PLANNER_RESPONSE", "tool_calls": [
                        {"name": "run_command", "args": {"CommandLine": json.dumps("git diff --output=leak.txt")}},
                    ]},
                ]),
                "agy_run_command_missing_cmdline": write_jsonl("agy_missing_cmd.jsonl", [
                    {"step_index": 0, "type": "USER_INPUT", "content": "缺参"},
                    {"step_index": 1, "type": "PLANNER_RESPONSE", "tool_calls": [
                        {"name": "run_command", "args": {}},
                    ]},
                ]),
                "agy_run_command_non_dict_args": write_jsonl("agy_non_dict_args.jsonl", [
                    {"step_index": 0, "type": "USER_INPUT", "content": "非字典参数"},
                    {"step_index": 1, "type": "PLANNER_RESPONSE", "tool_calls": [
                        {"name": "run_command", "args": "git status"},
                    ]},
                ]),
                "agy_wrapped_ctrl_chars_cmd": write_jsonl("agy_ctrl_wrapped.jsonl", [
                    {"step_index": 0, "type": "USER_INPUT", "content": "首尾控制字符包裹命令"},
                    {"step_index": 1, "type": "PLANNER_RESPONSE", "tool_calls": [
                        {"name": "run_command", "args": {"CommandLine": '\n"git status"\n'}},
                    ]},
                ]),
                "agy_ps_comma_array_bypass": write_jsonl("agy_ps_comma.jsonl", [
                    {"step_index": 0, "type": "USER_INPUT", "content": "逗号数组绕过"},
                    {"step_index": 1, "type": "PLANNER_RESPONSE", "tool_calls": [
                        {"name": "run_command", "args": {"CommandLine": json.dumps("git diff '--stat','--output=leak.txt'")}},
                    ]},
                ]),
                "agy_ps_adjacent_quote_bypass": write_jsonl("agy_ps_adjacent.jsonl", [
                    {"step_index": 0, "type": "USER_INPUT", "content": "引号紧邻裸字绕过"},
                    {"step_index": 1, "type": "PLANNER_RESPONSE", "tool_calls": [
                        {"name": "run_command", "args": {"CommandLine": json.dumps("git diff '-s'--output=leak.txt")}},
                    ]},
                ]),
                "agy_ps_stop_parse_bypass": write_jsonl("agy_ps_stop_parse.jsonl", [
                    {"step_index": 0, "type": "USER_INPUT", "content": "停解析符绕过"},
                    {"step_index": 1, "type": "PLANNER_RESPONSE", "tool_calls": [
                        {"name": "run_command", "args": {"CommandLine": json.dumps("git diff --% %GIT_EVIL_ARG%")}},
                    ]},
                ]),
            }

            # Claude Code：纯文字（字符串/文本块/改代码后新纯问答轮）与只读 git Bash/PowerShell 应放行
            claude_allow_cases = {
                "claude_text_str": write_jsonl("claude_text_str.jsonl", [
                    {"type": "user", "message": {"role": "user", "content": "问个问题"}},
                    {"type": "assistant", "message": {"role": "assistant", "content": "直接回答。"}},
                ]),
                "claude_edit_then_next_turn_text": write_jsonl("claude_edit_then_text.jsonl", [
                    {"type": "user", "message": {"role": "user", "content": "第一轮改代码"}},
                    {"type": "assistant", "message": {"role": "assistant", "content": [{"type": "tool_use", "name": "Edit", "input": {}}]}},
                    {"type": "user", "message": {"role": "user", "content": "第二轮纯提问"}},
                    {"type": "assistant", "message": {"role": "assistant", "content": [{"type": "text", "text": "说明如下。"}]}},
                ]),
                "claude_readonly_bash_git": write_jsonl("claude_bash_git.jsonl", [
                    {"type": "user", "message": {"role": "user", "content": "看看改动"}},
                    {"type": "assistant", "message": {"role": "assistant", "content": [
                        {"type": "tool_use", "name": "Read", "input": {"file_path": "AGENTS.md"}},
                        {"type": "tool_use", "name": "Bash", "input": {"command": "git diff --stat main..HEAD"}},
                    ]}},
                ]),
                "claude_readonly_powershell_git": write_jsonl("claude_ps_git.jsonl", [
                    {"type": "user", "message": {"role": "user", "content": "看看当前分支"}},
                    {"type": "assistant", "message": {"role": "assistant", "content": [
                        {"type": "tool_use", "name": "PowerShell", "input": {"command": "git branch --show-current"}},
                    ]}},
                ]),
            }

            # Claude Code：仅 thinking / 空白文本 / 危险 git / 缺参 / 混用写命令 必须拦截
            claude_block_cases = {
                "claude_thinking_only": write_jsonl("claude_thinking_only.jsonl", [
                    {"type": "user", "message": {"role": "user", "content": "问"}},
                    {"type": "assistant", "message": {"role": "assistant", "content": [{"type": "thinking", "thinking": "hmm"}]}},
                ]),
                "claude_blank_text": write_jsonl("claude_blank_text.jsonl", [
                    {"type": "user", "message": {"role": "user", "content": "问"}},
                    {"type": "assistant", "message": {"role": "assistant", "content": [{"type": "text", "text": "  \n "}]}},
                ]),
                "claude_blank_str_content": write_jsonl("claude_blank_str.jsonl", [
                    {"type": "user", "message": {"role": "user", "content": "问"}},
                    {"type": "assistant", "message": {"role": "assistant", "content": "  \n "}},
                ]),
                "claude_bash_mutating_git": write_jsonl("claude_bash_commit.jsonl", [
                    {"type": "user", "message": {"role": "user", "content": "提交"}},
                    {"type": "assistant", "message": {"role": "assistant", "content": [
                        {"type": "tool_use", "name": "Bash", "input": {"command": "git commit -m 'chore: x'"}},
                    ]}},
                ]),
                "claude_bash_git_output_flag": write_jsonl("claude_bash_out.jsonl", [
                    {"type": "user", "message": {"role": "user", "content": "导出 diff"}},
                    {"type": "assistant", "message": {"role": "assistant", "content": [
                        {"type": "tool_use", "name": "Bash", "input": {"command": "git diff --output=a.patch"}},
                    ]}},
                ]),
                "claude_bash_chained_cmd": write_jsonl("claude_bash_chain.jsonl", [
                    {"type": "user", "message": {"role": "user", "content": "串命令"}},
                    {"type": "assistant", "message": {"role": "assistant", "content": [
                        {"type": "tool_use", "name": "Bash", "input": {"command": "git status && echo x > a"}},
                    ]}},
                ]),
                "claude_ps_missing_cmd": write_jsonl("claude_ps_missing.jsonl", [
                    {"type": "user", "message": {"role": "user", "content": "缺参"}},
                    {"type": "assistant", "message": {"role": "assistant", "content": [
                        {"type": "tool_use", "name": "PowerShell", "input": {}},
                    ]}},
                ]),
                "claude_bash_non_dict_input": write_jsonl("claude_bash_non_dict.jsonl", [
                    {"type": "user", "message": {"role": "user", "content": "非字典入参"}},
                    {"type": "assistant", "message": {"role": "assistant", "content": [
                        {"type": "tool_use", "name": "Bash", "input": "git status"},
                    ]}},
                ]),
                "claude_ps_non_dict_input": write_jsonl("claude_ps_non_dict.jsonl", [
                    {"type": "user", "message": {"role": "user", "content": "非字典入参"}},
                    {"type": "assistant", "message": {"role": "assistant", "content": [
                        {"type": "tool_use", "name": "PowerShell", "input": None},
                    ]}},
                ]),
                "claude_ps_comma_bypass": write_jsonl("claude_ps_comma.jsonl", [
                    {"type": "user", "message": {"role": "user", "content": "PowerShell 逗号拆词"}},
                    {"type": "assistant", "message": {"role": "assistant", "content": [
                        {"type": "tool_use", "name": "PowerShell", "input": {"command": "git diff ,'--ext-diff'"}},
                    ]}},
                ]),
                "claude_ps_adjacent_quote_bypass": write_jsonl("claude_ps_adj.jsonl", [
                    {"type": "user", "message": {"role": "user", "content": "PowerShell 引号断词"}},
                    {"type": "assistant", "message": {"role": "assistant", "content": [
                        {"type": "tool_use", "name": "PowerShell", "input": {"command": "git diff '--patch'--ext-diff"}},
                    ]}},
                ]),
                "claude_ps_stop_parse_bypass": write_jsonl("claude_ps_stop.jsonl", [
                    {"type": "user", "message": {"role": "user", "content": "PowerShell 停解析符"}},
                    {"type": "assistant", "message": {"role": "assistant", "content": [
                        {"type": "tool_use", "name": "PowerShell", "input": {"command": "git diff --% %GIT_EVIL_ARG%"}},
                    ]}},
                ]),
                "claude_same_turn_edit_then_text": write_jsonl("claude_edit_text.jsonl", [
                    {"type": "user", "message": {"role": "user", "content": "改完回复"}},
                    {"type": "assistant", "message": {"role": "assistant", "content": [
                        {"type": "tool_use", "name": "Edit", "input": {}},
                    ]}},
                    {"type": "user", "message": {"role": "user", "content": [{"type": "tool_result", "content": "ok"}]}},
                    {"type": "assistant", "message": {"role": "assistant", "content": [
                        {"type": "text", "text": "已改完"},
                    ]}},
                ]),
                "claude_readonly_git_plus_edit": write_jsonl("claude_git_edit.jsonl", [
                    {"type": "user", "message": {"role": "user", "content": "先查再改"}},
                    {"type": "assistant", "message": {"role": "assistant", "content": [
                        {"type": "tool_use", "name": "Bash", "input": {"command": "git status"}},
                        {"type": "tool_use", "name": "Edit", "input": {}},
                    ]}},
                ]),
            }

            with mock.patch.object(handoff, "stop_check", return_value=(False, "[hx-handoff] 请更新交接")):
                for name, tp in agy_allow_cases.items():
                    self.assertEqual(
                        hook.on_stop(
                            "agy",
                            {"continuationActive": False, "terminationReason": "NO_TOOL_CALL", "transcriptPath": tp},
                            POLICY,
                        ),
                        {"decision": "allow"},
                        name,
                    )
                for name, tp in agy_block_cases.items():
                    self.assertEqual(
                        hook.on_stop(
                            "agy",
                            {"continuationActive": False, "terminationReason": "NO_TOOL_CALL", "transcriptPath": tp},
                            POLICY,
                        ),
                        {"decision": "continue", "reason": "[hx-handoff] 请更新交接"},
                        name,
                    )
                for name, tp in claude_allow_cases.items():
                    self.assertIsNone(
                        hook.on_stop("claude", {"stop_hook_active": False, "transcript_path": tp}, POLICY),
                        name,
                    )
                for name, tp in claude_block_cases.items():
                    self.assertEqual(
                        hook.on_stop("claude", {"stop_hook_active": False, "transcript_path": tp}, POLICY),
                        {"decision": "block", "reason": "[hx-handoff] 请更新交接"},
                        name,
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
            git_run(repo, "checkout", "-b", "task/T-004-runtime")
            git_run(repo, "checkout", "main")
            git_run(repo, "checkout", "-b", "task/T-005-ui")
            with mock.patch.object(core, "ROOT", repo):
                buf_path, buf_empty = io.StringIO(), io.StringIO()
                with contextlib.redirect_stdout(buf_path):
                    self.assertEqual(hx.main(["handoff", "--path"]), 0)
                with contextlib.redirect_stdout(buf_empty):
                    self.assertEqual(hx.main(["handoff"]), 0)
                self.assertEqual(buf_path.getvalue().strip(), ".handoffs/task__T-005-ui.md")
                self.assertIn("[会话启动简报]", buf_empty.getvalue())
                self.assertFalse((repo / ".handoffs").exists())

                # 写入含历史段与另一活跃分支交接，约束 --full 与 --all 参数透传
                hdir = repo / ".handoffs"
                hdir.mkdir()
                (hdir / "task__T-004-runtime.md").write_text(
                    "# 交接：T-004\n\n- 状态：进行中\n\n## 下一步\n1. 补齐运行时测试\n",
                    encoding="utf-8",
                )
                (hdir / "task__T-005-ui.md").write_text(
                    "# 交接：T-005\n\n- 状态：待审查\n\n## 当前进展\n- 旧历史明细段落\n\n## 下一步\n1. 提 PR\n",
                    encoding="utf-8",
                )
                buf_default, buf_full, buf_all = io.StringIO(), io.StringIO(), io.StringIO()
                with contextlib.redirect_stdout(buf_default):
                    self.assertEqual(hx.main(["handoff"]), 0)
                with contextlib.redirect_stdout(buf_full):
                    self.assertEqual(hx.main(["handoff", "--full"]), 0)
                with contextlib.redirect_stdout(buf_all):
                    self.assertEqual(hx.main(["handoff", "--all"]), 0)

                out_default = buf_default.getvalue()
                out_full = buf_full.getvalue()
                out_all = buf_all.getvalue()
                self.assertNotIn("旧历史明细段落", out_default)
                self.assertNotIn("补齐运行时测试", out_default)
                self.assertIn("旧历史明细段落", out_full)
                self.assertNotIn("补齐运行时测试", out_full)
                self.assertNotIn("旧历史明细段落", out_all)
                self.assertIn("task/T-004-runtime", out_all)
                self.assertIn("补齐运行时测试", out_all)
                self.assertIn("M1 桌面助手执行计划", out_all)

    def test_stop_check_flags_misnamed_single_hyphen_handoff_file(self):
        """把分支 '/' 误写成单连字符 '-'（如 docs-T-030.md）时，Stop 检查应指出错名并给出正确路径。"""
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_temp_repo(tmp)
            git_run(repo, "checkout", "-b", "docs/T-030-plan")
            (repo / "README.md").write_text("dirty\n", encoding="utf-8")
            hdir = repo / ".handoffs"
            hdir.mkdir()
            (hdir / "docs-T-030-plan.md").write_text("# 交接\n\n- 状态：进行中\n", encoding="utf-8")

            with mock.patch.object(core, "ROOT", repo):
                ok, reason = handoff.stop_check(POLICY)
            self.assertFalse(ok)
            self.assertIn("docs-T-030-plan.md", reason)
            self.assertIn("docs__T-030-plan.md", reason)
            self.assertIn("handoff --path", reason)

            # 改回正确 slug 并删除错名后应放行
            (hdir / "docs-T-030-plan.md").unlink()
            (hdir / "docs__T-030-plan.md").write_text("# 交接\n\n- 状态：进行中\n", encoding="utf-8")
            with mock.patch.object(core, "ROOT", repo):
                ok2, _ = handoff.stop_check(POLICY)
            self.assertTrue(ok2)

            # 工作区干净但分支领先基线且仅存错名交接文件时同样应拦截并指出正确 slug
            git_run(repo, "add", "README.md")
            git_run(repo, "commit", "-m", "docs: 领先基线提交")
            (hdir / "docs__T-030-plan.md").unlink()
            (hdir / "docs-T-030-plan.md").write_text("# 交接\n\n- 状态：进行中\n", encoding="utf-8")
            with mock.patch.object(core, "ROOT", repo):
                ok3, reason3 = handoff.stop_check(POLICY)
            self.assertFalse(ok3)
            self.assertIn("docs-T-030-plan.md", reason3)
            self.assertIn("docs__T-030-plan.md", reason3)


if __name__ == "__main__":
    unittest.main()
