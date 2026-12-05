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
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(ROOT / "harness" / "bin"))

import ci_scope  # noqa: E402
from git_env import IsolatedGitTestCase  # noqa: E402
from lib import core  # noqa: E402


FULL = {"frontend": True, "rust": True, "harness": True}

# harness/tests 里静态不可解析的仓库路径读取：解析失败的读取必须据此显式登记，否则守卫直接失败，
# 免得新增一条读盘写法后守卫静默跳过、改了该文件也不跑 harness 域。
UNRESOLVED_ALLOWED = {
    ("test_checks.py", "ROOT / rel"): "rel 是 read() 的形参；调用点传字面量，由 read(\"…\") 分支逐条收集",
    ("test_checks.py", "ROOT / POLICY['tests']['waivers']"): "policy 运行时加载的字典不可静态求值；上两行已断言取值为 harness/test-waivers.json",
}

_UNRESOLVED = object()
# 本文件所在目录相对仓库根的位置；`Path(__file__)` 链按它换算
_TEST_DIR = ("harness", "tests")


def _chain(node: ast.AST) -> tuple[ast.AST, list[ast.AST]]:
    """把 `a / b / c` 拆成 (根表达式, [b, c])。"""
    legs: list[ast.AST] = []
    cur = node
    while isinstance(cur, ast.BinOp) and isinstance(cur.op, ast.Div):
        legs.append(cur.right)
        cur = cur.left
    return cur, list(reversed(legs))


def _all_chains(tree: ast.Module) -> dict[str, list[tuple[ast.AST, list[ast.AST]]]]:
    """文件内所有 `NAME = <路径链>` 绑定（含函数体内的局部变量）：读取处只剩名字时靠它还原字面量。

    同名多次绑定全部留下，解析时若指向不同结果就报为不可解析，而不是随手挑一个。
    """
    chains: dict[str, list[tuple[ast.AST, list[ast.AST]]]] = {}
    for node in ast.walk(tree):
        if isinstance(node, ast.Assign):
            targets, value = node.targets, node.value
        elif isinstance(node, ast.AnnAssign) and node.value is not None:
            targets, value = [node.target], node.value
        else:
            continue
        for target in targets:
            if isinstance(target, ast.Name):
                chains.setdefault(target.id, []).append(_chain(value))
    return chains


def _file_dir_prefix(root: ast.AST) -> list[str] | None:
    """`Path(__file__).resolve().parent` / `.parents[N]` 换算成本文件所在目录的仓库相对路径。"""
    # `.parent` 第一次只到本文件所在目录，`parents[N]` 的 N=0 也是它，两者层数含义不同，分开累计
    parent_hops = 0
    parents_index = 0
    cur = root
    while True:
        if isinstance(cur, ast.Call) and not cur.args and not cur.keywords and isinstance(cur.func, ast.Attribute):
            # `.resolve()` / `.absolute()` 之类无参方法调用不改变路径
            cur = cur.func.value
            continue
        if isinstance(cur, ast.Attribute):
            if cur.attr == "parent":
                parent_hops += 1
            elif cur.attr != "resolve":
                return None
            cur = cur.value
        elif isinstance(cur, ast.Subscript) and isinstance(cur.value, ast.Attribute) and cur.value.attr == "parents":
            index = cur.slice
            if not (isinstance(index, ast.Constant) and isinstance(index.value, int)):
                return None
            parents_index += index.value
            cur = cur.value.value
        elif (isinstance(cur, ast.Call) and isinstance(cur.func, ast.Name) and cur.func.id == "Path"
              and len(cur.args) == 1 and isinstance(cur.args[0], ast.Name) and cur.args[0].id == "__file__"):
            break
        else:
            return None
    levels = max(parent_hops - 1, 0) + parents_index
    return list(_TEST_DIR[: max(len(_TEST_DIR) - levels, 0)])


def _leg_str(leg: ast.AST, chains: dict[str, list[tuple[ast.AST, list[ast.AST]]]]) -> str | None:
    if isinstance(leg, ast.Constant) and isinstance(leg.value, str):
        return leg.value
    if isinstance(leg, ast.Name) and leg.id in chains:
        bindings = chains[leg.id]
        values = {root.value for root, legs in bindings if not legs and isinstance(root, ast.Constant)
                  and isinstance(root.value, str)}
        if len(values) == 1 and len(bindings) == 1:
            return values.pop()
    return None


def _join(prefix: list[str], legs: list[ast.AST], chains: dict[str, list[tuple[ast.AST, list[ast.AST]]]]):  # noqa: ANN001
    parts = list(prefix)
    for leg in legs:
        value = _leg_str(leg, chains)
        if value is None:
            return _UNRESOLVED
        parts.append(value)
    return "/".join(part for part in parts if part)


def _resolve_parts(root: ast.AST, legs: list[ast.AST],
                   chains: dict[str, list[tuple[ast.AST, list[ast.AST]]]], depth: int = 0):  # noqa: ANN001
    """把一条路径链解析成仓库相对路径；返回字符串、None（不是仓库路径）或 `_UNRESOLVED`。"""
    if not isinstance(root, ast.Name):
        prefix = _file_dir_prefix(root)
        return None if prefix is None else _join(prefix, legs, chains)
    if root.id == "ROOT":
        return _join([], legs, chains)
    bindings = chains.get(root.id)
    if not bindings:
        return None  # 未绑定的名字（临时仓库入参、文件句柄）：不是仓库内的静态路径
    if depth >= 8:
        return _UNRESOLVED  # 绑定成环
    # 靠近读取处的腿放在后面：`EXTENSION` / "index.test.ts" 也要拼进去
    outcomes = [_resolve_parts(inner_root, inner_legs + legs, chains, depth + 1)
                for inner_root, inner_legs in bindings]
    resolved = {item for item in outcomes if isinstance(item, str)}
    if len(resolved) == 1 and len(outcomes) == 1:
        return resolved.pop()
    if resolved or _UNRESOLVED in outcomes:
        return _UNRESOLVED  # 同名多处绑定指向不同结果：不能挑一个当真相
    return None


def repo_rel_paths(source: str, filename: str = "<inline>") -> tuple[set[str], list[tuple[int, str]]]:
    """扫出源码里读取的仓库相对路径；解析不出的读取单独列出，由 `assert_no_unresolved` 判定放行或失败。"""
    tree = ast.parse(source, filename=filename)
    chains = _all_chains(tree)
    resolved: set[str] = set()
    unresolved: list[tuple[int, str]] = []
    for node in ast.walk(tree):
        if not isinstance(node, ast.Call):
            continue
        receiver: ast.AST | None = None
        if isinstance(node.func, ast.Name) and node.func.id == "read" and node.args:
            first = node.args[0]
            if isinstance(first, ast.Constant) and isinstance(first.value, str):
                resolved.add(first.value)
            continue
        if isinstance(node.func, ast.Attribute) and node.func.attr in ("read_text", "read_bytes"):
            receiver = node.func.value
        elif (isinstance(node.func, ast.Attribute) and node.func.attr == "read_json"
              and isinstance(node.func.value, ast.Name) and node.func.value.id == "core" and node.args):
            receiver = node.args[0]
        if receiver is None:
            continue
        rel = _resolve_parts(*_chain(receiver), chains)
        if rel is _UNRESOLVED:
            unresolved.append((node.lineno, ast.unparse(receiver)))
        elif rel is not None and rel != "":
            resolved.add(rel)
    return resolved, unresolved


def assert_no_unresolved(found: list[tuple[str, int, str]]) -> None:
    """全仓库扫完后统一判定：未登记的解析失败、登记项过期、登记键命中多行，都算守卫失效。"""
    counts = Counter((name, expr) for name, _lineno, expr in found)
    for (name, expr), count in sorted(counts.items()):
        lineno = min(line for file, line, text in found if (file, text) == (name, expr))
        if (name, expr) not in UNRESOLVED_ALLOWED:
            raise AssertionError(
                f"{name}:{lineno} 读取的仓库路径静态解析不出来：{expr}。"
                "请在 repo_rel_paths 里支持该写法，或在 UNRESOLVED_ALLOWED 登记理由。"
            )
        if count != 1:
            # 登记表按（文件, 表达式）做键：同一个文件里再写一行同形表达式会被顺带放行
            raise AssertionError(f"{name}:{lineno} 同一处不可解析的读取出现 {count} 次：{expr}。多出的行必须单独说明。")
    stale = set(UNRESOLVED_ALLOWED) - set(counts)
    if stale:
        raise AssertionError("UNRESOLVED_ALLOWED 里这些登记已不再命中，删掉：" +
                             "；".join(f"{name} {expr}" for name, expr in sorted(stale)))


class RepoRelPathsTest(unittest.TestCase):
    """扫描器自身的用例：仓库文件读取的解析规则写死在源码模式上，改规则必须先改这里。"""

    def test_inline_chain(self):
        resolved, unresolved = repo_rel_paths('(ROOT / "docs" / "a.md").read_text(encoding="utf-8")\n')
        self.assertEqual((resolved, unresolved), ({"docs/a.md"}, []))

    def test_module_level_constant_chain(self):
        """模块级常量是最容易漏掉的写法：常量名出现在读取处，字面量在别处。"""
        source = (
            'ROOT = Path(__file__).resolve().parents[2]\n'
            'EXTENSION = ROOT / ".pi" / "extensions" / "hx" / "index.ts"\n'
            'def test_x(self):\n'
            '    EXTENSION.read_text(encoding="utf-8")\n'
        )
        self.assertEqual(repo_rel_paths(source), ({".pi/extensions/hx/index.ts"}, []))

    def test_constant_aliasing_another_constant(self):
        source = (
            'BASE = ROOT / "harness"\n'
            'POLICY_FILE = BASE / "policy.json"\n'
            'core.read_json(POLICY_FILE)\n'
            'core.read_json(ROOT / "AGENTS.md")\n'
        )
        self.assertEqual(repo_rel_paths(source), ({"harness/policy.json", "AGENTS.md"}, []))

    def test_file_relative_path_counts_as_repo_path(self):
        """`Path(__file__)` 链也要解析：fixtures 目录一旦挪出 harness/ 就会漏掉 harness 域。"""
        source = 'FIXTURE = Path(__file__).resolve().parent / "fixtures" / "x.jsonl"\nFIXTURE.read_text()\n'
        self.assertEqual(repo_rel_paths(source), ({"harness/tests/fixtures/x.jsonl"}, []))

    def test_file_relative_parents_index_is_counted_from_the_file(self):
        """`parents[N]` 的 N 从本文件算起：少算一层会把仓库根配置误判成 harness/tests 下的文件。"""
        cases = {
            "parents[0]": "harness/tests/x.ts",
            "parents[1]": "harness/x.ts",
            "parent.parent": "harness/x.ts",
            "parents[2]": "x.ts",
            "parent.parent.parent": "x.ts",
        }
        for expr, expected in cases.items():
            with self.subTest(expr=expr):
                source = f'(Path(__file__).resolve().{expr} / "x.ts").read_text(encoding="utf-8")\n'
                self.assertEqual(repo_rel_paths(source), ({expected}, []))

    def test_local_binding_is_resolved_not_dropped(self):
        """函数体内的局部绑定同样要还原：只在模块级收集等于把这种写法继续静默跳过。"""
        source = (
            'def test_x(self):\n'
            '    sample = ROOT / "harness" / "fixtures" / "a.jsonl"\n'
            '    sample.read_text(encoding="utf-8")\n'
        )
        self.assertEqual(repo_rel_paths(source), ({"harness/fixtures/a.jsonl"}, []))

    def test_conflicting_bindings_of_one_name_are_reported(self):
        """同名两处绑到不同文件时不能随手挑一个：挑错就会把另一个文件的改动判成无需跑 harness。"""
        source = (
            'A = ROOT / "docs" / "one.md"\n'
            'def f():\n'
            '    A = ROOT / "docs" / "two.md"\n'
            '    A.read_text()\n'
        )
        resolved, unresolved = repo_rel_paths(source)
        self.assertEqual(resolved, set())
        self.assertEqual([expr for _line, expr in unresolved], ["A"])

    def test_unresolvable_root_chain_is_reported(self):
        """不可静态求值的腿（下标、形参）必须报出来，由调用方决定放行还是失败。"""
        for expr in ('(ROOT / POLICY["tests"]["waivers"]).read_text()', "(ROOT / rel).read_text()"):
            with self.subTest(expr=expr):
                resolved, unresolved = repo_rel_paths(expr + "\n")
                self.assertEqual(resolved, set())
                self.assertEqual(len(unresolved), 1)
                self.assertIn("ROOT", unresolved[0][1])

    def test_non_repo_paths_are_ignored(self):
        """临时仓库、文件句柄、目录遍历都不是仓库路径，报出来只会制造噪音。"""
        source = (
            '(repo / "docs" / "README.md").read_text()\n'
            'path.read_text()\n'
            'test_file.read_text()\n'
            'f.read_text()\n'
        )
        self.assertEqual(repo_rel_paths(source), (set(), []))

    def test_unregistered_unresolved_read_fails_the_guard(self):
        _resolved, unresolved = repo_rel_paths('(ROOT / POLICY["x"]).read_text()\n', "test_unknown.py")
        with self.assertRaises(AssertionError) as ctx:
            assert_no_unresolved([("test_unknown.py", line, expr) for line, expr in unresolved])
        self.assertIn("UNRESOLVED_ALLOWED", str(ctx.exception))

    def test_allowlist_entries_must_hit_exactly_once(self):
        """登记项过期或同一表达式多出一行，都必须让守卫失败，否则放行范围会随时间悄悄变宽。"""
        key = next(iter(UNRESOLVED_ALLOWED))
        with self.assertRaises(AssertionError) as stale:
            assert_no_unresolved([])
        self.assertIn("已不再命中", str(stale.exception))

        twice = [(key[0], 10, key[1]), (key[0], 42, key[1])]
        others = [(name, 1, expr) for (name, expr) in UNRESOLVED_ALLOWED if (name, expr) != key]
        with self.assertRaises(AssertionError) as dup:
            assert_no_unresolved(twice + others)
        self.assertIn("出现 2 次", str(dup.exception))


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

    def test_tsconfigs_read_by_harness_tests_run_both_domains(self):
        """tsconfig 覆盖守卫直接读这几个配置：只跑前端域会漏掉守卫自身的回归。"""
        for path in ("tsconfig.json", "tsconfig.node.json", "tsconfig.pi.json", "tsconfig.e2e.json"):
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
        unresolved_all: list[tuple[str, int, str]] = []

        for test_file in sorted((ROOT / "harness" / "tests").glob("test_*.py")):
            if test_file.name == "test_ci_scope.py":
                continue  # 本文件断言的是分类器本身，跳过以免自指
            resolved, unresolved = repo_rel_paths(test_file.read_text(encoding="utf-8"), test_file.name)
            checked_paths |= resolved
            unresolved_all += [(test_file.name, line, expr) for line, expr in unresolved]
        assert_no_unresolved(unresolved_all)

        # 确认扫描器确实抓到了已知跨目录被测文件（防止 AST 模式失效导致空转通过）
        for expected in ("AGENTS.md", ".gitignore", "Cargo.toml", "docs/runbooks/multi-agent.md", ".githooks/pre-push",
                         ".pi/extensions/hx/index.ts"):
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
