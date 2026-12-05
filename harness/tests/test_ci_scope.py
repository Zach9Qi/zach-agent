"""CI 变更范围判定自测：守住“白名单跳过、未知一律全量”的保守策略。"""
from __future__ import annotations

import ast
import fnmatch
import io
import contextlib
import json
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(ROOT / "harness" / "bin"))

import ci_scope  # noqa: E402
from git_env import IsolatedGitTestCase  # noqa: E402
from lib import core  # noqa: E402


FULL = {"frontend": True, "rust": True, "harness": True}


class ClassifyPathsTest(unittest.TestCase):
    def test_docs_only_skips_heavy_domains(self):
        for paths in (
            ["docs/specs/T-008-ir-and-spi.md"],
            ["docs/architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md", "README.md"],
            ["CHANGELOG.md", "LICENSE", ".editorconfig", "docs/runbooks/release.md"],
            ["docs\\exec-plans\\tech-debt.md"],
        ):
            self.assertEqual(
                ci_scope.classify_paths(paths),
                {"frontend": False, "rust": False, "harness": False},
                paths,
            )

    def test_frontend_paths_enable_only_frontend(self):
        for path in (
            "src/app/App.tsx",
            "src/styles.css",
            "e2e/smoke.spec.ts",
            "public/logo.svg",
            "index.html",
            "package.json",
            "bun.lock",
            "bunfig.toml",
            "tsconfig.json",
            "tsconfig.node.json",
            "tsconfig.e2e.json",
            "vitest.config.ts",
            "eslint.config.js",
            "playwright.config.ts",
        ):
            self.assertEqual(
                ci_scope.classify_paths([path]),
                {"frontend": True, "rust": False, "harness": False},
                path,
            )

    def test_rust_paths_enable_only_rust(self):
        for path in (
            "crates/agent-core/src/lib.rs",
            "crates/agent-core/Cargo.toml",
            "src-tauri/src/commands.rs",
            "src-tauri/Cargo.toml",
            "Cargo.lock",
            "rust-toolchain.toml",
            ".cargo/config.toml",
        ):
            self.assertEqual(
                ci_scope.classify_paths([path]),
                {"frontend": False, "rust": True, "harness": False},
                path,
            )

    def test_root_cargo_toml_enables_both_rust_and_harness(self):
        self.assertEqual(
            ci_scope.classify_paths(["Cargo.toml"]),
            {"frontend": False, "rust": True, "harness": True},
        )

    def test_tauri_conf_enables_both_frontend_and_rust(self):
        self.assertEqual(
            ci_scope.classify_paths(["src-tauri/tauri.conf.json"]),
            {"frontend": True, "rust": True, "harness": False},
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
            ".github/CODEOWNERS",
            "AGENTS.md",
            "CLAUDE.md",
            ".gitignore",
            "docs/runbooks/multi-agent.md",
        ):
            self.assertEqual(
                ci_scope.classify_paths([path]),
                {"frontend": False, "rust": False, "harness": True},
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
            {"frontend": True, "rust": True, "harness": False},
        )

    def test_harness_eslint_enables_both_frontend_and_harness(self):
        self.assertEqual(
            ci_scope.classify_paths(["harness/eslint/design-guard.js"]),
            {"frontend": True, "rust": False, "harness": True},
        )

    def test_pi_extensions_enable_both_frontend_and_harness(self):
        """pi 扩展是 TypeScript：只走 harness 域会永远等不到 lint 与 typecheck。"""
        for path in (".pi/extensions/hx/index.ts", ".pi/extensions/hx/index.test.ts",
                     ".pi/extensions/hx/package.json", "vite.config.ts", "tsconfig.pi.json"):
            with self.subTest(path=path):
                self.assertEqual(
                    ci_scope.classify_paths([path]),
                    {"frontend": True, "rust": False, "harness": True},
                )

    def test_every_typescript_file_is_covered_by_a_tsconfig(self):
        """结构守卫：仓库里的每个 .ts/.tsx 都必须落在某个 tsconfig 的 include 里，否则它没有任何静态检查。"""
        configs = ("tsconfig.json", "tsconfig.node.json", "tsconfig.pi.json", "tsconfig.e2e.json")
        includes: list[str] = []
        for name in configs:
            data = json.loads((ROOT / name).read_text(encoding="utf-8"))
            includes += data["include"]
        self.assertIn("src", includes)  # 防止解析失效导致空转通过

        def variants(pat: str) -> set[str]:
            """TypeScript 的 `**/` 可匹配零层目录，fnmatch 的 `*` 才跨目录；两种写法都要试。"""
            out = {pat}
            frontier = {pat}
            while frontier:
                frontier = {p.replace("**/", "", 1) for p in frontier if "**/" in p}
                out |= frontier
            return out

        def covered(rel: str) -> bool:
            for pat in includes:
                for variant in variants(pat):
                    if "*" not in variant:
                        if rel == variant or rel.startswith(variant.rstrip("/") + "/"):
                            return True
                    elif fnmatch.fnmatch(rel, variant):
                        return True
            return False

        # 只扫索引里的文件（含已暂存的新文件）：`--others` 会把整棵工作树扫一遍，node_modules 下极慢
        tracked = core.git("ls-files", "*.ts", "*.tsx").stdout.splitlines()
        checked = [p for p in tracked if p and "/node_modules/" not in p and not p.startswith("dist/")]
        self.assertGreater(len(checked), 30, "扫描器没抓到文件，检查 git ls-files 调用")
        for rel in checked:
            with self.subTest(path=rel):
                self.assertTrue(covered(rel), f"{rel} 不在任何 tsconfig 的 include 里，typecheck 永远碰不到它")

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

        for test_file in sorted((ROOT / "harness" / "tests").glob("test_*.py")):
            if test_file.name == "test_ci_scope.py":
                continue  # 本文件断言的是分类器本身，跳过以免自指
            tree = ast.parse(test_file.read_text(encoding="utf-8"))
            for node in ast.walk(tree):
                if not isinstance(node, ast.Call):
                    continue
                if isinstance(node.func, ast.Name) and node.func.id == "read" and node.args:
                    arg = node.args[0]
                    if isinstance(arg, ast.Constant) and isinstance(arg.value, str):
                        checked_paths.add(arg.value)
                elif isinstance(node.func, ast.Attribute) and node.func.attr in ("read_text", "read_bytes"):
                    # （ROOT / "x").read_text()：没有位置参数，参数全在关键字里
                    rel = extract_root_rel(node.func.value)
                    if rel:
                        checked_paths.add(rel)
                elif (
                    isinstance(node.func, ast.Attribute)
                    and node.func.attr == "read_json"
                    and isinstance(node.func.value, ast.Name)
                    and node.func.value.id == "core"
                    and node.args
                ):
                    rel = extract_root_rel(node.args[0])
                    if rel:
                        checked_paths.add(rel)

        # 确认扫描器确实抓到了已知跨目录被测文件（防止 AST 模式失效导致空转通过）
        for expected in ("AGENTS.md", ".gitignore", "Cargo.toml", "docs/runbooks/multi-agent.md", ".githooks/pre-push"):
            self.assertIn(expected, checked_paths)
        for path in sorted(checked_paths):
            self.assertTrue(
                ci_scope.classify_paths([path])["harness"],
                f"harness/tests 直接读取的 {path} 未触发 harness=True，请将其加入 ci_scope.py",
            )


class CliTest(IsolatedGitTestCase):
    def test_non_pr_event_always_forces_full(self):
        for ev in ("push", "workflow_dispatch", "schedule"):
            self.assertEqual(ci_scope.resolve_scope(event=ev, paths=["docs/a.md"]), FULL, ev)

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
            self.assertEqual(lines, ["frontend=false", "rust=false", "harness=false"])

    def test_local_staged_and_branch_modes_with_shell_format(self):
        import subprocess
        from unittest import mock
        from lib import core

        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            subprocess.run(["git", "init", "-b", "main"], cwd=repo, check=True, capture_output=True)
            subprocess.run(["git", "config", "user.name", "Test"], cwd=repo, check=True, capture_output=True)
            subprocess.run(["git", "config", "user.email", "test@example.com"], cwd=repo, check=True, capture_output=True)
            (repo / "README.md").write_text("init\n", encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=repo, check=True, capture_output=True)
            subprocess.run(["git", "commit", "-m", "chore: 初始化"], cwd=repo, check=True, capture_output=True)

            with mock.patch.object(core, "ROOT", repo):
                # 无暂存改动时保守回退全量
                self.assertEqual(ci_scope.resolve_local_scope("staged"), FULL)

                # 仅暂存纯 Rust 文件
                (repo / "crates" / "demo" / "src").mkdir(parents=True)
                (repo / "crates" / "demo" / "src" / "lib.rs").write_text("pub fn a() {}\n", encoding="utf-8")
                subprocess.run(["git", "add", "crates/demo/src/lib.rs"], cwd=repo, check=True, capture_output=True)
                self.assertEqual(
                    ci_scope.resolve_local_scope("staged"),
                    {"frontend": False, "rust": True, "harness": False},
                )

                buf = io.StringIO()
                with contextlib.redirect_stdout(buf):
                    code = ci_scope.main(["--mode", "staged", "--format", "shell"])
                self.assertEqual(code, 0)
                self.assertEqual(buf.getvalue().splitlines(), ["frontend=false", "rust=true", "harness=false"])

                # 切特性分支提交后，branch 模式仅启用 rust
                subprocess.run(["git", "checkout", "-b", "task/T-014-demo"], cwd=repo, check=True, capture_output=True)
                subprocess.run(["git", "commit", "-m", "feat(demo): 新增示例"], cwd=repo, check=True, capture_output=True)
                self.assertEqual(
                    ci_scope.resolve_local_scope("branch"),
                    {"frontend": False, "rust": True, "harness": False},
                )

                # 仅暂存文档，staged 模式跳过前端与 Rust
                (repo / "docs").mkdir()
                (repo / "docs" / "note.md").write_text("hi\n", encoding="utf-8")
                subprocess.run(["git", "add", "docs/note.md"], cwd=repo, check=True, capture_output=True)
                self.assertEqual(
                    ci_scope.resolve_local_scope("staged"),
                    {"frontend": False, "rust": False, "harness": False},
                )

                # 切回 main 无领先提交，branch 模式保守回退全量
                subprocess.run(["git", "reset", "--hard", "HEAD"], cwd=repo, check=True, capture_output=True)
                subprocess.run(["git", "checkout", "main"], cwd=repo, check=True, capture_output=True)
                self.assertEqual(ci_scope.resolve_local_scope("branch"), FULL)

    def test_shell_format_subprocess_emits_lf_only_without_cr(self):
        import subprocess

        proc = subprocess.run(
            [
                sys.executable,
                str(ROOT / "harness" / "bin" / "ci_scope.py"),
                "--mode",
                "staged",
                "--format",
                "shell",
                "--paths",
                "crates/demo/src/lib.rs",
            ],
            capture_output=True,
            cwd=ROOT,
            check=True,
        )
        self.assertNotIn(b"\r", proc.stdout)
        self.assertEqual(proc.stdout, b"frontend=false\nrust=true\nharness=false\n")


if __name__ == "__main__":
    unittest.main()
