"""CI 变更范围判定自测：守住“白名单跳过、未知一律全量”的保守策略。"""
from __future__ import annotations

import io
import contextlib
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "harness" / "bin"))

import ci_scope  # noqa: E402


FULL = {"frontend": True, "rust": True, "harness": True}


class ClassifyPathsTest(unittest.TestCase):
    def test_docs_only_skips_heavy_domains(self):
        for paths in (
            ["docs/specs/T-008-ir-and-spi.md"],
            ["docs/architecture/adr/0007-protocol-agnostic-ir-and-plugin-spi.md", "README.md"],
            ["CHANGELOG.md", "LICENSE", ".gitignore", ".editorconfig"],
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
            "vite.config.ts",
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
            "Cargo.toml",
            "Cargo.lock",
            "rust-toolchain.toml",
            ".cargo/config.toml",
        ):
            self.assertEqual(
                ci_scope.classify_paths([path]),
                {"frontend": False, "rust": True, "harness": False},
                path,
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
            ".claude/settings.json",
            ".agents/hooks.json",
            ".github/CODEOWNERS",
            "AGENTS.md",
            "CLAUDE.md",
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


class CliTest(unittest.TestCase):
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


if __name__ == "__main__":
    unittest.main()
