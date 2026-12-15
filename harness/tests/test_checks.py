"""机械检查与本地门禁自测：提交信息、slop、测试完整性、文档预算、hx gate 分派。"""
from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
import contextlib
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(ROOT / "harness" / "bin"))

import hx  # noqa: E402
from git_env import IsolatedGitTestCase, clone_empty_git_repo, clone_initial_git_repo, isolated_git_env  # noqa: E402
from lib import checks, core, test_integrity  # noqa: E402

POLICY = core.load_policy()
SKIP = "sk" + "ip("  # 拼接，避免本文件自己触发“新增跳过测试”检查


def _walk_repo_files(repo: Path) -> list[str]:
    return sorted(
        p.relative_to(repo).as_posix()
        for p in repo.rglob("*")
        if p.is_file() and ".git" not in p.parts
    )


def read(rel: str) -> str:
    return (ROOT / rel).read_text(encoding="utf-8")


class CommitMsgTest(unittest.TestCase):
    def test_format_still_enforced(self):
        self.assertEqual(checks.check_commit_msg("docs: 更新架构说明"), [])
        self.assertEqual(checks.check_commit_msg("chore(harness)!: 移除状态机"), [])
        self.assertTrue(checks.check_commit_msg("feat: add list"))  # 非中文
        self.assertTrue(checks.check_commit_msg("更新了一些东西"))  # 无类型
        self.assertTrue(checks.check_commit_msg("feat: " + "很长" * 40))  # 超过 72 字符

    def test_task_trailer_no_longer_required(self):
        for t in ("feat", "fix", "refactor", "perf"):
            self.assertEqual(checks.check_commit_msg(f"{t}(ui): 新增会话列表"), [], t)
        self.assertEqual(checks.check_commit_msg("feat(ui): 新增会话列表\n\nTask: T-001\n"), [])

    def test_merge_and_fixup_skipped(self):
        for s in ("Merge branch 'x'", "fixup! feat: x", "Revert \"feat: x\""):
            self.assertEqual(checks.check_commit_msg(s), [])


class SlopTest(unittest.TestCase):
    def test_rules_fire(self):
        bad = ["const x: any = 1", "// TO" + "DO fix later", "值得" + "注意的是", "todo" + "!()", "console" + ".log(1)"]
        found = " ".join(checks.scan_lines("src/a.ts", bad, POLICY) + checks.scan_lines("src/b.rs", ["todo" + "!()"], POLICY))
        for rid in ("type-escape", "todo-task", "zh-cliche", "placeholder", "debug-leftover"):
            self.assertIn(rid, found)

    def test_clean_lines_and_excluded_files_pass(self):
        self.assertEqual(checks.scan_lines("src/a.ts", ["// TO" + "DO(T-012) 支持分页", "const n: number = 1"], POLICY), [])
        self.assertEqual(checks.scan_lines("bun.lock", ["值得" + "注意的是"], POLICY), [])

    def test_todo_message_points_to_specs_not_tasks_json(self):
        rule = next(r for r in POLICY["slop"]["rules"] if r["id"] == "todo-task")
        self.assertIn("docs/specs/", rule["message"])
        self.assertNotIn("tasks.json", rule["message"])


class TestIntegrityTest(IsolatedGitTestCase):
    def test_weakening_detected(self):
        # 全仓（含白区）新增跳过/独占标记一律硬拦截
        skipped = {"status": "M", "added": ["it." + SKIP + "'x', () => {})"], "removed": []}
        errs, warns = checks.test_issues("src/a.test.ts", skipped, POLICY)
        self.assertTrue(errs)
        self.assertEqual(warns, [])

        # 白区测试允许直接删文件与减断言（零硬错、零提醒）
        weaker = {"status": "M", "added": [], "removed": ["expect(a).toBe(1)"]}
        self.assertEqual(checks.test_issues("src/a.test.ts", weaker, POLICY), ([], []))
        self.assertEqual(
            checks.test_issues("src/a.test.ts", {"status": "D", "added": [], "removed": []}, POLICY),
            ([], []),
        )

        # 红区核心测试：删文件硬拦截，断言净减少发醒目提醒，新增 #[ignore] 硬拦截
        red_path = "crates/storage-sqlite/tests/storage_sqlite.rs"
        errs_del, _ = checks.test_issues(red_path, {"status": "D", "added": [], "removed": []}, POLICY)
        self.assertTrue(errs_del)
        errs_drop, warns_drop = checks.test_issues(
            red_path,
            {"status": "M", "added": [], "removed": ["assert_eq!(a, b);"]},
            POLICY,
        )
        self.assertEqual(errs_drop, [])
        self.assertTrue(warns_drop)
        self.assertIn("红区核心测试", warns_drop[0])

        ignore = {"status": "M", "added": ["#[" + "ignore]"], "removed": []}
        errs_ign, _ = checks.test_issues("src-tauri/src/lib.rs", ignore, POLICY)
        self.assertTrue(errs_ign)

    def test_strengthening_passes(self):
        stronger = {"status": "M", "added": ["expect(a).toBe(1)", "expect(b).toBe(2)"], "removed": ["expect(a).toBe(1)"]}
        self.assertEqual(checks.test_issues("src/a.test.ts", stronger, POLICY), ([], []))

    def test_multiline_skip_detection_catches_splits_and_ignores_comments_strings_and_rust_iter(self):
        # 1. JS/TS 跨行、注释拆词、Playwright test.describe、参数化链与模板表达式均须拦截
        bad_js = [
            ["it.", "  skip('x', () => {})"],
            ["test", "  .only('x', () => {})"],
            ["describe", "  .skip('suite', () => {})"],
            ["test", "  .describe", "  .fixme('suite', () => {})"],
            ["it/*bypass*/.skip('x', () => {})"],
            ["it", "  // bypass", "  .todo('x')"],
            ["it.skip", "  .each([1, 2])('case %s', () => {})"],
            ["xit", "  ('x', () => {})"],
            ["const x = `${it.skip('sneaky', () => {})}`;"],
        ]
        for added in bad_js:
            with self.subTest(bad_js=added):
                errs, _ = checks.test_issues("src/a.test.ts", {"status": "M", "added": added, "removed": []}, POLICY)
                self.assertTrue(errs, f"应拦截跨行跳过：{added}")

        # 2. Rust 与 Python 跨行/带原因/条件跳过属性与装饰器均须拦截
        for path, added in (
            ("crates/demo/src/lib.rs", ['#[ignore = "slow"]']),
            ("crates/demo/src/lib.rs", ["#[", "  ignore", "]"]),
            ("crates/demo/src/lib.rs", ["#[cfg_attr(windows, ignore)]"]),
            ("harness/tests/demo.py", ["@unittest", "  .skipIf(True, 'x')"]),
            ("harness/tests/demo.py", ["@pytest", "  .mark", "  .skip(reason='x')"]),
        ):
            with self.subTest(path=path, added=added):
                errs, _ = checks.test_issues(path, {"status": "M", "added": added, "removed": []}, POLICY)
                self.assertTrue(errs, f"应拦截：{path} -> {added}")

        # 3. 注释、字符串、模板纯文本、对象方法与 Rust Iterator::skip 不得误报
        for path, added in (
            ("src/a.test.ts", ["// it.skip('commented', () => {})", "/* test\n.only('block') */"]),
            ("src/a.test.ts", ['const msg = "describe.skip(\'str\')";', "const t = `it.\n  skip('tpl')`;"]),
            ("src/a.test.ts", ["const n = iter.skip(2);", "const m = obj.test.skip(1);"]),
            ("crates/demo/src/lib.rs", ["let v: Vec<_> = it.skip(1).collect();", '// #[ignore]', 'let s = "#[ignore]";']),
            ("harness/tests/demo.py", ["# @unittest.skip('comment')", 's = "pytest.mark.skip"', '"""@unittest.skip"""']),
        ):
            with self.subTest(ok_path=path, ok_added=added):
                errs, _ = checks.test_issues(path, {"status": "M", "added": added, "removed": []}, POLICY)
                self.assertEqual(errs, [], f"不应误报：{path} -> {added} -> {errs}")

        # 4. 磁盘文件上下文：块注释内新增行不误报；上下文 it + 新增 .skip 行必须拦截
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            (repo / "src").mkdir()
            in_comment = repo / "src" / "commented.test.ts"
            in_comment.write_text("/*\n * 既有注释\n * 示例 it.skip('doc', () => {})\n */\n", encoding="utf-8")
            sneaky = repo / "src" / "sneaky.test.ts"
            sneaky.write_text("it\n  .skip\n  ('x', () => {});\n", encoding="utf-8")
            with mock.patch.object(core, "ROOT", repo):
                errs_c, _ = checks.test_issues(
                    "src/commented.test.ts",
                    {"status": "M", "added": [" * 示例 it.skip('doc', () => {})"], "removed": []},
                    POLICY,
                )
                self.assertEqual(errs_c, [], errs_c)
                errs_s, _ = checks.test_issues(
                    "src/sneaky.test.ts",
                    {"status": "M", "added": ["  .skip"], "removed": []},
                    POLICY,
                )
                self.assertTrue(errs_s, "上下文拼接跨行 .skip 必须拦截")

            # 5. 正则字面量含奇数反引号或 /* 不得吞噬后续代码，其后新增的跳过测试必须拦截
            for fname, prefix_line in (
                ("re_backtick.test.ts", 'const cleaned = text.replace(/`/g, "");'),
                ("re_inline_code.test.ts", "const inlineRe = /`([^`]+)`/g;"),
                ("re_block_comment.test.ts", r"const commentRe = /\/\*\s/;"),
                ("re_char_class.test.ts", "const clsRe = /[`/*]/;"),
            ):
                skip_line = "it." + SKIP + "'after-regex', () => {});"
                f = repo / "src" / fname
                f.write_text(f"{prefix_line}\n{skip_line}\n", encoding="utf-8")
                with mock.patch.object(core, "ROOT", repo):
                    errs_re, _ = checks.test_issues(
                        f"src/{fname}",
                        {"status": "M", "added": [skip_line], "removed": []},
                        POLICY,
                    )
                self.assertTrue(errs_re, f"{prefix_line} 后的跳过测试必须拦截")

            # 6. 锁定 policy.json 与 test_integrity._DEFAULT_BANNED_PATTERN 严格同步，防配置漂移误报 Rust
            self.assertEqual(POLICY["tests"]["banned_pattern"], test_integrity._DEFAULT_BANNED_PATTERN)

    def test_waivers_only_exempt_deletion_never_skip_and_reject_existing_files(self):
        self.assertEqual(POLICY["tests"]["waivers"], "harness/test-waivers.json")
        waivers = core.read_json(ROOT / POLICY["tests"]["waivers"])
        self.assertIsInstance(waivers, dict)
        # 现存仓库 test-waivers.json 不得包含仍在磁盘上的文件（防永久免检漏洞）
        for path in waivers:
            self.assertFalse((ROOT / path).exists(), f"现存测试文件不应登记在 test-waivers.json: {path}")

        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            (repo / "harness").mkdir()
            (repo / "crates" / "command-guard" / "src").mkdir(parents=True)
            live_red = "crates/command-guard/src/tests.rs"
            del_red = "crates/security-redact/src/tests.rs"
            (repo / live_red).write_text("assert_eq!(1, 1);\n", encoding="utf-8")
            waiver_file = repo / "harness" / "test-waivers.json"
            waiver_file.write_text(
                json.dumps({
                    del_red: "移除旧模块测试：test_old_a、test_old_b 已迁入新单测。",
                    live_red: "历史遗留豁免条目：该文件仍在仓库中必须报错。",
                    "crates/agent-core/tests/short.rs": "太短",
                    "crates/storage-sqlite/tests/stale.rs": "历史已删除测试记录：不在当前 diff 删除集中应提醒清理。",
                }),
                encoding="utf-8",
            )
            fake_changes = {
                del_red: {"status": "D", "added": [], "removed": []},
                # 即使登记在 waivers 中，新增跳过标记也必须报硬错，红区断言净减少仍须发提醒
                live_red: {
                    "status": "M",
                    "added": ["#[" + "ignore]"],
                    "removed": ["assert_eq!(1, 1);"],
                },
            }
            no_budget_policy = {**POLICY, "tests": {**POLICY["tests"], "budgets": {}}}
            with mock.patch.object(core, "ROOT", repo), mock.patch.object(core, "changes", return_value=fake_changes):
                errs, warns = checks.check_tests(no_budget_policy)
            self.assertFalse(any(del_red in e for e in errs), errs)
            self.assertTrue(any(live_red in e and "仍存在于仓库" in e for e in errs), errs)
            self.assertTrue(any(live_red in e and "跳过/独占测试" in e for e in errs), errs)
            self.assertTrue(any("short.rs" in e and "豁免理由无效" in e for e in errs), errs)
            self.assertTrue(any(live_red in w and "断言净减少" in w for w in warns), warns)
            self.assertTrue(any("stale.rs" in w and "历史已删除豁免记录" in w for w in warns), warns)

    def test_hx_check_tests_exits_zero_with_warning_on_red_zone_net_assertion_drop(self):
        weaker = {"crates/storage-sqlite/tests/storage_sqlite.rs": {"status": "M", "added": [], "removed": ["assert_eq!(a, 1);"]}}
        with mock.patch.object(core, "changes", return_value=weaker):
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                rc = hx.main(["check", "tests"])
        self.assertEqual(rc, 0, buf.getvalue())
        self.assertIn("提醒：", buf.getvalue())
        self.assertIn("红区核心测试", buf.getvalue())

    def test_h050_red_zone_globs_guard_deletion_and_white_zone_allows_cleanup(self):
        # 红区核心测试删文件必须拦截、减断言必须提醒
        for path in (
            "crates/command-guard/src/tests.rs",
            "crates/workspace-sandbox/src/tests.rs",
            "crates/security-redact/src/tests/stream.rs",
            "crates/approval-policy/src/tests/engine.rs",
            "crates/approval-policy/tests/workspace_filesystem.rs",
            "crates/agent-runtime/tests/approval_workspace/terminal_policy.rs",
            "crates/storage-sqlite/src/tests/schema.rs",
            "crates/agent-core/tests/react_loop.rs",
            "crates/context-manager/src/tests/pipeline.rs",
            "crates/terminal-pty/src/tests/session.rs",
            "crates/runtime-dto/tests/dto_contract.rs",
            "src-tauri/tests/ipc_contract/acl.rs",
            "src-tauri/tests/keychain.rs",
            "src/features/chat/MarkdownContent.test.tsx",
            "src/services/opener.test.ts",
            "e2e-tauri/smoke.tauri.test.ts",
        ):
            errs_del, _ = checks.test_issues(path, {"status": "D", "added": [], "removed": []}, POLICY)
            self.assertTrue(errs_del, f"红区 {path} 删除测试文件必须被拦截")
            errs_drop, warns_drop = checks.test_issues(
                path,
                {"status": "M", "added": [], "removed": ["assert_eq!(a, b);"]},
                POLICY,
            )
            self.assertEqual(errs_drop, [])
            self.assertTrue(warns_drop, f"红区 {path} 断言净减少必须触发提醒")
        # 白区测试删文件与精简断言均直接放行
        for path in (
            "src/app/App.settings.test.tsx",
            "src/services/window.test.ts",
            "src/test/design-guard.test.ts",
            "e2e/approval-workspace.spec.ts",
            "src-tauri/tests/layering.rs",
            "crates/approval-policy/tests/runtime_integration.rs",
            "crates/agent-runtime/src/runtime/tests/memory_storage_parity.rs",
        ):
            self.assertEqual(
                checks.test_issues(path, {"status": "D", "added": [], "removed": []}, POLICY),
                ([], []),
                f"白区 {path} 应允许直接删文件",
            )
        # 生产源码不受删文件/断言净减规则误伤
        self.assertEqual(
            checks.test_issues("crates/agent-core/src/lib.rs", {"status": "D", "added": [], "removed": []}, POLICY),
            ([], []),
        )
        # 结构守卫：POLICY["tests"]["protected_globs"] 每条红区路径/目录前缀均须至少命中 1 个真实受跟踪测试文件
        tracked_tests = [
            p for p in core.all_files()
            if core.match_any(p, POLICY["tests"]["globs"]) and (ROOT / p).is_file()
        ]
        for pat in POLICY["tests"]["protected_globs"]:
            hits = [p for p in tracked_tests if core.match_any(p, [pat])]
            self.assertTrue(hits, f"policy.json protected_globs 条目 {pat!r} 未命中仓库内任何真实测试文件")

    def test_h051_waiver_must_list_all_deleted_test_names_across_languages(self):
        rs_src = (
            "// #[test]\nfn commented_out() {}\n"
            "#[cfg(test)]\nmod tests {\n"
            "    #[test]\n    fn unit_alpha() {}\n"
            "    #[tokio::test(flavor = \"multi_thread\")]\n"
            "    #[should_panic(expected = \"bracket ] inside\")]\n"
            "    async fn async_beta() {}\n"
            "}\n"
        )
        self.assertEqual(checks.extract_test_names("crates/demo/tests/foo.rs", rs_src), ["unit_alpha", "async_beta"])

        ts_src = (
            '// it("ignored comment", () => {});\n'
            'it("静态用例 A", () => { expect(1).toBe(1); });\n'
            'test("静态用例 B", () => {});\n'
            'it.each(["x", "y"])("%s 参数化用例", () => {});\n'
            'it(`动态 ${name}`, () => {});\n'
        )
        self.assertEqual(
            checks.extract_test_names("src/demo.test.ts", ts_src),
            ["静态用例 A", "静态用例 B", "%s 参数化用例"],
        )
        py_src = "def helper(): pass\ndef test_one(): pass\nasync def test_two(): pass\n"
        self.assertEqual(checks.extract_test_names("harness/tests/demo.py", py_src), ["test_one", "test_two"])

        # 真实 git 仓库删除红区测试文件：豁免漏列函数名报错，列齐后通过
        with tempfile.TemporaryDirectory() as tmp:
            repo = clone_empty_git_repo(Path(tmp))
            (repo / "crates" / "storage-sqlite" / "tests").mkdir(parents=True)
            (repo / "harness").mkdir()
            rs_test = repo / "crates" / "storage-sqlite" / "tests" / "legacy.rs"
            rs_test.write_text(
                "#[test]\nfn save() {}\n#[test]\nfn save_profile() {}\n#[tokio::test]\nasync fn run() {}\n",
                encoding="utf-8",
            )
            (repo / "harness" / "test-waivers.json").write_text("{}\n", encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=repo, check=True, capture_output=True)
            subprocess.run(["git", "commit", "-m", "test: 初始化测试"], cwd=repo, check=True, capture_output=True)
            subprocess.run(["git", "checkout", "-b", "chore/del-test"], cwd=repo, check=True, capture_output=True)
            rs_test.unlink()

            # 前缀子串命中（save_profile 含 save、agent-runtime 含 run）不得误放行缺失的 save / run
            waiver_file = repo / "harness" / "test-waivers.json"
            waiver_file.write_text(
                json.dumps({"crates/storage-sqlite/tests/legacy.rs": "迁移测试：save_profile 已迁入 agent-runtime 测试。"}),
                encoding="utf-8",
            )
            waiver_policy = {**POLICY, "tests": {**POLICY["tests"], "budgets": {}}}
            with mock.patch.object(core, "ROOT", repo):
                errs_missing, _ = checks.check_tests(waiver_policy)
            self.assertTrue(
                any("legacy.rs" in e and "未列明全部被删测试" in e and "save" in e and "run" in e for e in errs_missing),
                errs_missing,
            )

            waiver_file.write_text(
                json.dumps({"crates/storage-sqlite/tests/legacy.rs": "迁移测试：save、save_profile、run 已完整迁入新集成测试。"}),
                encoding="utf-8",
            )
            with mock.patch.object(core, "ROOT", repo):
                errs_ok, _ = checks.check_tests(waiver_policy)
            self.assertEqual(errs_ok, [], errs_ok)

    def test_test_guards_budgets_allowlist_and_duplicate_patterns(self):
        base_budgets = {
            "tsx_test_max_lines": 10,
            "tsx_test_allowlist": {"src/features/core/Big.test.tsx": 14},
            "app_test_max_files": 1,
            "app_test_max_lines": 10,
            "tauri_mock_max_lines": 12,
            "src_tauri_tests_max_lines": 12,
            "e2e_max_files": 1,
            "e2e_spec_max_lines": 10,
            "e2e_total_max_lines": 10,
        }
        guard_policy = {**POLICY, "tests": {**POLICY["tests"], "budgets": base_budgets}}

        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            (repo / "src" / "features" / "core").mkdir(parents=True)
            (repo / "src" / "app").mkdir(parents=True)
            (repo / "src" / "test" / "tauri-mock").mkdir(parents=True)
            (repo / "src-tauri" / "tests").mkdir(parents=True)
            (repo / "e2e").mkdir(parents=True)
            (repo / "crates" / "agent-core" / "tests").mkdir(parents=True)
            (repo / "crates" / "demo" / "tests").mkdir(parents=True)
            (repo / "crates" / "demo" / "src").mkdir(parents=True)

            # 1) 干净基线 + 合法白名单与允许场景（agent-core/tests/{manifest,layering}.rs、命令夹具字符串、注释）均应零误报通过
            big_tsx = repo / "src" / "features" / "core" / "Big.test.tsx"
            big_tsx.write_text("line\n" * 12, encoding="utf-8")
            (repo / "src" / "features" / "core" / "Small.test.tsx").write_text("line\n" * 8, encoding="utf-8")
            (repo / "src" / "app" / "App.test.tsx").write_text("line\n" * 8, encoding="utf-8")
            (repo / "src" / "test" / "tauri-mock" / "router.ts").write_text("line\n" * 10, encoding="utf-8")
            (repo / "src-tauri" / "tests" / "ipc.rs").write_text("line\n" * 10, encoding="utf-8")
            (repo / "e2e" / "smoke.spec.ts").write_text("line\n" * 8, encoding="utf-8")
            (repo / "crates" / "agent-core" / "tests" / "manifest.rs").write_text(
                'let s = std::fs::read_to_string(env!("CARGO_MANIFEST_DIR").to_string() + "/Cargo.toml");\n'
                'assert!(s.contains("forbid(unsafe_code)"));\n',
                encoding="utf-8",
            )
            (repo / "crates" / "demo" / "src" / "lib.rs").write_text(
                "#![forbid(unsafe_code)]\npub fn ok() {}\n"
                "#[cfg(test)]\nmod tests {\n"
                "    // 提及 Cargo.toml 与 forbid(unsafe_code) 的注释不应误报\n"
                '    fn cmd() { let _ = "cargo test --manifest-path ../Cargo.toml"; }\n'
                "}\n",
                encoding="utf-8",
            )

            with mock.patch.object(core, "ROOT", repo), \
                    mock.patch.object(core, "all_files", side_effect=lambda: _walk_repo_files(repo)), \
                    mock.patch.object(core, "changes", return_value={}):
                self.assertEqual(checks.check_tests(guard_policy), ([], []))

                # core.all_files() 返回空时禁止静默放行，须报缺少文件与 allowlist 失效
                with mock.patch.object(core, "all_files", return_value=[]):
                    errs_empty, _ = checks.check_tests(guard_policy)
                self.assertTrue(any("返回空文件列表" in e for e in errs_empty), errs_empty)
                self.assertTrue(any("Big.test.tsx" in e for e in errs_empty), errs_empty)

                # 白名单文件本身超出特例上限（15 > 14）时独立报超限
                big_tsx.write_text("line\n" * 15, encoding="utf-8")
                errs_allow_over, _ = checks.check_tests(guard_policy)
                self.assertTrue(any("Big.test.tsx" in e and "超出白名单棘轮上限 14" in e for e in errs_allow_over), errs_allow_over)

                # 白名单缩减到默认上限以下时发出清理提醒
                big_tsx.write_text("line\n" * 9, encoding="utf-8")
                errs_w, warns_w = checks.check_tests(guard_policy)
                self.assertEqual(errs_w, [], errs_w)
                self.assertTrue(any("Big.test.tsx" in w and "移除" in w for w in warns_w), warns_w)

                # 单文件 App.test.tsx 独立超出 app_test_max_lines（tsx 上限放宽时仍拦住）
                (repo / "src" / "app" / "App.test.tsx").write_text("line\n" * 11, encoding="utf-8")
                app_line_policy = {**POLICY, "tests": {**POLICY["tests"], "budgets": {**base_budgets, "tsx_test_max_lines": 50}}}
                errs_app_line, _ = checks.check_tests(app_line_policy)
                self.assertTrue(any("App.test.tsx" in e and "顶层 App 集成测试" in e for e in errs_app_line), errs_app_line)

                # 两份均未超单文件上限（6 + 6 <= 10）但总计 12 > 10 的 E2E 独立触发总行数报错
                (repo / "e2e" / "smoke.spec.ts").write_text("line\n" * 6, encoding="utf-8")
                (repo / "e2e" / "other.spec.ts").write_text("line\n" * 6, encoding="utf-8")
                e2e_total_policy = {
                    **POLICY,
                    "tests": {**POLICY["tests"], "budgets": {**base_budgets, "e2e_max_files": 2, "tsx_test_max_lines": 50}},
                }
                errs_e2e_total, _ = checks.check_tests(e2e_total_policy)
                self.assertTrue(any("e2e/*.spec.ts: 总行数 12 超出棘轮上限 10" in e for e in errs_e2e_total), errs_e2e_total)
                (repo / "e2e" / "other.spec.ts").unlink()

                # 2) 全量负例注入：超限体量、多余 App*.test.tsx、tauri-mock 目录/变体自测、子目录 E2E、多语句 Cargo.toml 与失效白名单
                big_tsx.unlink()
                (repo / "src" / "features" / "core" / "Bloated.test.tsx").write_text("line\n" * 11, encoding="utf-8")
                (repo / "src" / "app" / "App.extra.test.tsx").write_text("line\n" * 11, encoding="utf-8")
                (repo / "src" / "test" / "tauri-mock-core.test.ts").write_text("expect(1).toBe(1);\n", encoding="utf-8")
                (repo / "src" / "test" / "fake-tauri-mock.test.ts").write_text("expect(1).toBe(1);\n", encoding="utf-8")
                (repo / "src" / "test" / "tauri-mock" / "router.test.ts").write_text("expect(1).toBe(1);\n", encoding="utf-8")
                (repo / "src" / "test" / "tauri-mock" / "extra.ts").write_text("line\n" * 5, encoding="utf-8")
                (repo / "src-tauri" / "tests" / "extra.rs").write_text("line\n" * 5, encoding="utf-8")
                (repo / "e2e" / "flows").mkdir(parents=True)
                (repo / "e2e" / "flows" / "extra.spec.ts").write_text("line\n" * 11, encoding="utf-8")
                (repo / "crates" / "demo" / "tests" / "bad_manifest.rs").write_text(
                    'let dir = env!("CARGO_MANIFEST_DIR");\n'
                    'let p = std::path::Path::new(dir).join("Cargo.toml");\n'
                    'let _ = std::fs::read_to_string(&p);\n',
                    encoding="utf-8",
                )
                (repo / "crates" / "demo" / "src" / "lib.rs").write_text(
                    '#[cfg(test)]\nmod tests { fn t() { assert!("src".contains("forbid(unsafe_code)")); } }\n',
                    encoding="utf-8",
                )
                errs_bad, _ = checks.check_tests(guard_policy)
                for expected in (
                    "Big.test.tsx",
                    "Bloated.test.tsx",
                    "src/app/App*.test.tsx",
                    "App.extra.test.tsx",
                    "tauri-mock-core.test.ts",
                    "fake-tauri-mock.test.ts",
                    "src/test/tauri-mock/router.test.ts",
                    "src/test/tauri-mock/**",
                    "src-tauri/tests/**",
                    "e2e/*.spec.ts 文件数",
                    "e2e/flows/extra.spec.ts",
                    "e2e/*.spec.ts: 总行数",
                    "bad_manifest.rs",
                    "crates/demo/src/lib.rs",
                ):
                    self.assertTrue(any(expected in e for e in errs_bad), (expected, errs_bad))

    def test_h052_aggregates_assertion_deltas_across_split_red_zone_modules(self):
        # 隔离仓库根，避免读取真实仓库的 harness/test-waivers.json 污染模拟 diff 断言
        no_budget_policy = {**POLICY, "tests": {**POLICY["tests"], "budgets": {}}}
        with tempfile.TemporaryDirectory() as tmp, mock.patch.object(core, "ROOT", Path(tmp)):
            # 1. 红区 Rust 巨型测试拆为薄入口 + 子模块：1:1 等价搬迁零提醒；漏搬 2 条则发聚焦模块级提醒
            clean_rs_split = {
                "crates/agent-runtime/tests/approval_workspace.rs": {
                    "status": "M", "added": [], "removed": ["assert_eq!(1, 1);"] * 5,
                },
                "crates/agent-runtime/tests/approval_workspace/file_and_extra_tools.rs": {
                    "status": "A", "added": ["assert_eq!(1, 1);"] * 3, "removed": [],
                },
                "crates/agent-runtime/tests/approval_workspace/terminal_policy.rs": {
                    "status": "A", "added": ["assert_eq!(1, 1);"] * 2, "removed": [],
                },
            }
            # 注意：薄入口 approval_workspace.rs 不在红区子目录中，仅红区目录内多文件拆分做聚合验证
            clean_red_split = {
                "crates/storage-sqlite/tests/storage_sqlite.rs": {
                    "status": "M", "added": [], "removed": ["assert_eq!(1, 1);"] * 5,
                },
                "crates/storage-sqlite/tests/storage_sqlite/schema.rs": {
                    "status": "A", "added": ["assert_eq!(1, 1);"] * 3, "removed": [],
                },
                "crates/storage-sqlite/tests/storage_sqlite/attachments.rs": {
                    "status": "A", "added": ["assert_eq!(1, 1);"] * 2, "removed": [],
                },
            }
            with mock.patch.object(core, "changes", return_value=clean_red_split):
                errs, warns = checks.check_tests(no_budget_policy)
            self.assertEqual(errs, [])
            self.assertEqual(warns, [])

            leaky_rs_split = {
                **clean_red_split,
                "crates/storage-sqlite/tests/storage_sqlite/attachments.rs": {
                    "status": "A", "added": [], "removed": [],
                },
            }
            with mock.patch.object(core, "changes", return_value=leaky_rs_split):
                errs, warns = checks.check_tests(no_budget_policy)
            self.assertEqual(errs, [])
            self.assertEqual(len(warns), 1, warns)
            self.assertIn("storage_sqlite（3 个红区测试文件聚合）", warns[0])
            self.assertIn("净减少 2 条", warns[0])

            # 2. 白区测试净减静默通过，不制造噪音
            white_drop = {
                "src/features/chat/StepTimeline.test.tsx": {"status": "M", "added": [], "removed": ["expect(a).toBe(1);"] * 4},
                "e2e/step-timeline.spec.ts": {"status": "M", "added": [], "removed": ["expect(a).toBe(1);"] * 4},
            }
            with mock.patch.object(core, "changes", return_value=white_drop):
                errs_w, warns_w = checks.check_tests(no_budget_policy)
            self.assertEqual(errs_w, [])
            self.assertEqual(warns_w, [])

            # 3. 红区 crate 单元测试 src/tests.rs 拆入 src/tests/*.rs 同样按模块聚合
            src_tests_clean = {
                "crates/storage-sqlite/src/tests.rs": {"status": "M", "added": [], "removed": ["assert_eq!(1, 1);"] * 3},
                "crates/storage-sqlite/src/tests/schema.rs": {"status": "A", "added": ["assert_eq!(1, 1);"] * 3, "removed": []},
            }
            with mock.patch.object(core, "changes", return_value=src_tests_clean):
                _, warns_src_ok = checks.check_tests(no_budget_policy)
            self.assertEqual(warns_src_ok, [])

            src_tests_leaky = {
                "crates/storage-sqlite/src/tests.rs": {"status": "M", "added": [], "removed": ["assert_eq!(1, 1);"] * 3},
                "crates/storage-sqlite/src/tests/schema.rs": {"status": "A", "added": ["assert_eq!(1, 1);"], "removed": []},
            }
            with mock.patch.object(core, "changes", return_value=src_tests_leaky):
                _, warns_src_leaky = checks.check_tests(no_budget_policy)
            self.assertEqual(len(warns_src_leaky), 1, warns_src_leaky)
            self.assertIn("crates/storage-sqlite/src/tests（2 个红区测试文件聚合）", warns_src_leaky[0])
            self.assertIn("净减少 2 条", warns_src_leaky[0])

            # 4. 多级嵌套红区 src/**/tests.rs -> src/**/tests/*.rs 聚合，不同子模块不串组
            nested_src_clean = {
                "crates/storage-sqlite/src/store/tests.rs": {
                    "status": "M", "added": [], "removed": ["assert_eq!(1, 1);"] * 4,
                },
                "crates/storage-sqlite/src/store/tests/locks.rs": {
                    "status": "A", "added": ["assert_eq!(1, 1);"] * 2, "removed": [],
                },
                "crates/storage-sqlite/src/store/tests/sub/deep.rs": {
                    "status": "A", "added": ["assert_eq!(1, 1);"] * 2, "removed": [],
                },
            }
            with mock.patch.object(core, "changes", return_value=nested_src_clean):
                _, warns_nested_ok = checks.check_tests(no_budget_policy)
            self.assertEqual(warns_nested_ok, [], warns_nested_ok)

            nested_src_leaky = {
                **nested_src_clean,
                "crates/storage-sqlite/src/store/tests/sub/deep.rs": {
                    "status": "A", "added": ["assert_eq!(1, 1);"], "removed": [],
                },
            }
            with mock.patch.object(core, "changes", return_value=nested_src_leaky):
                _, warns_nested_leaky = checks.check_tests(no_budget_policy)
            self.assertEqual(len(warns_nested_leaky), 1, warns_nested_leaky)
            self.assertIn("crates/storage-sqlite/src/store/tests（3 个红区测试文件聚合）", warns_nested_leaky[0])
            self.assertIn("净减少 1 条", warns_nested_leaky[0])

            # 不同子模块的 tests.rs 不得错误串组
            separate_submods = {
                "crates/storage-sqlite/src/store/tests.rs": {
                    "status": "M", "added": [], "removed": ["assert_eq!(1, 1);"],
                },
                "crates/storage-sqlite/src/store/wal/tests.rs": {
                    "status": "M", "added": ["assert_eq!(1, 1);"], "removed": [],
                },
            }
            with mock.patch.object(core, "changes", return_value=separate_submods):
                _, warns_sep = checks.check_tests(no_budget_policy)
            self.assertEqual(len(warns_sep), 1, warns_sep)
            self.assertIn("crates/storage-sqlite/src/store/tests.rs", warns_sep[0])

            # src-tauri/src/**/tests/*.rs 与根 tests/<mod>/**/*.rs 聚合
            tauri_and_root = {
                "src-tauri/src/commands/tests.rs": {"status": "M", "added": [], "removed": ["assert_eq!(1, 1);"] * 2},
                "src-tauri/src/commands/tests/acl.rs": {"status": "A", "added": ["assert_eq!(1, 1);"] * 2, "removed": []},
                "tests/root_mod.rs": {"status": "M", "added": [], "removed": ["assert_eq!(1, 1);"] * 2},
                "tests/root_mod/nested/sub.rs": {"status": "A", "added": ["assert_eq!(1, 1);"] * 2, "removed": []},
            }
            with mock.patch.object(core, "changes", return_value=tauri_and_root):
                _, warns_tr = checks.check_tests(no_budget_policy)
            self.assertEqual(warns_tr, [], warns_tr)


class DocsTest(IsolatedGitTestCase):
    def test_doc_budgets_enforce_max_chars(self):
        for item in POLICY["doc_budgets"]:
            self.assertGreater(item.get("max_chars", 0), 0, item["glob"])
            self.assertNotIn("harness/state", item["glob"])
        # 锁定启动常驻文档与交接预算上限，防止会话开头上下文回弹膨胀
        self.assertLessEqual(POLICY["handoff"]["max_lines"], 30)
        self.assertLessEqual(POLICY["handoff"]["max_chars"], 1500)
        budgets = {b["glob"]: b for b in POLICY["doc_budgets"]}
        self.assertLessEqual(budgets["AGENTS.md"]["max_lines"], 60)
        self.assertLessEqual(budgets["AGENTS.md"]["max_chars"], 3000)
        self.assertLessEqual(budgets["CLAUDE.md"]["max_lines"], 20)
        self.assertLessEqual(budgets["CLAUDE.md"]["max_chars"], 1000)
        gitignore = read(".gitignore")
        self.assertIn(".claude/launch.json", gitignore)
        self.assertIn(".claude/worktrees/", gitignore)
        with tempfile.TemporaryDirectory() as tmp:
            repo = clone_empty_git_repo(Path(tmp))
            (repo / "docs" / "exec-plans").mkdir(parents=True)
            (repo / "docs" / "README.md").write_text(
                "---\nstatus: active\nupdated: 2026-11-30\n---\n\n- [backlog](exec-plans/harness-backlog.md)\n",
                encoding="utf-8")
            (repo / "docs" / "exec-plans" / "harness-backlog.md").write_text(
                "---\nstatus: active\nupdated: 2026-11-30\n---\n\n" + "长文本" * 800 + "\n", encoding="utf-8")
            policy = {**POLICY, "doc_budgets": [{"glob": "docs/exec-plans/**/*.md", "max_lines": 200, "max_chars": 1000}]}
            with mock.patch.object(core, "ROOT", repo):
                errors, _ = checks.check_docs(policy)
            self.assertTrue(any("字符" in e and "harness-backlog.md" in e for e in errors), errors)
            self.assertFalse((repo / "harness").exists())

    def test_pr_size_check_warns_only_on_oversized_code_changes(self):
        lines_only = {"src/huge.ts": {"status": "A", "added": ["const x = 1;"] * 2100, "removed": []}}
        files_only = {f"src/f_{i}.ts": {"status": "A", "added": ["export const n = 1;"], "removed": []} for i in range(31)}
        small_with_lock = {
            "src/a.ts": {"status": "M", "added": ["const a = 1;"] * 10, "removed": []},
            "Cargo.lock": {"status": "M", "added": ["line"] * 5000, "removed": []},
            "docs/specs/T-001.md": {"status": "A", "added": ["text"] * 500, "removed": []},
        }
        with mock.patch.object(core, "changes", return_value=lines_only):
            warns_lines = checks.check_pr_size(POLICY)
        self.assertTrue(warns_lines)
        self.assertTrue(any("2100 行" in w for w in warns_lines), warns_lines)
        with mock.patch.object(core, "changes", return_value=files_only):
            warns_files = checks.check_pr_size(POLICY)
        self.assertTrue(warns_files)
        self.assertTrue(any("31 个文件" in w for w in warns_files), warns_files)
        with mock.patch.object(core, "changes", return_value=small_with_lock):
            warns_small = checks.check_pr_size(POLICY)
        self.assertEqual(warns_small, [])

        # 生产代码超 800 行（即使总代码 < 2000）须独立告警；纯测试 900 行不触发生产行告警
        prod_heavy = {"src/big.ts": {"status": "A", "added": ["const x = 1;"] * 850, "removed": []}}
        test_heavy = {"src/big.test.ts": {"status": "A", "added": ["expect(1).toBe(1);"] * 900, "removed": []}}
        with mock.patch.object(core, "changes", return_value=prod_heavy):
            warns_prod = checks.check_pr_size(POLICY)
        self.assertTrue(any("生产代码变更偏大" in w and "850 行" in w for w in warns_prod), warns_prod)
        with mock.patch.object(core, "changes", return_value=test_heavy):
            warns_test = checks.check_pr_size(POLICY)
        self.assertEqual(warns_test, [])

    def test_spec_hygiene_checks_task_refs_branch_status_and_high_risk_spi_warn(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = clone_empty_git_repo(Path(tmp))
            (repo / "docs" / "specs").mkdir(parents=True)
            (repo / "docs" / "README.md").write_text(
                "---\nstatus: active\nupdated: 2026-12-10\n---\n\n- [specs](specs/README.md)\n",
                encoding="utf-8",
            )
            (repo / "docs" / "specs" / "README.md").write_text(
                "---\nstatus: active\nupdated: 2026-12-10\n---\n\n"
                "| 任务 | 规格 | 风险 | 依赖 |\n|---|---|---|---|\n"
                "| T-074 | [测试任务](T-074-demo.md) | high | - |\n",
                encoding="utf-8",
            )
            spec = repo / "docs" / "specs" / "T-074-demo.md"
            spec.write_text(
                "---\nstatus: doing\nupdated: 2026-12-10\n---\n\n"
                "# T-074\n\n本任务依赖未登记的 T-999，并扩展 AgentEvent 枚举。\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=repo, check=True, capture_output=True)
            subprocess.run(["git", "commit", "-m", "docs: 初始化"], cwd=repo, check=True, capture_output=True)
            subprocess.run(["git", "checkout", "-b", "task/T-074-demo"], cwd=repo, check=True, capture_output=True)

            fake_changes = {"docs/specs/T-074-demo.md": {"status": "M", "added": ["AgentEvent"], "removed": []}}
            with mock.patch.object(core, "ROOT", repo), \
                    mock.patch.object(core, "changes", return_value=fake_changes), \
                    mock.patch.dict(os.environ, {"GITHUB_EVENT_NAME": "", "GITHUB_HEAD_REF": ""}, clear=False):
                errs_local, warns_local = checks.check_docs(POLICY)
            self.assertTrue(any("T-999" in e for e in errs_local), errs_local)
            self.assertFalse(any("status 改为 done" in e for e in errs_local), errs_local)
            self.assertTrue(any("status 改为 done" in w for w in warns_local), warns_local)
            self.assertTrue(any("AgentEvent/Storage" in w for w in warns_local), warns_local)

            # PR CI 场景下先切为真实 detached HEAD（验证 git branch --show-current 为空时依赖 GITHUB_HEAD_REF）
            subprocess.run(["git", "checkout", "--detach", "HEAD"], cwd=repo, check=True, capture_output=True)
            spec.write_text(
                "---\nstatus: doing\nupdated: 2026-12-10\n---\n\n# T-074\n\n引用已登记 T-074。\n",
                encoding="utf-8",
            )
            with mock.patch.object(core, "ROOT", repo), \
                    mock.patch.object(core, "changes", return_value={}), \
                    mock.patch.dict(
                        os.environ,
                        {"GITHUB_EVENT_NAME": "pull_request", "GITHUB_HEAD_REF": "task/T-074-demo"},
                        clear=False,
                    ):
                self.assertEqual(core.git("branch", "--show-current").stdout.strip(), "")
                errs_pr, _ = checks.check_docs(POLICY)
            self.assertTrue(any("T-074-demo.md" in e and "status 改为 done" in e for e in errs_pr), errs_pr)

            # 改为 done 后 PR 场景通过
            spec.write_text(
                "---\nstatus: done\nupdated: 2026-12-10\n---\n\n# T-074\n\n引用已登记 T-074。\n",
                encoding="utf-8",
            )
            with mock.patch.object(core, "ROOT", repo), \
                    mock.patch.object(core, "changes", return_value={}), \
                    mock.patch.dict(
                        os.environ,
                        {"GITHUB_EVENT_NAME": "pull_request", "GITHUB_HEAD_REF": "task/T-074-demo"},
                        clear=False,
                    ):
                errs_ok, warns_ok = checks.check_docs(POLICY)
            self.assertEqual(errs_ok, [])
            self.assertEqual(warns_ok, [])

    def test_h053_frontmatter_status_enum_and_completed_dir_done_check(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = clone_empty_git_repo(Path(tmp))
            (repo / "docs" / "exec-plans" / "completed").mkdir(parents=True)
            (repo / "docs" / "specs").mkdir(parents=True)
            (repo / "docs" / "README.md").write_text(
                "---\nstatus: active\nupdated: 2026-12-10\n---\n\n"
                "- [bad](exec-plans/completed/bad-plan.md)\n"
                "- [active](exec-plans/completed/still-active.md)\n"
                "- [log](exec-plans/completed/harness-changelog.md)\n"
                "- [spec](specs/T-001-demo.md)\n",
                encoding="utf-8",
            )
            (repo / "docs" / "exec-plans" / "completed" / "bad-plan.md").write_text(
                "---\nstatus: completed\nupdated: 2026-12-10\n---\n", encoding="utf-8"
            )
            (repo / "docs" / "exec-plans" / "completed" / "still-active.md").write_text(
                "---\nstatus: active\nupdated: 2026-12-10\n---\n", encoding="utf-8"
            )
            (repo / "docs" / "exec-plans" / "completed" / "harness-changelog.md").write_text(
                "---\nstatus: active\nupdated: 2026-12-10\n---\n", encoding="utf-8"
            )
            (repo / "docs" / "specs" / "T-001-demo.md").write_text(
                "---\nstatus: accepted\nupdated: 2026-12-10\n---\n", encoding="utf-8"
            )
            with mock.patch.object(core, "ROOT", repo):
                errs, _ = checks.check_docs(POLICY)
            self.assertTrue(any("bad-plan.md" in e and "status='completed' 非法" in e for e in errs), errs)
            self.assertTrue(any("still-active.md" in e and "必须为 done" in e for e in errs), errs)
            self.assertTrue(any("T-001-demo.md" in e and "status='accepted' 非法" in e for e in errs), errs)
            self.assertFalse(any("harness-changelog.md" in e for e in errs), errs)

        # 模板契约校验：adr.md（proposed）、spec.md（todo）、exec-plan.md（active）在对应目标路径下均须通过 check_docs
        with tempfile.TemporaryDirectory() as tmp:
            repo = clone_empty_git_repo(Path(tmp))
            (repo / "docs" / "architecture" / "adr").mkdir(parents=True)
            (repo / "docs" / "exec-plans" / "active").mkdir(parents=True)
            (repo / "docs" / "specs").mkdir(parents=True)
            (repo / "docs" / "README.md").write_text(
                "---\nstatus: active\nupdated: 2026-12-10\n---\n\n"
                "- [adr](architecture/adr/0026-demo.md)\n"
                "- [plan](exec-plans/active/demo-plan.md)\n"
                "- [specs](specs/README.md)\n",
                encoding="utf-8",
            )
            (repo / "docs" / "specs" / "README.md").write_text(
                "---\nstatus: active\nupdated: 2026-12-10\n---\n\n"
                "| 任务 | 规格 | 风险 | 依赖 |\n|---|---|---|---|\n"
                "| T-087 | [示例](T-087-demo.md) | low | - |\n",
                encoding="utf-8",
            )
            tpl_targets = (
                ("harness/templates/adr.md", repo / "docs" / "architecture" / "adr" / "0026-demo.md"),
                ("harness/templates/exec-plan.md", repo / "docs" / "exec-plans" / "active" / "demo-plan.md"),
                ("harness/templates/spec.md", repo / "docs" / "specs" / "T-087-demo.md"),
            )
            for src_rel, dest in tpl_targets:
                content = read(src_rel).replace("YYYY-MM-DD", "2026-12-10").replace("T-xxx", "T-087")
                dest.write_text(content, encoding="utf-8")
            with mock.patch.object(core, "ROOT", repo):
                errs_tpl, _ = checks.check_docs(POLICY)
            self.assertEqual(errs_tpl, [], errs_tpl)

            # 工作区删除已跟踪文档（未 git rm）时 check_docs 不得抛 FileNotFoundError
            (repo / "docs" / "architecture" / "adr" / "0026-demo.md").unlink()
            with mock.patch.object(core, "ROOT", repo), \
                    mock.patch.object(core, "all_files", return_value=[
                        "docs/README.md",
                        "docs/specs/README.md",
                        "docs/specs/T-087-demo.md",
                        "docs/exec-plans/active/demo-plan.md",
                        "docs/architecture/adr/0026-demo.md",
                    ]):
                errs_del, _ = checks.check_docs(POLICY)
            self.assertTrue(any("链接失效" in e and "0026-demo.md" in e for e in errs_del), errs_del)


class ArchTest(IsolatedGitTestCase):
    def test_rust_prod_lines_masks_cfg_test_items_without_dropping_following_prod_code(self):
        # 前置单项 #[cfg(test)] 不得截断后续生产代码（H-041 原假阴性根因）
        src_mod_decl = "#[cfg(test)]\nmod tests;\n" + "fn prod() {}\n" * 651
        self.assertEqual(checks.rust_prod_lines(src_mod_decl), 651)

        src_use_decl = "#[cfg(test)]\nuse std::sync::Weak;\nfn a() {}\nfn b() {}\n"
        self.assertEqual(checks.rust_prod_lines(src_use_decl), 2)

        # 内联 #[cfg(test)] mod tests { ... } 含注释、原始串、转义串、字符字面量、数组分号均正确屏蔽
        src_inline = (
            "pub fn keep() {\n"
            "    let s = \"#[cfg(test)] mod fake;\";\n"
            "    let c = '\\'';\n"
            "    let q = '\"';\n"
            "    let f = \"a\fb\u2028c\";\n"
            "    let _ = (s, c, q, f);\n"
            "}\n"
            "/* #[cfg(test)] /* nested */ */\n"
            "#[cfg(test)]\n"
            "#[allow(dead_code)]\n"
            "mod tests {\n"
            "    fn helper() -> [u8; 4] {\n"
            "        let raw = r#\" } not closing \"#;\n"
            "        let esc = \"\\\"}\";\n"
            "        let _ = (raw, esc);\n"
            "        [0; 4]\n"
            "    }\n"
            "}\n"
            "pub fn tail_prod() {}\n"
        )
        self.assertEqual(checks.rust_prod_lines(src_inline.replace("\n", "\r\n")), 9)

        # 文件级 #![cfg(test)] 整个文件不计生产行数；但模块内的 #![cfg(test)] 不得清空外层生产代码
        self.assertEqual(checks.rust_prod_lines("#![cfg(test)]\nfn only_test() {}\n"), 0)
        inner_inner_attr = "fn prod() {}\n" * 651 + "mod inner {\n    #![cfg(test)]\n    fn t() {}\n}\n"
        self.assertGreaterEqual(checks.rust_prod_lines(inner_inner_attr), 651)

        # 函数参数、结构体字段与枚举变体上的 #[cfg(test)] 不得括号下溢或跨出外层界符吞掉后续生产代码
        param_with_comma = (
            "pub fn run(\n    a: i32,\n    #[cfg(test)] hook: Option<fn()>,\n) {\n"
            + "    let _x = 1;\n" * 651
            + "}\n"
        )
        self.assertGreaterEqual(checks.rust_prod_lines(param_with_comma), 651)

        param_without_comma = (
            "pub fn run(a: i32, #[cfg(test)] hook: Option<fn()>) {\n"
            + "    let _x = 1;\n" * 651
            + "}\n"
        )
        self.assertGreaterEqual(checks.rust_prod_lines(param_without_comma), 651)

        struct_field_last = (
            "pub struct S {\n    pub a: i32,\n    #[cfg(test)]\n    pub flag: bool\n}\n"
            + "pub fn big() {\n"
            + "    let _x = 1;\n" * 651
            + "}\n"
        )
        self.assertGreaterEqual(checks.rust_prod_lines(struct_field_last), 651)

        struct_field_mid = (
            "pub struct Big {\n    #[cfg(test)]\n    pub map: std::collections::HashMap<String, Vec<i32>>,\n"
            + "    pub f: i32,\n" * 651
            + "}\n"
        )
        self.assertGreaterEqual(checks.rust_prod_lines(struct_field_mid), 651)

        enum_variant = (
            "pub enum E {\n    #[cfg(test)]\n    Mock { x: i32 },\n"
            + "    Real,\n" * 651
            + "}\n"
        )
        self.assertGreaterEqual(checks.rust_prod_lines(enum_variant), 651)

    def test_check_arch_enforces_limit_and_baseline_ratchet(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = clone_empty_git_repo(Path(tmp))
            (repo / "crates" / "demo" / "src" / "prune").mkdir(parents=True)
            (repo / "crates" / "demo" / "tests").mkdir(parents=True)
            (repo / "src" / "test").mkdir(parents=True)
            (repo / "harness").mkdir(parents=True)

            # 正常生产文件与应被排除的测试文件（800 行测试不报错）
            (repo / "crates" / "demo" / "src" / "ok.rs").write_text("fn ok() {}\n" * 10, encoding="utf-8")
            (repo / "crates" / "demo" / "src" / "prune" / "tests.rs").write_text("fn t() {}\n" * 800, encoding="utf-8")
            (repo / "crates" / "demo" / "tests" / "layering.rs").write_text("fn t() {}\n" * 800, encoding="utf-8")
            (repo / "src" / "ok.tsx").write_text("export const x = 1;\n" * 10, encoding="utf-8")
            (repo / "src" / "ok.test.tsx").write_text("const t = 1;\n" * 800, encoding="utf-8")
            (repo / "src" / "test" / "guard.test.ts").write_text("export const t = 1;\n" * 800, encoding="utf-8")
            (repo / "src" / "test" / "small-helper.ts").write_text("export const h = 1;\n" * 20, encoding="utf-8")

            # 存量棘轮文件（恰好等于基线 700 行）
            legacy = repo / "crates" / "demo" / "src" / "legacy.rs"
            legacy.write_text("fn l() {}\n" * 700, encoding="utf-8")
            baseline_file = repo / "harness" / "arch-baseline.json"
            baseline_file.write_text(
                json.dumps({"max_prod_lines": {"crates/demo/src/legacy.rs": 700}}),
                encoding="utf-8",
            )

            with mock.patch.object(core, "ROOT", repo):
                with mock.patch.object(core, "all_files", side_effect=lambda: _walk_repo_files(repo)):
                    self.assertEqual(checks.check_arch(POLICY), ([], []))

                    # 新文件超 650 行（含前置 #[cfg(test)] mod tests;、CSS 与 src/test/ 支撑代码）必须报错
                    big_rs = repo / "crates" / "demo" / "src" / "big.rs"
                    big_rs.write_text("#[cfg(test)]\nmod tests;\n" + "fn x() {}\n" * 651, encoding="utf-8")
                    big_ts = repo / "src" / "big.tsx"
                    big_ts.write_text("export const n = 1;\n" * 651, encoding="utf-8")
                    big_css = repo / "src" / "styles.css"
                    big_css.write_text(".a { color: inherit; }\n" * 651, encoding="utf-8")
                    (repo / "src" / "styles").mkdir(parents=True, exist_ok=True)
                    big_sub_css = repo / "src" / "styles" / "extra.css"
                    big_sub_css.write_text(".b { color: inherit; }\n" * 651, encoding="utf-8")
                    big_test_helper = repo / "src" / "test" / "bloated-helper.ts"
                    big_test_helper.write_text("export const h = 1;\n" * 651, encoding="utf-8")
                    errs, _ = checks.check_arch(POLICY)
                    self.assertTrue(any("crates/demo/src/big.rs" in e for e in errs), errs)
                    self.assertTrue(any("src/big.tsx" in e for e in errs), errs)
                    self.assertTrue(any("src/styles.css" in e for e in errs), errs)
                    self.assertTrue(any("src/styles/extra.css" in e for e in errs), errs)
                    self.assertTrue(any("src/test/bloated-helper.ts" in e for e in errs), errs)
                    self.assertFalse(any("guard.test.ts" in e for e in errs), errs)
                    big_rs.unlink()
                    big_ts.unlink()
                    big_css.unlink()
                    big_sub_css.unlink()
                    big_test_helper.unlink()

                    # 棘轮反弹（701 > 700）必须报错
                    legacy.write_text("fn l() {}\n" * 701, encoding="utf-8")
                    errs_rebound, _ = checks.check_arch(POLICY)
                    self.assertTrue(any("legacy.rs" in e and "701" in e for e in errs_rebound), errs_rebound)

                    # 棘轮下降到 680（> 650 但 < 700）通过并提示收紧基线
                    legacy.write_text("fn l() {}\n" * 680, encoding="utf-8")
                    errs_shrink, warns_shrink = checks.check_arch(POLICY)
                    self.assertEqual(errs_shrink, [])
                    self.assertTrue(any("legacy.rs" in w and "收紧" in w for w in warns_shrink), warns_shrink)

                    # 降到 <= 650 时通过并提示移除基线条目
                    legacy.write_text("fn l() {}\n" * 600, encoding="utf-8")
                    errs_done, warns_done = checks.check_arch(POLICY)
                    self.assertEqual(errs_done, [])
                    self.assertTrue(any("legacy.rs" in w and "移除" in w for w in warns_done), warns_done)

                    # 失效基线（指向不存在文件）与冗余基线（上限 <= 650）均报错
                    baseline_file.write_text(
                        json.dumps({
                            "max_prod_lines": {
                                "crates/demo/src/missing.rs": 700,
                                "crates/demo/src/ok.rs": 650,
                            }
                        }),
                        encoding="utf-8",
                    )
                    errs_bad, _ = checks.check_arch(POLICY)
                    self.assertTrue(any("missing.rs" in e for e in errs_bad), errs_bad)
                    self.assertTrue(any("ok.rs" in e for e in errs_bad), errs_bad)

                    # allow_too_many_lines 棘轮：禁止未登记文件新增 allow、禁止文件级 #![allow]、允许注释与 #[cfg(test)] 内出现
                    baseline_file.write_text(
                        json.dumps({
                            "max_prod_lines": {},
                            "allow_too_many_lines": {"crates/demo/src/legacy.rs": 1},
                        }),
                        encoding="utf-8",
                    )
                    legacy.write_text(
                        "#[allow(clippy::too_many_lines)]\nfn old() {}\n"
                        "// #[allow(clippy::too_many_lines)]\n"
                        "#[cfg(test)]\nmod tests { #[allow(clippy::too_many_lines)] fn t() {} }\n",
                        encoding="utf-8",
                    )
                    self.assertEqual(checks.check_arch(POLICY), ([], []))

                    # 未登记文件新增 #[allow(clippy::too_many_lines)] 或 #[cfg_attr(..., allow(clippy::pedantic))] 必须报错
                    ok_rs = repo / "crates" / "demo" / "src" / "ok.rs"
                    ok_rs.write_text("#[allow(clippy::too_many_lines)]\nfn sneak() {}\n", encoding="utf-8")
                    errs_allow, _ = checks.check_arch(POLICY)
                    self.assertTrue(any("ok.rs" in e and "too_many_lines" in e for e in errs_allow), errs_allow)

                    ok_rs.write_text("#[cfg_attr(not(test), allow(clippy::pedantic))]\nfn sneak() {}\n", encoding="utf-8")
                    errs_ped, _ = checks.check_arch(POLICY)
                    self.assertTrue(any("ok.rs" in e and "too_many_lines" in e for e in errs_ped), errs_ped)

                    # 文件级 #![allow(clippy::too_many_lines)] 即使在基线中也一律禁止
                    ok_rs.write_text("fn ok() {}\n", encoding="utf-8")
                    legacy.write_text("#![allow(clippy::too_many_lines)]\nfn old() {}\n", encoding="utf-8")
                    errs_inner, _ = checks.check_arch(POLICY)
                    self.assertTrue(any("legacy.rs" in e and "#![allow" in e for e in errs_inner), errs_inner)

                    # 存量清零后通过并提醒移除基线
                    legacy.write_text("fn refactored() {}\n", encoding="utf-8")
                    errs_clear, warns_clear = checks.check_arch(POLICY)
                    self.assertEqual(errs_clear, [])
                    self.assertTrue(any("legacy.rs" in w and "移除" in w for w in warns_clear), warns_clear)

                # G-04 软告警（> 500 且 <= 650，仅对本次改动文件提醒避免存量刷屏）与 harness / .pi 生产脚本纳入体量监控（真实 git ls-files + diff）
                baseline_file.write_text(json.dumps({"max_prod_lines": {}}), encoding="utf-8")
                (repo / "harness" / "bin").mkdir(parents=True)
                (repo / "harness" / "tests").mkdir(parents=True)
                (repo / ".pi" / "extensions" / "hx").mkdir(parents=True)
                (repo / "harness" / "bin" / "old_warn.py").write_text("x = 1\n" * 520, encoding="utf-8")
                subprocess.run(["git", "add", "."], cwd=repo, check=True, capture_output=True)
                subprocess.run(["git", "commit", "-m", "chore: 基线提交"], cwd=repo, check=True, capture_output=True)
                (repo / "harness" / "bin" / "warn.py").write_text("x = 1\n" * 520, encoding="utf-8")
                (repo / "harness" / "tests" / "big_test.py").write_text("x = 1\n" * 800, encoding="utf-8")
                (repo / ".pi" / "extensions" / "hx" / "index.test.ts").write_text("const t = 1;\n" * 800, encoding="utf-8")
                (repo / ".pi" / "extensions" / "hx" / "index.ts").write_text("export const x = 1;\n" * 651, encoding="utf-8")
                (repo / "scripts").mkdir(parents=True)
                (repo / "scripts" / "big.ts").write_text("export const s = 1;\n" * 651, encoding="utf-8")
                (repo / "scripts" / "big.test.ts").write_text("const st = 1;\n" * 800, encoding="utf-8")
                errs_ext, warns_ext = checks.check_arch(POLICY)
                self.assertTrue(any(".pi/extensions/hx/index.ts" in e for e in errs_ext), errs_ext)
                self.assertTrue(any("scripts/big.ts" in e for e in errs_ext), errs_ext)
                self.assertFalse(any("big_test.py" in e or "index.test.ts" in e or "big.test.ts" in e for e in errs_ext), errs_ext)
                self.assertTrue(any("harness/bin/warn.py" in w and "500" in w for w in warns_ext), warns_ext)
                self.assertFalse(any("old_warn.py" in w for w in warns_ext), warns_ext)

    def test_css_gradient_guard_enforces_single_whitelisted_linear_gradient(self):
        # 正向：白名单 src/styles.css 的 @utility composer-fade 内单条 linear-gradient 与注释/字符串不误报
        clean_css = (
            "/* linear-gradient(red, blue) */\n"
            '.quote::after { content: "radial-gradient(red, blue)"; }\n'
            "@utility composer-fade {\n"
            "  background-image: linear-gradient(to top, var(--surface-canvas), transparent);\n"
            "}\n"
        )
        self.assertEqual(checks.scan_css_gradients("src/styles.css", clean_css), [])

        # 负向：白名单块外渐变、注释拆词绕过、非 linear 渐变、同块多条渐变、重复声明白名单块、其他 CSS 文件均拦截
        bad_cases = [
            ("src/styles.css", ".hero { background: linear-gradient(red, blue); }\n"),
            ("src/styles.css", ".hero { background: linear-gradient/*bypass*/(red, blue); }\n"),
            ("src/styles.css", "@utility composer-fade { background: radial-gradient(red, blue); }\n"),
            ("src/styles.css", "@utility composer-fade { background: repeating-linear-gradient(red, blue); }\n"),
            (
                "src/styles.css",
                "@utility composer-fade { background: linear-gradient(red, blue), linear-gradient(green, yellow); }\n",
            ),
            (
                "src/styles.css",
                "@utility composer-fade { background: linear-gradient(red, blue); }\n"
                "@utility composer-fade { background: linear-gradient(green, yellow); }\n",
            ),
            ("src/styles.css", "@utility other-fade { background: linear-gradient(red, blue); }\n"),
            ("src/styles/terminal.css", ".term { background: linear-gradient(red, blue); }\n"),
            ("src/styles/syntax.css", "@utility composer-fade { background: linear-gradient(red, blue); }\n"),
            ("src/features/extra.css", "@utility composer-fade { background: linear-gradient(red, blue); }\n"),
        ]
        for rel, css in bad_cases:
            errs = checks.scan_css_gradients(rel, css)
            self.assertTrue(errs, f"应拦截：{rel} -> {css!r}")

        # 端到端验证 check_css_gradients 扫描 src/styles/*.css 子目录
        with tempfile.TemporaryDirectory() as tmp:
            repo = clone_empty_git_repo(Path(tmp))
            (repo / "src" / "styles").mkdir(parents=True)
            (repo / "src" / "styles" / "bad.css").write_text(".x { background: radial-gradient(red, blue); }\n", encoding="utf-8")
            with mock.patch.object(core, "ROOT", repo):
                errs_dir = checks.check_css_gradients(POLICY)
            self.assertTrue(any("src/styles/bad.css" in e for e in errs_dir), errs_dir)

    def test_inline_test_lines_ratchet_and_extra_baseline_validation(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            (repo / "crates" / "demo" / "src").mkdir(parents=True)
            (repo / "src").mkdir(parents=True)
            (repo / "harness").mkdir(parents=True)

            big_inline = "pub fn ok() {}\n#[cfg(test)]\nmod tests {\n" + "    fn t() {}\n" * 250 + "}\n"
            rs_file = repo / "crates" / "demo" / "src" / "lib.rs"
            rs_file.write_text(big_inline, encoding="utf-8")
            (repo / "src" / "Comp.tsx").write_text("export function Comp() { return null; }\n", encoding="utf-8")
            bfile = repo / "harness" / "arch-baseline.json"
            bfile.write_text(json.dumps({"max_prod_lines": {}}), encoding="utf-8")

            with mock.patch.object(core, "ROOT", repo), \
                    mock.patch.object(core, "all_files", side_effect=lambda: _walk_repo_files(repo)):
                errs, _ = checks.check_arch(POLICY)
                self.assertTrue(any("H-049" in e and "crates/demo/src/lib.rs" in e for e in errs), errs)

                # 登记棘轮后通过；反弹 1 行报错；降回 <= 250 时提醒移除
                bfile.write_text(
                    json.dumps({
                        "max_prod_lines": {},
                        "max_inline_test_lines": {"crates/demo/src/lib.rs": 253},
                        "component_complexity": {"src/Comp.tsx#Comp": {"useState": 9}},
                        "dead_exports": ["src/Comp.tsx#Comp"],
                        "dead_reexports": {"src/Comp.tsx": 1},
                        "unused_css_tokens": ["--color-demo"],
                        "control_rhythm": {"src/Comp.tsx": 1},
                    }),
                    encoding="utf-8",
                )
                self.assertEqual(checks.check_arch(POLICY), ([], []))

                rs_file.write_text(big_inline + "    // extra\n", encoding="utf-8")
                # 追加在块外不算内联测试；加进块内反弹 1 行应报错
                rs_file.write_text(
                    "pub fn ok() {}\n#[cfg(test)]\nmod tests {\n" + "    fn t() {}\n" * 251 + "}\n",
                    encoding="utf-8",
                )
                errs_reb, _ = checks.check_arch(POLICY)
                self.assertTrue(any("超出基线棘轮上限 253" in e for e in errs_reb), errs_reb)

                # 校验非法 component_complexity / dead_exports / unused_css_tokens 基线条目
                rs_file.write_text("pub fn ok() {}\n", encoding="utf-8")
                bfile.write_text(
                    json.dumps({
                        "max_prod_lines": {},
                        "component_complexity": {"src/Missing.tsx#X": {"useState": 8}},
                        "dead_exports": ["src/Missing.tsx#dead"],
                        "unused_css_tokens": ["bad-token"],
                        "control_rhythm": {"src/Missing.tsx": 1, "src/Comp.tsx": 0},
                    }),
                    encoding="utf-8",
                )
                errs_meta, _ = checks.check_arch(POLICY)
                self.assertTrue(any("component_complexity" in e for e in errs_meta), errs_meta)
                self.assertTrue(any("dead_exports" in e for e in errs_meta), errs_meta)
                self.assertTrue(any("unused_css_tokens" in e for e in errs_meta), errs_meta)
                self.assertTrue(any("control_rhythm[src/Missing.tsx]" in e for e in errs_meta), errs_meta)
                self.assertTrue(any("control_rhythm[src/Comp.tsx]" in e for e in errs_meta), errs_meta)

    def test_repo_arch_and_clippy_too_many_lines_config_pass(self):
        clippy_cfg = tomllib.loads(read("clippy.toml"))
        self.assertEqual(clippy_cfg.get("too-many-lines-threshold"), 150)
        cargo_cfg = tomllib.loads(read("Cargo.toml"))
        tml = cargo_cfg.get("workspace", {}).get("lints", {}).get("clippy", {}).get("too_many_lines")
        level = tml.get("level") if isinstance(tml, dict) else tml
        self.assertIn(level, ("warn", "deny"), f"Cargo.toml [workspace.lints.clippy] 必须启用 too_many_lines，实际：{tml!r}")
        unnameable = cargo_cfg.get("workspace", {}).get("lints", {}).get("rust", {}).get("unnameable_types")
        unnameable_level = unnameable.get("level") if isinstance(unnameable, dict) else unnameable
        self.assertIn(
            unnameable_level,
            ("warn", "deny"),
            f"Cargo.toml [workspace.lints.rust] 必须启用 unnameable_types（H-055），实际：{unnameable!r}",
        )
        # 日常门禁 rs-clippy 检查生产目标（--lib --bins）并传 -D warnings，定时/手动 CI 另跑 --all-targets 兜底
        rust_step_names = [name for name, _, _ in hx._RUST_STEPS]
        self.assertNotIn("rs-clippy-prod", rust_step_names)
        clippy_step = next(cmd for name, cmd, _ in hx._RUST_STEPS if name == "rs-clippy")
        self.assertIn("--lib", clippy_step)
        self.assertIn("--bins", clippy_step)
        self.assertIn("-D", clippy_step)
        self.assertIn("warnings", clippy_step)
        ci_text = read(".github/workflows/ci.yml")
        self.assertIn("cargo clippy --workspace --lib --bins -- -D warnings", ci_text)
        self.assertIn("cargo clippy --workspace --all-targets -- -D warnings", ci_text)
        self.assertNotIn("rs-clippy-prod", ci_text)
        self.assertNotIn("-D clippy::let_underscore_must_use", ci_text)
        # hx check arch 内部调用 checks.check_arch(POLICY) 并仅在零硬错误时返回 0（单次全仓扫描避免重复 I/O）
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            rc = hx.main(["check", "arch"])
        self.assertEqual(rc, 0, buf.getvalue())
        self.assertIn("check arch：通过", buf.getvalue())


class AgentsTest(unittest.TestCase):
    def test_generated_agents_in_sync(self):
        expected = hx.render_agents()
        for path, content in expected.items():
            self.assertEqual(path.read_text(encoding="utf-8"), content, path)
        self.assertEqual(hx._orphan_generated(expected), [])

    def test_reviewer_runs_at_high_effort(self):
        roles = core.read_json(ROOT / "harness" / "agents" / "roles.json")
        self.assertEqual(roles["reviewer"]["claude"].get("effort"), "high")
        self.assertEqual(roles["reviewer"]["agy"].get("model"), "pro")
        self.assertIn("effort: high", read(".claude/agents/reviewer.md"))

    def test_roles_are_exactly_planner_explorer_reviewer(self):
        roles = core.read_json(ROOT / "harness" / "agents" / "roles.json")
        self.assertEqual(list(roles), ["planner", "explorer", "reviewer"])
        for name in roles:
            self.assertTrue((ROOT / "harness" / "agents" / f"{name}.md").is_file(), name)
            self.assertTrue((ROOT / ".agents" / "agents" / f"{name}.md").is_file(), name)
            self.assertTrue((ROOT / ".pi" / "agents" / f"{name}.md").is_file(), name)
        # Claude 侧检索用内置 Explore，不生成自定义 explorer
        self.assertIsNone(roles["explorer"]["claude"])
        rendered = hx.render_agents()
        self.assertNotIn(ROOT / ".claude" / "agents" / "explorer.md", rendered)
        self.assertIn(ROOT / ".agents" / "agents" / "explorer.md", rendered)
        self.assertIn(ROOT / ".pi" / "agents" / "explorer.md", rendered)
        self.assertFalse((ROOT / ".claude" / "agents" / "explorer.md").exists())
        self.assertTrue((ROOT / ".claude" / "agents" / "planner.md").is_file())
        self.assertTrue((ROOT / ".claude" / "agents" / "reviewer.md").is_file())

    def test_sync_agents_reports_and_removes_orphaned_generated_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            for rel in (".claude/agents", ".agents/agents", ".pi/agents"):
                (repo / rel).mkdir(parents=True)
            orphan_claude = repo / ".claude" / "agents" / "gardener.md"
            orphan_claude.write_text("---\nname: gardener\n---\n" + hx.GEN_NOTE + "旧角色\n", encoding="utf-8")
            orphan_agy = repo / ".agents" / "agents" / "evaluator.md"
            orphan_agy.write_text("---\nname: evaluator\n---\n" + hx.GEN_NOTE + "旧角色\n", encoding="utf-8")
            orphan_pi = repo / ".pi" / "agents" / "implementer.md"
            orphan_pi.write_text("---\nname: implementer\n---\n" + hx.GEN_NOTE + "旧角色\n", encoding="utf-8")
            handwritten_claude = repo / ".claude" / "agents" / "custom.md"
            handwritten_claude.write_text("---\nname: custom\n---\n手写角色\n", encoding="utf-8")
            handwritten_agy = repo / ".agents" / "agents" / "local.md"
            handwritten_agy.write_text("---\nname: local\n---\n手写角色\n", encoding="utf-8")
            handwritten_pi = repo / ".pi" / "agents" / "local.md"
            handwritten_pi.write_text("---\nname: local\n---\n手写角色\n", encoding="utf-8")
            with mock.patch.object(core, "ROOT", repo), \
                    mock.patch.object(hx, "render_agents", return_value={repo / ".claude" / "agents" / "planner.md": "a\nb\n"}):
                buf = io.StringIO()
                with contextlib.redirect_stdout(buf):
                    rc_check = hx.cmd_sync_agents(True)
                self.assertEqual(rc_check, 1)
                self.assertIn(".claude/agents/planner.md", buf.getvalue())
                self.assertIn(".claude/agents/gardener.md", buf.getvalue())
                self.assertIn(".agents/agents/evaluator.md", buf.getvalue())
                self.assertIn(".pi/agents/implementer.md", buf.getvalue())
                self.assertFalse((repo / ".claude" / "agents" / "planner.md").exists())
                self.assertTrue(orphan_claude.exists())
                self.assertTrue(orphan_agy.exists())
                self.assertTrue(orphan_pi.exists())
                with contextlib.redirect_stdout(io.StringIO()):
                    self.assertEqual(hx.cmd_sync_agents(False), 0)
            self.assertFalse(orphan_claude.exists())
            self.assertFalse(orphan_agy.exists())
            self.assertFalse(orphan_pi.exists())
            self.assertTrue(handwritten_claude.exists())
            self.assertTrue(handwritten_agy.exists())
            self.assertTrue(handwritten_pi.exists())
            self.assertTrue((repo / ".claude" / "agents" / "planner.md").is_file())
            self.assertEqual((repo / ".claude" / "agents" / "planner.md").read_bytes(), b"a\nb\n")

    def test_agy_roles_use_current_runtime_tools_and_readonly_roles_omit_writers(self):
        roles = core.read_json(ROOT / "harness" / "agents" / "roles.json")
        banned_tools = {
            "finish",
            "view_file",
            "write_to_file",
            "replace_file_content",
            "multi_replace_file_content",
            "grep_search",
            "find_by_name",
            "list_dir",
            "read_url_content",
        }
        write_tools = {"write_file", "edit_file"} | banned_tools

        self.assertIn("read_file", roles["planner"]["agy"]["tools"])
        self.assertEqual(roles["explorer"]["agy"]["tools"], ["read_file"])
        self.assertEqual(set(roles["reviewer"]["agy"]["tools"]), {"read_file", "run_command"})
        for name in ("planner", "explorer", "reviewer"):
            agy_tools = roles[name]["agy"]["tools"]
            self.assertTrue(banned_tools.isdisjoint(agy_tools), (name, agy_tools))
        for name in ("explorer", "reviewer"):
            self.assertTrue(write_tools.isdisjoint(roles[name]["agy"]["tools"]), name)
        self.assertNotIn("run_command", roles["explorer"]["agy"]["tools"])

    def test_review_schema_supports_static_review(self):
        schema = core.read_json(ROOT / "harness" / "templates" / "review-schema.json")
        finding = schema["properties"]["findings"]["items"]
        self.assertIn("gate_gap", finding["properties"])
        self.assertNotIn("gate_gap", finding["required"])  # 只有本可被机器拦住的问题才填
        self.assertIn("unverifiable", schema["properties"]["acceptance"]["items"]["properties"]["verdict"]["enum"])


class GitEnvTest(unittest.TestCase):
    def test_isolated_git_env_shields_outer_git_dir_from_temp_repo_fixtures(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp).resolve()
            outer = clone_empty_git_repo(base / "outer")
            inner = base / "inner"
            inner.mkdir()
            outer_cfg_path = outer / ".git" / "config"
            outer_cfg_path.write_text(
                outer_cfg_path.read_text(encoding="utf-8").replace("name = Test", "name = OuterUser"),
                encoding="utf-8",
            )
            outer_cfg_before = outer_cfg_path.read_text(encoding="utf-8")
            leaked = {"GIT_DIR": str(outer / ".git"), "GIT_WORK_TREE": str(outer),
                      "GIT_INDEX_FILE": str(outer / ".git" / "index"), "GIT_COMMON_DIR": str(outer / ".git")}
            with mock.patch.dict(os.environ, leaked):
                with isolated_git_env():
                    subprocess.run(["git", "init", "--template=", "-b", "main"], cwd=inner, check=True, capture_output=True)
                    subprocess.run(["git", "config", "user.name", "Test"], cwd=inner, check=True, capture_output=True)
                    with mock.patch.object(core, "ROOT", inner):
                        top = core.git("rev-parse", "--show-toplevel").stdout.strip()
                    self.assertEqual(Path(top).resolve(), inner)
            self.assertEqual(outer_cfg_path.read_text(encoding="utf-8"), outer_cfg_before)
            self.assertIn("name = OuterUser", outer_cfg_path.read_text(encoding="utf-8"))

    def test_fast_git_head_and_branch_match_git_across_unborn_detached_and_worktree(self):
        with isolated_git_env(), tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp).resolve()
            unborn = clone_empty_git_repo(base / "unborn")
            with mock.patch.object(core, "ROOT", unborn):
                self.assertEqual(core.current_branch(), "main")
                self.assertIsNone(core.head())
                self.assertEqual(core.base_ref(), core.EMPTY_TREE)

            repo, sha = clone_initial_git_repo(base / "repo")
            wt = base / "wt"
            subprocess.run(["git", "worktree", "add", "-b", "task/T-115-wt", str(wt), "main"], cwd=repo, check=True, capture_output=True)
            with mock.patch.object(core, "ROOT", repo):
                self.assertEqual(core.current_branch(), "main")
                self.assertEqual(core.head(), sha)
                self.assertEqual(core.base_ref(), sha)
            with mock.patch.object(core, "ROOT", wt):
                self.assertEqual(core.current_branch(), "task/T-115-wt")
                self.assertEqual(core.head(), sha)
                self.assertEqual(core.base_ref(), sha)
            subprocess.run(["git", "checkout", "--detach", "HEAD"], cwd=wt, check=True, capture_output=True)
            with mock.patch.object(core, "ROOT", wt):
                self.assertEqual(core.current_branch(), "")
                self.assertEqual(core.head(), sha)


class GateTest(IsolatedGitTestCase):
    """hx gate 是唯一的本地门禁实现，git 钩子只调用它；这里测分派行为，不测钩子脚本的措辞。"""

    @staticmethod
    def _run_gate(argv: list[str], changes: dict, staged: list[str]) -> tuple[int, list[tuple[list[str], dict]], list[str], str]:
        calls: list[tuple[list[str], dict]] = []

        def fake_run(cmd, **kwargs):
            calls.append((list(cmd), kwargs.get("env") or {}))
            return subprocess.CompletedProcess(cmd, 0, "", "")

        with mock.patch.object(core, "changes", return_value=changes), \
                mock.patch.object(hx, "_staged_paths", return_value=staged), \
                mock.patch.object(hx.subprocess, "run", side_effect=fake_run), \
                mock.patch.object(hx, "cmd_check", return_value=0) as m_chk, \
                mock.patch.object(hx, "cmd_sync_agents", return_value=0):
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                rc = hx.main(argv)
        return rc, calls, [c.args[0].what for c in m_chk.call_args_list], buf.getvalue()

    def test_staged_fast_runs_only_static_checks_of_staged_domains(self):
        # 分支上有纯 Rust 改动，但暂存区只有前端文件：--staged 只看暂存区，且按暂存文件跑增量 ESLint
        branch = {"crates/storage-sqlite/src/lib.rs": {"status": "M", "added": [], "removed": []}}
        rc, calls, checked, out = self._run_gate(["gate", "--staged", "--fast"], branch, ["src/app/App.tsx"])
        self.assertEqual(rc, 0, out)
        self.assertEqual(
            sorted(c[0][1:] for c in calls),
            [["eslint", "--max-warnings", "0", "src/app/App.tsx"], ["run", "typecheck"]],
        )
        self.assertEqual(checked, ["slop", "tests", "docs", "arch"])

        # 修改 eslint.config.js、arch-baseline.json 或样式文件时必须回退全仓 lint
        for full_trigger in ("eslint.config.js", "harness/arch-baseline.json", "tsconfig.json", "src/styles.css", "src/styles/terminal.css"):
            rc, calls, _, out = self._run_gate(["gate", "--staged", "--fast"], {}, [full_trigger])
            self.assertEqual(rc, 0, f"{full_trigger}: {out}")
            self.assertIn(["run", "lint"], [c[0][1:] for c in calls], full_trigger)

        rc, calls, _, out = self._run_gate(["gate", "--staged", "--fast"], branch, ["crates/storage-sqlite/src/lib.rs"])
        self.assertEqual([c[0][1:] for c in calls], [["fmt", "--all", "--", "--check"]])

        # 暂存 agent-core 源码时须同时触发前端与 Rust 静态检查（无暂存 JS/TS 时跳过增量 ESLint，保留 typecheck 与 rs-fmt）
        rc, calls, _, out = self._run_gate(["gate", "--staged", "--fast"], branch, ["crates/agent-core/src/lib.rs"])
        self.assertEqual(rc, 0, out)
        self.assertEqual(
            sorted(c[0][1:] for c in calls),
            [["fmt", "--all", "--", "--check"], ["run", "typecheck"]],
        )

        rc, calls, checked, out = self._run_gate(["gate", "--staged", "--fast"], {}, ["docs/a.md", "harness/policy.json"])
        self.assertEqual(calls, [], "只改文档与 harness 时 pre-commit 不跑前端、Rust 与 harness 自测")
        self.assertEqual(checked, ["slop", "tests", "docs", "arch"])
        self.assertIn("暂存区变更域：harness", out)

        # 空暂存区保守回退全量静态检查（不含单测、clippy 与 harness 自测）；静态检查并发执行
        rc, calls, checked, out = self._run_gate(["gate", "--staged", "--fast"], {}, [])
        self.assertEqual(rc, 0, out)
        fe_cmds = sorted(c[0][1:] for c in calls if Path(c[0][0]).stem.lower() == "bun")
        rs_cmds = [c[0][1:] for c in calls if Path(c[0][0]).stem.lower() == "cargo"]
        self.assertEqual(fe_cmds, [["run", "lint"], ["run", "typecheck"]])
        self.assertEqual(rs_cmds, [["fmt", "--all", "--", "--check"]])
        self.assertEqual(checked, ["slop", "tests", "docs", "arch"])

    def test_e2e_only_branch_runs_lint_typecheck_and_hygiene_without_vitest_ui(self):
        e2e_only = {"e2e/smoke.spec.ts": {"status": "M", "added": [], "removed": []}}
        rc, calls, checked, out = self._run_gate(["gate"], e2e_only, [])
        self.assertEqual(rc, 0, out)
        self.assertEqual(
            sorted(c[0][1:] for c in calls),
            [
                ["run", "lint"],
                ["run", "typecheck"],
                ["vitest", "run", "--project", "node-guards", "src/test/frontend-hygiene.test.ts"],
            ],
        )
        self.assertEqual(checked, ["slop", "tests", "docs", "arch", "pr-size"])
        self.assertIn("e2e", out)

    def test_gate_prints_recommended_e2e_specs_only_when_non_fast_passes(self):
        target_changes = {
            "src/app/App.tsx": {"status": "M", "added": [], "removed": []},
            "src/features/chat/timeline/tool-details.tsx": {"status": "M", "added": [], "removed": []},
        }
        rc, _, _, out = self._run_gate(["gate"], target_changes, [])
        self.assertEqual(rc, 0, out)
        self.assertIn(
            "[gate] 提醒：本次变更涉及浏览器几何/时间轴/滚动容器，推 PR 前请运行定向 E2E："
            "bun run test:e2e -- e2e/smoke.spec.ts e2e/step-timeline.spec.ts e2e/step-timeline-live.spec.ts e2e/chat-scroll.spec.ts",
            out,
        )

        # --fast 与无关路径不输出定向 E2E 提醒
        rc_fast, _, _, out_fast = self._run_gate(["gate", "--staged", "--fast"], {}, ["src/app/App.tsx"])
        self.assertEqual(rc_fast, 0, out_fast)
        self.assertNotIn("bun run test:e2e --", out_fast)

        rc_unrelated, _, _, out_unrelated = self._run_gate(
            ["gate"],
            {"scripts/sync-model-catalog.ts": {"status": "M", "added": [], "removed": []}},
            [],
        )
        self.assertEqual(rc_unrelated, 0, out_unrelated)
        self.assertNotIn("bun run test:e2e --", out_unrelated)

        # 门禁失败时不输出通过后的定向 E2E 提醒
        with mock.patch.object(core, "changes", return_value=target_changes), \
                mock.patch.object(hx.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, "", "")), \
                mock.patch.object(hx, "cmd_check", return_value=1):
            buf_fail = io.StringIO()
            with contextlib.redirect_stdout(buf_fail):
                rc_fail = hx.main(["gate"])
        self.assertEqual(rc_fail, 1)
        self.assertNotIn("bun run test:e2e --", buf_fail.getvalue())

    def test_hx_gate_runs_fast_static_checks_in_parallel_and_heavy_suites_serially(self):
        import threading

        barrier = threading.Barrier(3, timeout=2.0)
        fast_seen: set[str] = set()
        heavy_active = 0
        heavy_max_concurrency = 0
        heavy_order: list[str] = []
        lock = threading.Lock()

        def fake_run(cmd, **kwargs):
            nonlocal heavy_active, heavy_max_concurrency
            key = " ".join(cmd[1:3])
            if key in ("run lint", "run typecheck", "fmt --all"):
                with lock:
                    fast_seen.add(key)
                barrier.wait()  # 3 项静态检查必须并行进入
            else:
                heavy_key = " ".join(cmd[1:4]) if cmd[1] == "clippy" else key
                with lock:
                    heavy_active += 1
                    heavy_max_concurrency = max(heavy_max_concurrency, heavy_active)
                    heavy_order.append(heavy_key)
                try:
                    return subprocess.CompletedProcess(cmd, 0, "", "")
                finally:
                    with lock:
                        heavy_active -= 1
            return subprocess.CompletedProcess(cmd, 0, "", "")

        fe_rs = {
            "src/App.tsx": {"status": "M", "added": [], "removed": []},
            "crates/agent-core/src/lib.rs": {"status": "M", "added": [], "removed": []},
        }
        with mock.patch.object(core, "changes", return_value=fe_rs), \
                mock.patch.object(hx, "_cargo_env", return_value=({"PATH": ""}, None)), \
                mock.patch.object(hx.subprocess, "run", side_effect=fake_run), \
                mock.patch.object(hx, "cmd_check", return_value=0):
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                rc = hx.main(["gate"])
        self.assertEqual(rc, 0, buf.getvalue())
        self.assertEqual(fast_seen, {"run lint", "run typecheck", "fmt --all"})
        self.assertEqual(heavy_max_concurrency, 1)
        self.assertEqual(
            heavy_order,
            [
                "run test",
                "clippy --workspace --lib",
                "test --workspace",
                "test -p",
                "clippy -p runtime-dto",
                "run ipc:check",
            ],
        )

    def test_staged_fast_returns_nonzero_when_lint_fails(self):
        def fail_lint(cmd, **kwargs):
            code = 1 if "eslint" in cmd or "lint" in cmd else 0
            return subprocess.CompletedProcess(cmd, code, "", "lint err\n" if code else "")

        with mock.patch.object(hx, "_staged_paths", return_value=["src/app/App.tsx"]), \
                mock.patch.object(hx.subprocess, "run", side_effect=fail_lint), \
                mock.patch.object(hx, "cmd_check", return_value=0):
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                rc = hx.main(["gate", "--staged", "--fast"])
        self.assertEqual(rc, 1)
        self.assertIn("FAIL fe-lint", buf.getvalue())

    def test_gate_fails_when_sync_agents_or_cmd_check_fails(self):
        with mock.patch.object(core, "changes", return_value={"harness/policy.json": {"status": "M", "added": [], "removed": []}}), \
                mock.patch.object(hx.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, "", "")), \
                mock.patch.object(hx, "cmd_check", return_value=0), \
                mock.patch.object(hx, "cmd_sync_agents", return_value=1):
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                rc = hx.main(["gate"])
        self.assertEqual(rc, 1)
        self.assertIn("sync-agents", buf.getvalue())

        def fail_docs(ns):
            return 1 if ns.what == "docs" else 0

        for argv in (["gate"], ["gate", "--staged", "--fast"]):
            with mock.patch.object(core, "changes", return_value={"docs/a.md": {"status": "M", "added": [], "removed": []}}), \
                    mock.patch.object(hx, "_staged_paths", return_value=["docs/a.md"]), \
                    mock.patch.object(hx, "cmd_check", side_effect=fail_docs):
                buf_doc = io.StringIO()
                with contextlib.redirect_stdout(buf_doc):
                    rc_doc = hx.main(argv)
            self.assertEqual(rc_doc, 1, argv)
            self.assertIn("docs", buf_doc.getvalue())

    @staticmethod
    def _find_sh() -> str:
        found = shutil.which("sh")
        if found:
            return found
        git = shutil.which("git")
        if git:
            for rel in ("../bin/sh.exe", "../usr/bin/sh.exe", "../../bin/sh.exe", "../../usr/bin/sh.exe"):
                cand = (Path(git).resolve().parent / rel).resolve()
                if cand.is_file():
                    return str(cand)
        raise AssertionError("未找到 POSIX sh 以运行 .githooks 行为测试")

    def test_git_hooks_enforce_main_guard_and_delegate_to_hx_gate(self):
        sh = self._find_sh()
        stub_src = (
            "import json, os, pathlib, sys\n"
            "pathlib.Path('called.json').write_text(json.dumps(sys.argv[1:]), encoding='utf-8')\n"
            "sys.exit(int(os.environ.get('FAKE_HX_RC', '0')))\n"
        )
        base_env = {**os.environ, "PATH": str(Path(sys.executable).parent) + os.pathsep + os.environ.get("PATH", "")}
        base_env.pop("HX_HUMAN", None)
        base_env.pop("FAKE_HX_RC", None)

        with tempfile.TemporaryDirectory() as tmp:
            root_tmp = Path(tmp)
            cases = [
                ("pc_ok", "pre-commit", {}, None),
                ("pc_fail", "pre-commit", {"FAKE_HX_RC": "1"}, None),
                ("pp_main", "pre-push", {}, "0000000 1111111 refs/heads/main 0000000\n"),
                ("pp_master", "pre-push", {}, "0000000 1111111 refs/heads/master 0000000\n"),
                ("pp_human", "pre-push", {"HX_HUMAN": "1"}, "0000000 1111111 refs/heads/main 0000000\n"),
                ("pp_feat", "pre-push", {}, "0000000 1111111 refs/heads/task/T-001 0000000\n"),
            ]

            def run_case(item: tuple[str, str, dict[str, str], str | None]):
                tag, hook_name, env_extra, stdin = item
                work = root_tmp / tag
                stub = work / "harness" / "bin" / "hx.py"
                stub.parent.mkdir(parents=True)
                stub.write_text(stub_src, encoding="utf-8")
                res = subprocess.run(
                    [sh, str(ROOT / ".githooks" / hook_name)],
                    cwd=work, env={**base_env, **env_extra}, input=stdin,
                    capture_output=True, text=True, encoding="utf-8",
                )
                return tag, res, work / "called.json"

            with ThreadPoolExecutor(max_workers=6) as pool:
                results = {tag: (res, called) for tag, res, called in pool.map(run_case, cases)}

            # 1) pre-commit 必须委托到 hx gate --staged --fast 并透传非 0 退出码
            r_pc, called_pc = results["pc_ok"]
            self.assertEqual(r_pc.returncode, 0, r_pc.stdout + r_pc.stderr)
            self.assertEqual(json.loads(called_pc.read_text(encoding="utf-8")), ["gate", "--staged", "--fast"])
            r_pc_fail, _ = results["pc_fail"]
            self.assertEqual(r_pc_fail.returncode, 1)

            # 2) pre-push 禁止直推 main/master（未设 HX_HUMAN=1 时直接拒，不调用 hx gate）
            for tag in ("pp_main", "pp_master"):
                r_blk, called_blk = results[tag]
                self.assertNotEqual(r_blk.returncode, 0, tag)
                self.assertFalse(called_blk.exists(), tag)

            # 3) pre-push 仅做禁推 main 守卫：HX_HUMAN=1 推 main 或普通分支推送直接放行，不再重复跑完整 hx gate
            for tag in ("pp_human", "pp_feat"):
                r_ok, called_ok = results[tag]
                self.assertEqual(r_ok.returncode, 0, r_ok.stdout + r_ok.stderr)
                self.assertFalse(called_ok.exists(), f"{tag} 不应再在 pre-push 重复调用 hx gate")

    def test_child_tools_do_not_inherit_git_hook_location_env(self):
        hook_env = {"GIT_DIR": "/outer/.git", "GIT_INDEX_FILE": "/outer/.git/index", "GIT_WORK_TREE": "/outer"}
        changed = {"harness/policy.json": {"status": "M", "added": [], "removed": []},
                   "src/App.tsx": {"status": "M", "added": [], "removed": []},
                   "crates/agent-core/src/lib.rs": {"status": "M", "added": [], "removed": []}}
        with mock.patch.dict(hx.os.environ, hook_env):
            rc, calls, _, out = self._run_gate(["gate"], changed, [])
        self.assertEqual(rc, 0, out)
        self.assertTrue(any("unittest" in " ".join(c) for c, _ in calls), calls)
        self.assertTrue(any(c[1:] == ["run", "test:harness"] for c, _ in calls), calls)
        self.assertTrue(any("cargo" in c[0] for c, _ in calls), calls)
        for cmd, env in calls:
            self.assertTrue(env, cmd)
            for key in hook_env:
                self.assertNotIn(key, env, cmd)

    def test_staged_paths_reads_index_of_real_repo(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo, _ = clone_initial_git_repo(Path(tmp))
            (repo / "crates").mkdir()
            (repo / "crates" / "a.rs").write_text("fn a() {}\n", encoding="utf-8")
            (repo / "src.ts").write_text("x\n", encoding="utf-8")  # 未暂存，不应计入
            subprocess.run(["git", "add", "crates/a.rs"], cwd=repo, check=True, capture_output=True)
            with mock.patch.object(core, "ROOT", repo):
                self.assertEqual(hx._staged_paths(), ["crates/a.rs"])
            # 跨目录重命名时必须同时报出旧路径与新路径，防止跳过旧路径所属域
            subprocess.run(["git", "commit", "-m", "feat(core): 新增示例"], cwd=repo, check=True, capture_output=True)
            (repo / "docs").mkdir()
            subprocess.run(["git", "mv", "crates/a.rs", "docs/a.md"], cwd=repo, check=True, capture_output=True)
            with mock.patch.object(core, "ROOT", repo):
                self.assertEqual(sorted(hx._staged_paths()), ["crates/a.rs", "docs/a.md"])

    def test_cargo_workspace_uses_crates_wildcard_for_parallel_worktrees(self):
        text = read("Cargo.toml")
        self.assertIn('"crates/*"', text)
        self.assertIn('"src-tauri"', text)

    def test_hx_gate_dispatches_scoped_checks(self):
        calls: list[list[str]] = []

        def fake_run(cmd, **kwargs):
            calls.append(list(cmd))
            return subprocess.CompletedProcess(cmd, 0, "", "")

        with mock.patch.object(core, "changes", return_value={"harness/policy.json": {"status": "M", "added": [], "removed": []}}), \
                mock.patch.object(hx.subprocess, "run", side_effect=fake_run), \
                mock.patch.object(hx, "cmd_check", return_value=0) as m_chk, \
                mock.patch.object(hx, "cmd_sync_agents", return_value=0) as m_sync:
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                rc = hx.main(["gate"])
        self.assertEqual(rc, 0, buf.getvalue())
        self.assertTrue(any("unittest" in " ".join(c) for c in calls), calls)
        self.assertEqual([c[1:] for c in calls if Path(c[0]).stem.lower() == "bun"], [["run", "test:harness"]])
        self.assertFalse(any(Path(c[0]).stem.lower() == "cargo" for c in calls), calls)
        m_sync.assert_called_once_with(True)
        checked = [call.args[0].what for call in m_chk.call_args_list]
        self.assertEqual(checked, ["slop", "tests", "docs", "arch", "pr-size"])

    def test_hx_gate_dispatches_frontend_rust_cargo_env_base_and_failure_exit(self):
        recorded: list[tuple[list[str], dict | None]] = []
        seen_hx_bases: list[str | None] = []
        alt_env = {"CARGO_TARGET_DIR": "/tmp/zach-agent-alt-target"}

        def fake_run(cmd, **kwargs):
            recorded.append((list(cmd), kwargs.get("env")))
            return subprocess.CompletedProcess(cmd, 0, "", "")

        def fake_check(ns):
            seen_hx_bases.append(hx.os.environ.get("HX_BASE"))
            return 0

        fe_rs = {
            "src/App.tsx": {"status": "M", "added": [], "removed": []},
            "crates/agent-core/src/lib.rs": {"status": "M", "added": [], "removed": []},
        }
        with mock.patch.object(core, "changes", return_value=fe_rs), \
                mock.patch.object(hx, "_cargo_env", return_value=(alt_env, Path("/tmp/zach-agent-alt-target"))), \
                mock.patch.object(hx.subprocess, "run", side_effect=fake_run), \
                mock.patch.object(hx, "cmd_check", side_effect=fake_check), \
                mock.patch.dict(hx.os.environ, {}, clear=False):
            hx.os.environ.pop("HX_BASE", None)
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                rc = hx.main(["gate", "--base", "HEAD~1"])
            self.assertIsNone(hx.os.environ.get("HX_BASE"))

        self.assertEqual(rc, 0, buf.getvalue())
        self.assertEqual(seen_hx_bases, ["HEAD~1", "HEAD~1", "HEAD~1", "HEAD~1", "HEAD~1"])
        fe_cmds = [c for c, _ in recorded if Path(c[0]).stem.lower() == "bun"]
        rs_entries = [(c, e) for c, e in recorded if Path(c[0]).stem.lower() == "cargo"]
        self.assertEqual(
            sorted(c[1:] for c in fe_cmds),
            [["run", "ipc:check"], ["run", "lint"], ["run", "test"], ["run", "typecheck"]],
        )
        self.assertEqual(len(rs_entries), 5)
        for _, env in rs_entries:
            self.assertEqual(env, alt_env)

        # 任一子检查失败时必须返回退出码 1
        def fail_on_clippy(cmd, **kwargs):
            code = 101 if "clippy" in cmd else 0
            return subprocess.CompletedProcess(cmd, code, "", "clippy err\n")

        with mock.patch.object(core, "changes", return_value={"crates/agent-core/src/lib.rs": {"status": "M", "added": [], "removed": []}}), \
                mock.patch.object(hx, "_cargo_env", return_value=(alt_env, None)), \
                mock.patch.object(hx.subprocess, "run", side_effect=fail_on_clippy), \
                mock.patch.object(hx, "cmd_check", return_value=0):
            buf_fail = io.StringIO()
            with contextlib.redirect_stdout(buf_fail):
                rc_fail = hx.main(["gate"])
        self.assertEqual(rc_fail, 1)
        self.assertIn("FAIL rs-clippy", buf_fail.getvalue())

    def test_cargo_env_isolates_alt_target_per_worktree_and_wires_sccache(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo_a = Path(tmp) / "wt-a"
            repo_b = Path(tmp) / "wt-b"
            for repo in (repo_a, repo_b):
                exe = repo / "target" / "debug" / "zach-agent.exe"
                exe.parent.mkdir(parents=True)
                exe.write_bytes(b"bin")
            leaked = {"GIT_DIR": "/outer/.git", "GIT_INDEX_FILE": "/outer/.git/index"}
            with mock.patch.object(core, "ROOT", repo_a), \
                    mock.patch.dict(hx.os.environ, leaked, clear=True), \
                    mock.patch.object(hx.shutil, "which", return_value=None), \
                    mock.patch.object(Path, "open", side_effect=PermissionError("locked")):
                env_a, alt_a = hx._cargo_env(is_windows=True)
                env_a2, alt_a2 = hx._cargo_env(is_windows=True)
                env_posix, alt_posix = hx._cargo_env(is_windows=False)
            with mock.patch.object(core, "ROOT", repo_b), \
                    mock.patch.dict(hx.os.environ, {}, clear=True), \
                    mock.patch.object(hx.shutil, "which", return_value="/usr/bin/sccache"), \
                    mock.patch.object(Path, "open", side_effect=PermissionError("locked")):
                env_b, alt_b = hx._cargo_env(is_windows=True)
            self.assertIsNotNone(alt_a)
            self.assertIsNotNone(alt_b)
            self.assertEqual(alt_a, alt_a2)
            self.assertNotEqual(alt_a, alt_b, "不同 worktree 必须分配独立回退 target 防 .cargo-lock 踩踏")
            self.assertRegex(alt_a.name, r"^zach-agent-alt-target-[0-9a-f]{8}$")
            self.assertEqual(env_a["CARGO_TARGET_DIR"], str(alt_a))
            self.assertNotIn("RUSTC_WRAPPER", env_a)
            self.assertEqual(env_b["RUSTC_WRAPPER"], "/usr/bin/sccache")
            self.assertIsNone(alt_posix)
            self.assertNotIn("CARGO_TARGET_DIR", env_posix)
            for key in leaked:
                self.assertNotIn(key, env_a)
                self.assertNotIn(key, env_posix)

            # 已有显式 CARGO_TARGET_DIR 与 RUSTC_WRAPPER（含空串禁用）时不覆盖
            with mock.patch.object(core, "ROOT", repo_a), \
                    mock.patch.object(hx.shutil, "which", return_value="/usr/bin/sccache"), \
                    mock.patch.dict(hx.os.environ, {"CARGO_TARGET_DIR": "/custom/target", "RUSTC_WRAPPER": ""}, clear=True):
                env2, alt2 = hx._cargo_env(is_windows=True)
            self.assertIsNone(alt2)
            self.assertEqual(env2["CARGO_TARGET_DIR"], "/custom/target")
            self.assertEqual(env2["RUSTC_WRAPPER"], "")

    def test_heavy_gate_lock_serializes_across_processes_and_supports_no_wait(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo, _ = clone_initial_git_repo(Path(tmp))
            cdir = repo / ".git"
            lock_file = cdir / "hx-heavy.lock"
            fe_change = {"src/App.tsx": {"status": "M", "added": [], "removed": []}}

            # 1) 另一个进程持有重算锁时，--no-wait 必须立刻返回 75 并打印持有者，而 --fast 不受阻
            holder_code = (
                "import sys, time\n"
                "from pathlib import Path\n"
                f"sys.path.insert(0, {str(ROOT / 'harness' / 'bin')!r})\n"
                "from lib import core\n"
                "with core.file_lock(Path(sys.argv[1]), 'task/T-166 pid=999 root=wt-166'):\n"
                "    print('READY', flush=True)\n"
                "    sys.stdin.readline()\n"
            )
            with subprocess.Popen(
                [sys.executable, "-c", holder_code, str(lock_file)],
                stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                text=True, encoding="utf-8",
            ) as proc:
                try:
                    assert proc.stdout is not None and proc.stdin is not None
                    self.assertEqual(proc.stdout.readline().strip(), "READY")
                    with mock.patch.object(core, "ROOT", repo), \
                            mock.patch.object(core, "changes", return_value=fe_change), \
                            mock.patch.object(hx, "_staged_paths", return_value=["src/App.tsx"]), \
                            mock.patch.object(hx.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, "", "")), \
                            mock.patch.object(hx, "cmd_check", return_value=0):
                        buf_nw = io.StringIO()
                        with contextlib.redirect_stdout(buf_nw):
                            rc_nw = hx.main(["gate", "--no-wait"])
                        self.assertEqual(rc_nw, 75, buf_nw.getvalue())
                        self.assertIn("task/T-166 pid=999 root=wt-166", buf_nw.getvalue())

                        # --fast 仅跑静态检查，不等待重算锁
                        buf_fast = io.StringIO()
                        with contextlib.redirect_stdout(buf_fast):
                            rc_fast = hx.main(["gate", "--staged", "--fast"])
                        self.assertEqual(rc_fast, 0, buf_fast.getvalue())

                    # 2) 默认阻塞等待模式：后台释放后排队方收到 on_wait 通知并成功拿到锁
                    waited: list[str] = []

                    def release_later() -> None:
                        import time

                        time.sleep(0.08)
                        assert proc.stdin is not None
                        proc.stdin.write("\n")
                        proc.stdin.flush()

                    import threading

                    t = threading.Thread(target=release_later)
                    t.start()
                    with core.file_lock(lock_file, "short-owner", poll_interval=0.02, on_wait=waited.append):
                        pass
                    t.join(timeout=5)
                    proc.wait(timeout=10)
                    self.assertEqual(waited, ["task/T-166 pid=999 root=wt-166"])
                finally:
                    if proc.poll() is None:
                        proc.kill()
                        proc.wait(timeout=5)

            # 释放锁后文件内容被干净截断为新 owner，不残留旧尾部脏字节
            self.assertEqual(lock_file.read_bytes(), b" short-owner\n")

            # 3) 同进程树重入同一锁路径不死锁（如 hx gate 派生 harness-test 调用 hx gate），不同仓库仍互斥并恢复原值
            prev_env = os.environ.get(hx._HEAVY_LOCK_ENV)
            with mock.patch.object(core, "ROOT", repo):
                with hx._heavy_gate_lock():
                    self.assertEqual(
                        os.environ.get(hx._HEAVY_LOCK_ENV),
                        os.path.normcase(str(lock_file.resolve())),
                    )
                    with hx._heavy_gate_lock(no_wait=True):
                        pass
            self.assertEqual(os.environ.get(hx._HEAVY_LOCK_ENV), prev_env)

    def test_setup_prep_worktree_node_modules_links_matching_lock_and_skips_mismatch(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            repo, _ = clone_initial_git_repo(base / "main")
            shutil.copyfile(ROOT / ".gitignore", repo / ".gitignore")
            (repo / "bun.lock").write_text("lock-v1\n", encoding="utf-8")
            (repo / "node_modules" / "demo-pkg").mkdir(parents=True)
            (repo / "node_modules" / "demo-pkg" / "index.js").write_text("module.exports = 1;\n", encoding="utf-8")
            subprocess.run(["git", "add", ".gitignore", "bun.lock"], cwd=repo, check=True, capture_output=True)
            subprocess.run(["git", "commit", "-m", "chore: 添加 .gitignore 与 bun.lock"], cwd=repo, check=True, capture_output=True)

            # 1) 主检出执行不做任何修改
            with mock.patch.object(core, "ROOT", repo):
                buf_main = io.StringIO()
                with contextlib.redirect_stdout(buf_main):
                    hx._prep_worktree_node_modules()
            self.assertEqual(buf_main.getvalue(), "")

            # 2) linked worktree 锁文件一致：自动联接主检出 node_modules，且 .gitignore 必须忽略联接/符号链接
            wt_ok = base / "wt-ok"
            subprocess.run(["git", "worktree", "add", "-b", "task/T-201", str(wt_ok)], cwd=repo, check=True, capture_output=True)
            wt_nm = wt_ok / "node_modules"
            try:
                with mock.patch.object(core, "ROOT", wt_ok):
                    buf_ok = io.StringIO()
                    with contextlib.redirect_stdout(buf_ok):
                        hx._prep_worktree_node_modules()
                    st = subprocess.run(
                        ["git", "status", "--porcelain"], cwd=wt_ok, check=True, capture_output=True, text=True,
                    )
                    self.assertEqual(st.stdout.strip(), "", f"node_modules 联接不应污染 git status：{st.stdout!r}")
                    self.assertNotIn("node_modules", core.changes("HEAD"))
                self.assertIn("已联接主检出 node_modules", buf_ok.getvalue())
                self.assertTrue((wt_nm / "demo-pkg" / "index.js").is_file())
            finally:
                if wt_nm.is_symlink():
                    wt_nm.unlink()
                elif os.path.lexists(wt_nm):
                    os.rmdir(wt_nm)

            # 3) linked worktree 锁文件不一致：跳过联接并提示运行 bun install
            wt_diff = base / "wt-diff"
            subprocess.run(["git", "worktree", "add", "-b", "task/T-202", str(wt_diff)], cwd=repo, check=True, capture_output=True)
            (wt_diff / "bun.lock").write_text("lock-v2-changed\n", encoding="utf-8")
            with mock.patch.object(core, "ROOT", wt_diff):
                buf_diff = io.StringIO()
                with contextlib.redirect_stdout(buf_diff):
                    hx._prep_worktree_node_modules()
            self.assertIn("bun.lock 与主检出不一致", buf_diff.getvalue())
            self.assertFalse((wt_diff / "node_modules").exists())

    def test_hx_has_no_state_machine_commands(self):
        for cmd in ("task", "log", "review", "loop", "verify", "boot", "archive", "stats", "ci-gate", "sync-specs", "worktree"):
            with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
                hx.main([cmd])

    def test_rust_deps_guard_passes_real_workspace_and_catches_edge_cases(self):
        from lib import rust_deps

        self.assertEqual(rust_deps.check_rust_deps(ROOT), [])

        # 1) 跨 crate features=["ts-export"] 与 default="runtime-dto/ts-export" 特性传播必须拦截默认 ts-rs 泄漏
        for extra_dep_line, extra_feat_line in (
            ('runtime-dto = { path = "../runtime-dto", features = ["ts-export"] }', ""),
            ('runtime-dto = { path = "../runtime-dto" }', '[features]\ndefault = ["runtime-dto/ts-export"]'),
        ):
            with tempfile.TemporaryDirectory() as tmp:
                repo = Path(tmp)
                (repo / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/*"]\n', encoding="utf-8")
                dto = repo / "crates" / "runtime-dto"
                (dto / "src").mkdir(parents=True)
                (dto / "src" / "lib.rs").write_text("#![forbid(unsafe_code)]\n", encoding="utf-8")
                (dto / "Cargo.toml").write_text(
                    '[package]\nname = "runtime-dto"\nversion = "0.1.0"\n'
                    '[lints]\nworkspace = true\n'
                    '[features]\nts-export = ["dep:ts-rs"]\n'
                    '[dependencies]\nts-rs = { version = "12", optional = true }\n',
                    encoding="utf-8",
                )
                rt = repo / "crates" / "agent-runtime"
                rt.mkdir(parents=True)
                (rt / "Cargo.toml").write_text(
                    f'[package]\nname = "agent-runtime"\nversion = "0.1.0"\n'
                    f'[lints]\nworkspace = true\n{extra_feat_line}\n'
                    f'[dependencies]\n{extra_dep_line}\n',
                    encoding="utf-8",
                )
                errs = rust_deps.check_rust_deps(repo)
                self.assertTrue(any("agent-runtime" in e and "ts-rs" in e for e in errs), (extra_dep_line, errs))

        # 2) 弱可选依赖 dep?/subfeat 不得误判为默认激活；[workspace.dependencies] 别名继承、target 覆盖 optional、ban-* 前缀、provider-common 与 #![forbid(unsafe_code)] 须精确拦截
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            (repo / "Cargo.toml").write_text(
                '[workspace]\nmembers = ["crates/*", "src-tauri"]\n'
                '[workspace.dependencies]\n'
                'my_db = { package = "rusqlite", version = "0.31" }\n',
                encoding="utf-8",
            )
            dto = repo / "crates" / "runtime-dto"
            (dto / "src").mkdir(parents=True)
            (dto / "src" / "lib.rs").write_text("// missing forbid unsafe\n", encoding="utf-8")
            (dto / "Cargo.toml").write_text(
                '[package]\nname = "runtime-dto"\nversion = "0.1.0"\n'
                '[lints]\nworkspace = true\n'
                '[features]\ndefault = ["ts-rs?/serde-compat"]\nts-export = ["dep:ts-rs"]\n'
                '[dependencies]\nts-rs = { version = "12", optional = true }\n',
                encoding="utf-8",
            )
            bad_fs = repo / "crates" / "tool-fs"
            (bad_fs / "src").mkdir(parents=True)
            (bad_fs / "src" / "lib.rs").write_text("// missing forbid unsafe\n", encoding="utf-8")
            (bad_fs / "Cargo.toml").write_text(
                '[package]\nname = "tool-fs"\nversion = "0.1.0"\n'
                '[dependencies]\napproval-policy = { path = "../approval-policy" }\n',
                encoding="utf-8",
            )
            bad_sec = repo / "crates" / "security-redact"
            bad_sec.mkdir(parents=True)
            (bad_sec / "Cargo.toml").write_text(
                '[package]\nname = "security-redact"\nversion = "0.1.0"\n'
                '[lints]\nworkspace = true\n'
                '[dependencies]\nmy_db = { workspace = true }\nsqlx-sqlite = "0.8"\n',
                encoding="utf-8",
            )
            bad_prov = repo / "crates" / "provider-anthropic"
            bad_prov.mkdir(parents=True)
            (bad_prov / "Cargo.toml").write_text(
                '[package]\nname = "provider-anthropic"\nversion = "0.1.0"\n'
                '[lints]\nworkspace = true\n',
                encoding="utf-8",
            )
            tauri = repo / "src-tauri"
            tauri.mkdir(parents=True)
            (tauri / "Cargo.toml").write_text(
                '[package]\nname = "zach-agent"\nversion = "0.1.0"\n'
                '[lints]\nworkspace = true\n'
                '[dependencies]\n'
                'tauri-plugin-wdio-webdriver = { version = "0.1", optional = true }\n'
                'reqwest = { version = "0.12", optional = true }\n'
                'serde_json = { version = "1", optional = true }\n'
                '[target.\'cfg(windows)\'.dependencies]\n'
                'reqwest = "0.12"\n',
                encoding="utf-8",
            )
            errs = rust_deps.check_rust_deps(repo)
            self.assertFalse(any("runtime-dto" in e and "ts-rs" in e for e in errs), f"弱依赖不应误判激活 ts-rs：{errs}")
            self.assertTrue(any("runtime-dto/src/lib.rs" in e and "forbid(unsafe_code)" in e for e in errs), errs)
            self.assertTrue(any("tool-fs/src/lib.rs" in e and "forbid(unsafe_code)" in e for e in errs), errs)
            self.assertTrue(any("tool-fs" in e and "workspace = true" in e for e in errs), errs)
            self.assertTrue(any("tool-fs" in e and "approval-policy" in e for e in errs), errs)
            self.assertTrue(any("security-redact" in e and "rusqlite" in e for e in errs), errs)
            self.assertTrue(any("provider-anthropic" in e and "provider-common" in e for e in errs), errs)
            self.assertTrue(any("src-tauri/Cargo.toml" in e and "reqwest" in e for e in errs), errs)

        # 3) Cargo.lock 外部传递依赖与 ban-* 前缀匹配（如 mid-crate -> tauri-plugin-opener）
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            (repo / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/*"]\n', encoding="utf-8")
            cm = repo / "crates" / "context-manager"
            cm.mkdir(parents=True)
            (cm / "Cargo.toml").write_text(
                '[package]\nname = "context-manager"\nversion = "0.1.0"\n'
                '[lints]\nworkspace = true\n'
                '[dependencies]\nhelper-ext = "0.1"\n',
                encoding="utf-8",
            )
            (repo / "Cargo.lock").write_text(
                '[[package]]\nname = "helper-ext"\nversion = "0.1.0"\ndependencies = ["tauri-plugin-opener"]\n',
                encoding="utf-8",
            )
            errs = rust_deps.check_rust_deps(repo)
            self.assertTrue(any("context-manager" in e and "tauri-plugin-opener" in e for e in errs), errs)

        # 4) prompt-kit 隔离与禁止反向引用守卫（T-151）
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            (repo / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/*"]\n', encoding="utf-8")
            pk = repo / "crates" / "prompt-kit"
            (pk / "src").mkdir(parents=True)
            (pk / "src" / "lib.rs").write_text("// missing forbid unsafe\n", encoding="utf-8")
            (pk / "Cargo.toml").write_text(
                '[package]\nname = "prompt-kit"\nversion = "0.1.0"\n'
                '[lints]\nworkspace = true\n'
                '[dependencies]\ntokio = "1"\nruntime-dto = { path = "../runtime-dto" }\n',
                encoding="utf-8",
            )
            cm = repo / "crates" / "context-manager"
            cm.mkdir(parents=True)
            (cm / "Cargo.toml").write_text(
                '[package]\nname = "context-manager"\nversion = "0.1.0"\n'
                '[lints]\nworkspace = true\n'
                '[dependencies]\nprompt-kit = { path = "../prompt-kit" }\n',
                encoding="utf-8",
            )
            errs = rust_deps.check_rust_deps(repo)
            self.assertTrue(any("prompt-kit/src/lib.rs" in e and "forbid(unsafe_code)" in e for e in errs), errs)
            self.assertTrue(any("prompt-kit" in e and "tokio" in e for e in errs), errs)
            self.assertTrue(any("prompt-kit" in e and "runtime-dto" in e for e in errs), errs)
            self.assertTrue(any("context-manager" in e and "prompt-kit" in e for e in errs), errs)


if __name__ == "__main__":
    unittest.main()
