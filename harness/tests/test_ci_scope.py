"""CI 变更范围判定自测：守住“白名单跳过、未知一律全量”的保守策略。"""
from __future__ import annotations

import ast
import io
import contextlib
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(ROOT / "harness" / "bin"))

import ci_scope  # noqa: E402
import hx  # noqa: E402
from git_env import IsolatedGitTestCase, clone_empty_git_repo, clone_initial_git_repo  # noqa: E402


FULL = {"frontend": True, "e2e": True, "rust": True, "harness": True, "ipc-contract": True}


def scope_dict(
    *,
    frontend: bool = False,
    e2e: bool = False,
    rust: bool = False,
    harness: bool = False,
    ipc_contract: bool = False,
) -> dict[str, bool]:
    return {
        "frontend": frontend,
        "e2e": e2e,
        "rust": rust,
        "harness": harness,
        "ipc-contract": ipc_contract,
    }


class ClassifyPathsTest(unittest.TestCase):
    def test_docs_only_skips_heavy_domains(self):
        for paths in (
            ["docs/specs/T-008-ir-and-spi.md"],
            ["docs/architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md", "README.md"],
            ["CHANGELOG.md", "LICENSE", ".editorconfig", "docs/runbooks/README.md"],
            ["docs\\exec-plans\\tech-debt.md"],
        ):
            self.assertEqual(
                ci_scope.classify_paths(paths),
                scope_dict(),
                paths,
            )

    def test_frontend_paths_enable_frontend_and_e2e_only_when_runtime_affected(self):
        for path in (
            "src/app/App.tsx",
            "src/styles/scrollbar.css",
            "src/styles/terminal.css",
            "src/styles/syntax.css",
            "src/types/ui-chat.ts",
            "e2e/tauri-mock.ts",
            "e2e/screenshot.ts",
            "e2e/screenshot.test.ts",
            "public/logo.svg",
            "index.html",
            "bunfig.toml",
            "tsconfig.json",
            "eslint.config.js",
        ):
            self.assertEqual(
                ci_scope.classify_paths([path]),
                scope_dict(frontend=True, e2e=True),
                path,
            )
        # 前端单测、vitest 配置与 design-tokens.test.ts 直读的设计文档不影响 Playwright E2E
        for path in (
            "src/app/App.test.tsx",
            "src/features/chat/trace-steps.test.ts",
            "src/test/setup.ts",
            "vitest.config.ts",
            "vitest.tauri-e2e.config.ts",
            "tsconfig.tauri-e2e.json",
            "e2e-tauri/smoke.tauri.test.ts",
            "e2e-tauri/app-harness.ts",
            "docs/design/tokens.md",
            "docs/design/anti-patterns.md",
            "docs/design/README.md",
        ):
            self.assertEqual(
                ci_scope.classify_paths([path]),
                scope_dict(frontend=True),
                path,
            )

    def test_scripts_paths_enable_only_frontend_without_e2e_rust_or_harness(self):
        for path in (
            "scripts/sync-model-catalog.ts",
            "scripts/model-catalog-schema.ts",
            "scripts/sync-model-catalog.test.ts",
            "scripts/sync-ipc-types.test.ts",
            "scripts/model-catalog-overrides.json",
            "scripts/nested/helper.mts",
            "scripts/check.mjs",
        ):
            self.assertEqual(
                ci_scope.classify_paths([path]),
                scope_dict(frontend=True),
                path,
            )
        # 负向：实际生成进 Rust crate 的内嵌目录 JSON 变更必须触发 rust=True
        self.assertEqual(
            ci_scope.classify_paths(["crates/runtime-config/data/model-catalog.generated.json"]),
            scope_dict(rust=True),
        )
        self.assertEqual(
            ci_scope.classify_paths([
                "scripts/sync-model-catalog.ts",
                "crates/runtime-config/data/model-catalog.generated.json",
            ]),
            scope_dict(frontend=True, rust=True),
        )
        # 负向：未纳管后缀（如 scripts/release.py）仍保守回退全量
        self.assertEqual(ci_scope.classify_paths(["scripts/release.py"]), FULL)

    def test_e2e_spec_and_playwright_config_skip_vitest_unit_suite(self):
        for path in ("e2e/smoke.spec.ts", "e2e/layout-invariants.ts", "playwright.config.ts", "tsconfig.e2e.json"):
            self.assertEqual(
                ci_scope.classify_paths([path]),
                scope_dict(e2e=True),
                path,
            )

    def test_rust_paths_enable_only_rust(self):
        for path in (
            "crates/storage-sqlite/src/lib.rs",
            "crates/agent-core/Cargo.toml",
            "crates/agent-core/tests/integration.rs",
            "src-tauri/src/commands.rs",
            "src-tauri/Cargo.toml",
            "rustfmt.toml",
            "rust-toolchain.toml",
            ".cargo/other.toml",
        ):
            self.assertEqual(
                ci_scope.classify_paths([path]),
                scope_dict(rust=True),
                path,
            )

    def test_rust_dto_paths_trigger_both_rust_and_frontend_unit_without_e2e(self):
        for path in (
            "crates/runtime-dto/src/common.rs",
            "crates/runtime-dto/src/session.rs",
            "crates/agent-core/src/lib.rs",
            "crates/agent-core/src/types.rs",
        ):
            self.assertEqual(
                ci_scope.classify_paths([path]),
                scope_dict(frontend=True, rust=True, ipc_contract=True),
                path,
            )
        for path in (
            "crates/runtime-config/src/provider_presets.rs",
            "crates/runtime-config/src/model_catalog.rs",
        ):
            self.assertEqual(
                ci_scope.classify_paths([path]),
                scope_dict(frontend=True, rust=True),
                path,
            )

    def test_ipc_contract_paths_trigger_ipc_contract_gate(self):
        """ADR-0029 第 3 节：锁定全部契约相关路径均必触发 ipc-contract。"""
        expected = {
            "Cargo.toml": scope_dict(rust=True, harness=True, ipc_contract=True),
            "Cargo.lock": scope_dict(rust=True, ipc_contract=True),
            ".cargo/config.toml": scope_dict(rust=True, ipc_contract=True),
            "crates/runtime-dto/Cargo.toml": scope_dict(rust=True, ipc_contract=True),
            "crates/runtime-dto/src/ts_export.rs": scope_dict(frontend=True, rust=True, ipc_contract=True),
            "crates/runtime-dto/tests/dto_contract.rs": scope_dict(rust=True, ipc_contract=True),
            "crates/agent-core/src/ir/approval.rs": scope_dict(frontend=True, rust=True, ipc_contract=True),
            "src/types/ipc-chat.ts": scope_dict(frontend=True, e2e=True, ipc_contract=True),
            "src/types/ipc-chat.generated.ts": scope_dict(frontend=True, e2e=True, ipc_contract=True),
            "scripts/sync-ipc-types.ts": scope_dict(frontend=True, ipc_contract=True),
            "package.json": scope_dict(frontend=True, e2e=True, harness=True, ipc_contract=True),
        }
        for path, want in expected.items():
            self.assertEqual(ci_scope.classify_paths([path]), want, path)

    def test_root_cargo_toml_and_clippy_toml_enable_both_rust_and_harness(self):
        self.assertEqual(
            ci_scope.classify_paths(["Cargo.toml"]),
            scope_dict(rust=True, harness=True, ipc_contract=True),
        )
        self.assertEqual(
            ci_scope.classify_paths(["clippy.toml"]),
            scope_dict(rust=True, harness=True),
        )

    def test_tauri_conf_and_shared_fixtures_enable_frontend_e2e_and_rust(self):
        # src/styles.css 承载亮/暗 --surface-sidebar，被 src-tauri/tests/config_contract.rs 直接读取校验
        for path in ("src-tauri/tauri.conf.json", "src/styles.css", "src/test/fixtures/session-ipc-golden.json"):
            self.assertEqual(
                ci_scope.classify_paths([path]),
                scope_dict(frontend=True, e2e=True, rust=True),
                path,
            )

    def test_harness_paths_enable_only_harness(self):
        for path in (
            "harness/bin/hx.py",
            "harness/agents/reviewer.md",
            "harness/tests/test_checks.py",
            ".githooks/pre-commit",
            ".githooks/pre-push",
            ".claude/settings.json",
            ".agents/hooks.json",
            ".pi/agents/reviewer.md",
            ".github/CODEOWNERS",
            "AGENTS.md",
            "CLAUDE.md",
            ".gitignore",
        ):
            self.assertEqual(
                ci_scope.classify_paths([path]),
                scope_dict(harness=True),
                path,
            )

    def test_ci_workflow_and_scope_script_force_full(self):
        for path in (".github/workflows/ci.yml", "harness/bin/ci_scope.py"):
            self.assertEqual(ci_scope.classify_paths([path]), FULL, path)

    def test_unknown_or_empty_paths_fall_back_to_full(self):
        for paths in ([], ["Dockerfile"], ["scripts/release.py"], ["docs/a.md", "unknown.toml"]):
            self.assertEqual(ci_scope.classify_paths(paths), FULL, paths)

    def test_mixed_domains_combine_flags(self):
        self.assertEqual(
            ci_scope.classify_paths(["src/app/App.tsx", "crates/agent-core/src/lib.rs", "docs/a.md"]),
            scope_dict(frontend=True, e2e=True, rust=True, ipc_contract=True),
        )

    def test_harness_eslint_and_pi_extensions_enable_both_frontend_and_harness(self):
        for path in (
            "harness/eslint/design-guard.js",
            "harness/arch-baseline.json",
            ".pi/extensions/hx/index.ts",
            ".pi/extensions/hx/index.test.ts",
            "tsconfig.node.json",
        ):
            self.assertEqual(
                ci_scope.classify_paths([path]),
                scope_dict(frontend=True, harness=True),
                path,
            )
        # vite.config.ts、bun.lock 与三域共享条件测试 AST 守卫同时触发 frontend、e2e 与 harness（package.json 另触发 ipc-contract）
        for path in ("vite.config.ts", "bun.lock", "src/test/conditional-test-guard.ts"):
            self.assertEqual(
                ci_scope.classify_paths([path]),
                scope_dict(frontend=True, e2e=True, harness=True),
                path,
            )
        self.assertEqual(
            ci_scope.classify_paths(["package.json"]),
            scope_dict(frontend=True, e2e=True, harness=True, ipc_contract=True),
        )

    def test_vitest_guard_scanned_test_dirs_trigger_their_owning_domain(self):
        """结构守卫：各 Vitest 守卫项目扫描的仓库测试目录变更时，必须触发其所属域执行 AST 条件注册守卫。"""
        self.assertTrue(ci_scope.classify_paths(["src/app/App.test.tsx"])["frontend"])
        self.assertTrue(ci_scope.classify_paths(["src/features/chat/cache-stats.test.ts"])["frontend"])
        self.assertTrue(ci_scope.classify_paths(["scripts/sync-model-catalog.test.ts"])["frontend"])
        self.assertTrue(ci_scope.classify_paths(["e2e/smoke.spec.ts"])["e2e"])
        self.assertTrue(ci_scope.classify_paths([".pi/extensions/hx/index.test.ts"])["harness"])
        # 三域共享守卫本体变更必须同时触发三域
        shared = ci_scope.classify_paths(["src/test/conditional-test-guard.ts"])
        self.assertTrue(shared["frontend"] and shared["e2e"] and shared["harness"], shared)

    def test_all_repo_files_read_by_harness_tests_trigger_harness_scope(self):
        """结构守卫：凡被 harness/tests 直接读取断言的仓库静态文件，变更时必须触发 harness=True。"""
        checked_paths: set[str] = set()

        def extract_root_rel(node: ast.AST) -> str | None:
            parts: list[str] = []
            cur = node
            while isinstance(cur, ast.BinOp) and isinstance(cur.op, ast.Div):
                if not (isinstance(cur.right, ast.Constant) and isinstance(cur.right.value, str)):
                    return None
                parts.append(cur.right.value)
                cur = cur.left
            if isinstance(cur, ast.Name) and cur.id == "ROOT" and parts:
                return "/".join(reversed(parts))
            return None

        for test_file in ("test_checks.py", "test_guard.py", "test_cli_parity.py", "test_pi_host.py"):
            tree = ast.parse((ROOT / "harness" / "tests" / test_file).read_text(encoding="utf-8"))
            for node in ast.walk(tree):
                if not isinstance(node, ast.Call):
                    continue
                if isinstance(node.func, ast.Name) and node.func.id == "read":
                    if node.args and isinstance(node.args[0], ast.Constant) and isinstance(node.args[0].value, str):
                        checked_paths.add(node.args[0].value)
                elif (
                    isinstance(node.func, ast.Attribute)
                    and node.func.attr == "read_json"
                    and isinstance(node.func.value, ast.Name)
                    and node.func.value.id == "core"
                ):
                    rel = extract_root_rel(node.args[0]) if node.args else None
                    if rel:
                        checked_paths.add(rel)
                elif isinstance(node.func, ast.Attribute) and node.func.attr in ("read_text", "read_bytes"):
                    rel = extract_root_rel(node.func.value)
                    if rel:
                        checked_paths.add(rel)

        # 确认扫描器确实抓到了已知跨目录被测文件（防止 AST 模式失效导致空转通过）
        for expected in (".gitignore", "Cargo.toml", ".claude/settings.json", ".agents/hooks.json",
                         "vite.config.ts", "tsconfig.node.json"):
            self.assertIn(expected, checked_paths)
        for path in sorted(checked_paths):
            self.assertTrue(
                ci_scope.classify_paths([path])["harness"],
                f"harness/tests 直接读取的 {path} 未触发 harness=True，请将其加入 ci_scope.py",
            )

    def test_all_repo_files_included_by_rust_trigger_rust_scope(self):
        """结构守卫：凡被 Rust 源码/测试经 include_str!/include_bytes! 编译期读取的仓库文件，变更时必须触发 rust=True。"""
        import re

        include_re = re.compile(r'\binclude_(?:str|bytes)!\(\s*"([^"]+)"\s*\)')
        included_paths: set[str] = set()
        for base in (ROOT / "crates", ROOT / "src-tauri"):
            for rs_file in base.rglob("*.rs"):
                text = rs_file.read_text(encoding="utf-8", errors="replace")
                for m in include_re.finditer(text):
                    target = (rs_file.parent / m.group(1)).resolve()
                    try:
                        included_paths.add(target.relative_to(ROOT).as_posix())
                    except ValueError:
                        continue

        # 确认扫描器捕获到跨栈黄金契约夹具，防止正则失效导致空转通过
        self.assertIn("src/test/fixtures/session-ipc-golden.json", included_paths)
        for path in sorted(included_paths):
            self.assertTrue(
                ci_scope.classify_paths([path])["rust"],
                f"Rust 编译期读取的 {path} 未触发 rust=True，请将其加入 ci_scope.py",
            )

    def test_all_cross_dir_files_imported_by_frontend_tests_trigger_frontend_scope(self):
        """结构守卫：凡被 src/test/*.test.ts 静态 import 的跨目录 docs/harness 文件，变更时必须触发 frontend=True。"""
        import re

        import_re = re.compile(r"""import\s+.+?\s+from\s+['"](\.\./\.\./(?:docs|harness)/[^'"?]+)(?:\?[^'"]*)?['"]""")
        imported: set[str] = set()
        for ts_file in (ROOT / "src" / "test").glob("*.test.ts"):
            text = ts_file.read_text(encoding="utf-8", errors="replace")
            for m in import_re.finditer(text):
                target = (ts_file.parent / m.group(1)).resolve()
                try:
                    imported.add(target.relative_to(ROOT).as_posix())
                except ValueError:
                    continue
        for expected in ("harness/arch-baseline.json", "docs/design/tokens.md"):
            self.assertIn(expected, imported)
        for path in sorted(imported):
            self.assertTrue(
                ci_scope.classify_paths([path])["frontend"],
                f"src/test 直接导入的 {path} 未触发 frontend=True，请将其加入 ci_scope.py",
            )


class RecommendedE2ESpecsTest(unittest.TestCase):
    def test_e2e_hint_mappings_point_to_existing_repo_paths(self):
        """结构守卫：recommended_e2e_specs 引用的 E2E 规格与源码路径/目录均须在仓库真实存在。"""
        for spec in ci_scope.E2E_HINT_ORDER:
            self.assertTrue((ROOT / spec).is_file(), f"缺少 E2E 规格文件：{spec}")
        for rel in ci_scope.E2E_SMOKE_FILES | ci_scope.E2E_CHAT_SCROLL_FILES | ci_scope.BOTH_RS_FE_UNIT_FILES:
            self.assertTrue((ROOT / rel).is_file(), f"路径映射引用了不存在的源文件：{rel}")
        for prefix in (
            ci_scope.E2E_SMOKE_PREFIXES + ci_scope.E2E_TIMELINE_PREFIXES + ci_scope.E2E_CHAT_SCROLL_PREFIXES
        ):
            self.assertTrue((ROOT / prefix.rstrip("/")).is_dir(), f"E2E 映射引用了不存在的目录前缀：{prefix}")

    def test_single_domain_hits(self):
        for path in (
            "src/features/window-chrome/TitleBar.tsx",
            "src/features/window-chrome/Sidebar.tsx",
            "src/features/settings/SettingsView.tsx",
            "src/features/right-pane/state/use-right-pane.ts",
            "src/features/right-pane/RightPane.tsx",
        ):
            self.assertEqual(ci_scope.recommended_e2e_specs([path]), ["e2e/smoke.spec.ts"], path)

        # 顶层画布滚动容器（App.tsx）与全局/子样式（styles.css、src/styles/*.css）同时涉及 smoke 与 chat-scroll
        for path in (
            "src/app/App.tsx",
            "src/styles.css",
            "src/styles/scrollbar.css",
            "src/styles/terminal.css",
            "src/styles/syntax.css",
        ):
            self.assertEqual(
                ci_scope.recommended_e2e_specs([path]),
                ["e2e/smoke.spec.ts", "e2e/chat-scroll.spec.ts"],
                path,
            )

        for path in (
            "src/features/chat/timeline/StepTimeline.tsx",
            "src/features/chat/timeline/ProcessStream.tsx",
        ):
            self.assertEqual(
                ci_scope.recommended_e2e_specs([path]),
                ["e2e/step-timeline.spec.ts", "e2e/step-timeline-live.spec.ts"],
                path,
            )

        for path in (
            "src/features/chat/ChatWorkspace.tsx",
            "src/features/chat/message/ChatMessageList.tsx",
            "src/lib/ui/use-stick-to-bottom.ts",
            "src/lib/ui/scrollbar-activity.ts",
        ):
            self.assertEqual(ci_scope.recommended_e2e_specs([path]), ["e2e/chat-scroll.spec.ts"], path)

        # timeline 下的内嵌滚动容器同时覆盖时间轴（H-061）与内嵌滚动（H-062）
        for path in (
            "src/features/chat/timeline/tool-details.tsx",
            "src/features/chat/timeline/code-surface.tsx",
            "src/features/chat/timeline/responsive-diff-view.tsx",
        ):
            self.assertEqual(
                ci_scope.recommended_e2e_specs([path]),
                ["e2e/step-timeline.spec.ts", "e2e/step-timeline-live.spec.ts", "e2e/chat-scroll.spec.ts"],
                path,
            )

    def test_multi_domain_deduplicates_and_keeps_deterministic_order(self):
        specs = ci_scope.recommended_e2e_specs([
            "src\\lib\\ui\\use-stick-to-bottom.ts",
            "./src/features/chat/timeline/tool-details.tsx",
            "src/features/chat/timeline/StepGroup.tsx",
            "src/app/App.tsx",
            "src/styles.css",
        ])
        self.assertEqual(
            specs,
            [
                "e2e/smoke.spec.ts",
                "e2e/step-timeline.spec.ts",
                "e2e/step-timeline-live.spec.ts",
                "e2e/chat-scroll.spec.ts",
            ],
        )

    def test_unrelated_and_unit_test_paths_return_empty(self):
        self.assertEqual(ci_scope.recommended_e2e_specs([]), [])
        self.assertEqual(ci_scope.recommended_e2e_specs(["", "   "]), [])
        self.assertEqual(
            ci_scope.recommended_e2e_specs([
                "docs/a.md",
                "crates/agent-core/src/lib.rs",
                "scripts/sync-model-catalog.ts",
                "src/features/settings/ModelOverrideControl.tsx",
                "src/features/chat/MarkdownContent.tsx",
                "src/app/App.test.tsx",
                "src/features/chat/timeline/ansi-render.test.ts",
                "src/features/right-pane/RightPane.test.tsx",
                "src/lib/ui/use-stick-to-bottom.test.tsx",
                "e2e/smoke.spec.ts",
            ]),
            [],
        )


class CliTest(IsolatedGitTestCase):
    def test_manual_and_scheduled_events_always_force_full(self):
        for ev in ("workflow_dispatch", "schedule"):
            self.assertEqual(ci_scope.resolve_scope(event=ev, paths=["docs/a.md"]), FULL, ev)

    def test_push_event_scopes_by_before_sha_and_falls_back_when_invalid(self):
        import subprocess
        from unittest import mock
        from lib import core

        with tempfile.TemporaryDirectory() as tmp:
            repo, before = clone_initial_git_repo(Path(tmp))

            (repo / "docs").mkdir()
            (repo / "docs" / "note.md").write_text("hi\n", encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=repo, check=True, capture_output=True)
            subprocess.run(["git", "commit", "-m", "docs: 仅文档提交"], cwd=repo, check=True, capture_output=True)

            with mock.patch.object(core, "ROOT", repo):
                self.assertEqual(
                    ci_scope.resolve_scope(event="push", base=before),
                    scope_dict(),
                )
                # 缺失、全零或无效 before SHA 一律保守回退全量
                for bad in (None, "", "0" * 40, "deadbeef" * 5):
                    self.assertEqual(ci_scope.resolve_scope(event="push", base=bad), FULL, bad)

    def test_github_output_writes_key_values(self):
        with tempfile.TemporaryDirectory() as tmp:
            out_file = Path(tmp) / "github_output.txt"
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                code = ci_scope.main([
                    "--event", "pull_request",
                    "--paths", "docs/specs/README.md",
                    "--github-output", str(out_file),
                ])
            self.assertEqual(code, 0)
            lines = out_file.read_text(encoding="utf-8").splitlines()
            self.assertEqual(
                lines,
                ["frontend=false", "e2e=false", "rust=false", "harness=false", "ipc-contract=false"],
            )

    def test_pull_request_scope_reads_git_diff_and_keeps_both_paths_on_rename(self):
        import subprocess
        from unittest import mock
        from lib import core

        with tempfile.TemporaryDirectory() as tmp:
            repo = clone_empty_git_repo(Path(tmp))
            (repo / "crates" / "demo" / "src").mkdir(parents=True)
            (repo / "crates" / "demo" / "src" / "lib.rs").write_text("pub fn a() {}\n", encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=repo, check=True, capture_output=True)
            subprocess.run(["git", "commit", "-m", "chore: 初始化"], cwd=repo, check=True, capture_output=True)

            with mock.patch.object(core, "ROOT", repo):
                # 无领先提交时保守回退全量
                self.assertEqual(ci_scope.changed_paths("main"), [])
                self.assertEqual(ci_scope.resolve_scope(event="pull_request", base="main"), FULL)

                # 跨目录重命名（Rust -> docs）必须同时保留旧路径与新路径，不得漏跑 Rust 检查
                subprocess.run(["git", "checkout", "-b", "task/T-rename"], cwd=repo, check=True, capture_output=True)
                (repo / "docs").mkdir()
                subprocess.run(["git", "mv", "crates/demo/src/lib.rs", "docs/a.md"], cwd=repo, check=True, capture_output=True)
                subprocess.run(["git", "commit", "-m", "docs: 移动示例"], cwd=repo, check=True, capture_output=True)
                self.assertEqual(sorted(ci_scope.changed_paths("main")), ["crates/demo/src/lib.rs", "docs/a.md"])
                self.assertEqual(
                    ci_scope.resolve_scope(event="pull_request", base="main"),
                    scope_dict(rust=True),
                )


class WorkflowContractAlignmentTest(unittest.TestCase):
    """工作流契约自检：锁定 ci_scope.py、.github/workflows/ci.yml 与 hx.py 三方对齐。"""

    @staticmethod
    def _extract_job_block(workflow_text: str, job_name: str) -> str:
        lines = workflow_text.splitlines()
        start = None
        for idx, line in enumerate(lines):
            if line == f"  {job_name}:":
                start = idx + 1
                break
        if start is None:
            return ""
        out: list[str] = []
        for line in lines[start:]:
            if line.startswith("  ") and not line.startswith("    ") and line.strip() and not line.lstrip().startswith("#"):
                break
            out.append(line)
        return "\n".join(out)

    def test_ci_scope_outputs_align_with_workflow_scope_and_verify_needs(self):
        import re

        self.assertEqual(tuple(ci_scope.FULL_SCOPE.keys()), ci_scope.OUTPUT_KEYS)
        workflow = (ROOT / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")

        scope_block = self._extract_job_block(workflow, "scope")
        self.assertTrue(scope_block, "ci.yml 缺少 scope job")
        outputs_match = re.search(r"    outputs:\n((?:      [^\n]+\n)+)", scope_block)
        self.assertIsNotNone(outputs_match, "ci.yml scope job 缺少 outputs 段")
        scope_outputs = [
            line.strip().split(":", 1)[0].strip()
            for line in outputs_match.group(1).splitlines()
            if line.strip() and not line.strip().startswith("#")
        ]
        self.assertEqual(set(scope_outputs), set(ci_scope.OUTPUT_KEYS))

        verify_block = self._extract_job_block(workflow, "verify")
        self.assertTrue(verify_block, "ci.yml 缺少 verify job")
        needs_match = re.search(r"    needs:\s*\[([^\]]+)\]", verify_block)
        self.assertIsNotNone(needs_match, "ci.yml verify job 缺少 needs 数组")
        verify_needs = [item.strip() for item in needs_match.group(1).split(",") if item.strip()]
        self.assertEqual(set(verify_needs), {"scope"} | set(ci_scope.OUTPUT_KEYS))

        for key in ci_scope.OUTPUT_KEYS:
            self.assertIn(f'"{key}:$', verify_block, f"verify 结果汇总循环缺少 {key}")

    def test_ipc_contract_job_and_hx_gate_run_unfiltered_dto_tests_clippy_and_ipc_check(self):
        import re

        workflow = (ROOT / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
        ipc_block = self._extract_job_block(workflow, "ipc-contract")
        self.assertTrue(ipc_block, "ci.yml 缺少 ipc-contract job")
        self.assertIn("needs: scope", ipc_block)
        self.assertIn("needs.scope.outputs.ipc-contract == 'true'", ipc_block)
        self.assertIn("oven-sh/setup-bun", ipc_block)
        self.assertIn("dtolnay/rust-toolchain@stable", ipc_block)
        self.assertIn("Swatinem/rust-cache", ipc_block)

        run_cmds = [m.group(1).strip() for m in re.finditer(r"^\s*run:\s*(.+)$", ipc_block, re.MULTILINE)]
        self.assertIn(
            "cargo test -p runtime-dto --features ts-export",
            run_cmds,
            f"ipc-contract 必须运行未过滤全量 cargo test -p runtime-dto --features ts-export，实际：{run_cmds}",
        )
        self.assertIn(
            "cargo clippy -p runtime-dto --all-targets --features ts-export -- -D warnings",
            run_cmds,
        )
        self.assertIn("bun run ipc:check", run_cmds)

        hx_cmds = [" ".join(cmd) for _, cmd, _ in hx._IPC_CONTRACT_STEPS]
        self.assertEqual(
            hx_cmds,
            [
                "cargo test -p runtime-dto --features ts-export",
                "cargo clippy -p runtime-dto --all-targets --features ts-export -- -D warnings",
                "bun run ipc:check",
            ],
        )

        # .cargo/config.toml 承载 TS_RS_EXPORT_DIR 默认路径，变更时必须触发 rust 与 ipc-contract
        cargo_cfg = (ROOT / ".cargo" / "config.toml").read_text(encoding="utf-8")
        self.assertIn("TS_RS_EXPORT_DIR", cargo_cfg)
        self.assertIn(".cargo/config.toml", ci_scope.IPC_CONTRACT_FILES)
        self.assertEqual(
            ci_scope.classify_paths([".cargo/config.toml"]),
            scope_dict(rust=True, ipc_contract=True),
        )

    def test_tauri_smoke_job_runs_only_on_schedule_or_manual_dispatch_on_windows(self):
        workflow = (ROOT / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
        smoke_block = self._extract_job_block(workflow, "tauri-smoke")
        self.assertTrue(smoke_block, "ci.yml 缺少 tauri-smoke job")
        self.assertIn("github.event_name == 'schedule' || github.event_name == 'workflow_dispatch'", smoke_block)
        self.assertIn("runs-on: windows-latest", smoke_block)
        self.assertIn("components: clippy", smoke_block)
        self.assertIn("cargo clippy -p zach-agent --all-targets --features e2e-harness -- -D warnings", smoke_block)
        self.assertIn("cargo test -p zach-agent --features e2e-harness", smoke_block)
        self.assertIn("bun run test:e2e:tauri", smoke_block)
        self.assertIn("test-results/tauri-smoke", smoke_block)

    def test_ci_cache_warmup_restore_keys_and_main_only_rust_cache_save(self):
        import re

        workflow = (ROOT / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
        on_block = workflow[:workflow.index("\nconcurrency:")]
        push_match = re.search(r"(?ms)^  push:\n((?:    [^\n]*\n)+)", on_block)
        self.assertIsNotNone(push_match, "ci.yml on 段缺少 push 触发器")
        push_block = push_match.group(1)
        self.assertIn("branches: [main]", push_block)
        for required_path in (
            '"Cargo.toml"',
            '"Cargo.lock"',
            '".cargo/config.toml"',
            '"crates/*/Cargo.toml"',
            '"src-tauri/Cargo.toml"',
            '"bun.lock"',
            '"package.json"',
        ):
            self.assertIn(required_path, push_block, f"push.paths 缺少 {required_path}")

        conc_block = workflow[workflow.index("\nconcurrency:"):workflow.index("\njobs:")]
        self.assertIn("cancel-in-progress: ${{ github.event_name == 'pull_request' }}", conc_block)
        self.assertNotIn("cancel-in-progress: true", conc_block)

        # 每个使用 bun-cache 的 job 块都必须显式配置 restore-keys，避免锁文件微调触发 100% 冷装
        for job_name in ("frontend", "e2e", "harness", "tauri-smoke"):
            block = self._extract_job_block(workflow, job_name)
            self.assertIn("key: bun-cache-${{ runner.os }}-${{ hashFiles('bun.lock') }}", block, job_name)
            self.assertRegex(
                block,
                r"restore-keys:\s*\|\s*\n\s*bun-cache-\$\{\{\s*runner\.os\s*\}\}-",
                f"{job_name} 的 bun-cache 缺少 restore-keys",
            )

        # rust 与 ipc-contract 仅在 main 分支保存 rust-cache，避免 PR 重复上传私有大缓存
        for job_name in ("rust", "ipc-contract"):
            block = self._extract_job_block(workflow, job_name)
            self.assertIn("save-if: ${{ github.ref == 'refs/heads/main' }}", block, job_name)

        # E2E 拆为 2 分片并行执行，且 shard 1 必须运行 e2e-guards
        e2e_block = self._extract_job_block(workflow, "e2e")
        self.assertIn("shard: [1, 2]", e2e_block)
        self.assertIn("bun run test:e2e -- --shard=${{ matrix.shard }}/2", e2e_block)
        self.assertRegex(
            e2e_block,
            r"- name: e2e-guards[^\n]*\n\s+if: matrix\.shard == 1\n\s+run: bun run test:e2e-guards",
        )


if __name__ == "__main__":
    unittest.main()
