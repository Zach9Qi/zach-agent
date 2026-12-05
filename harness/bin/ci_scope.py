#!/usr/bin/env python3
"""CI 与本地门禁变更范围判定：按改动路径决定跳过哪些无关语言栈检查，未知路径或空变更一律全量。"""
from __future__ import annotations

import argparse
import fnmatch
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from lib import core  # noqa: E402

FULL_SCOPE = {"frontend": True, "rust": True, "harness": True}

# 改动这些文件必须全量跑，避免 CI 逻辑或自身分类出错时漏检。
FORCE_FULL_PREFIXES = (".github/workflows/",)
FORCE_FULL_FILES = frozenset({"harness/bin/ci_scope.py"})

DOCS_ONLY_PREFIXES = ("docs/",)
DOCS_ONLY_FILES = frozenset({
    "README.md",
    "CHANGELOG.md",
    ".editorconfig",
})
DOCS_ONLY_GLOBS = ("LICENSE*",)

FRONTEND_PREFIXES = ("src/", "e2e/", "public/")
FRONTEND_FILES = frozenset({
    "index.html",
    "package.json",
    "bun.lock",
    "bunfig.toml",
})
FRONTEND_GLOBS = (
    "tsconfig*.json",
    "vite.config.*",
    "vitest.config.*",
    "eslint.config.*",
    "playwright.config.*",
    "postcss.config.*",
    "tailwind.config.*",
)

RUST_PREFIXES = ("crates/", "src-tauri/", ".cargo/")
RUST_FILES = frozenset({
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain",
    "rust-toolchain.toml",
})

# 同时影响壳层构建与前端窗口/端口集成的配置。
BOTH_FE_RS_FILES = frozenset({"src-tauri/tauri.conf.json"})
# 本地 ESLint 插件直接被 eslint.config.js 导入；pi 扩展是 TypeScript，需要前端工具链做 lint 与 typecheck。
# 两者都同时影响前端域与 harness 域。
BOTH_FE_HARNESS_PREFIXES = ("harness/eslint/", ".pi/")
# 被 harness/tests 直接读取断言的前端侧配置（tsconfig 覆盖守卫读全部 tsconfig）：改了它们必须连同 harness 测试一起跑。
BOTH_FE_HARNESS_FILES = frozenset({"vite.config.ts", "tsconfig.json", "tsconfig.node.json",
                                   "tsconfig.e2e.json", "tsconfig.pi.json"})
# 根 Cargo.toml 同时受 Rust 构建与 NativeGatesTest（workspace 通配成员守卫）约束。
BOTH_RS_HARNESS_FILES = frozenset({"Cargo.toml"})

HARNESS_PREFIXES = ("harness/", ".githooks/", ".claude/", ".agents/", ".github/")
HARNESS_FILES = frozenset({
    "AGENTS.md",
    "CLAUDE.md",
    ".gitignore",
    "docs/runbooks/multi-agent.md",
    # harness/tests/test_cli_parity.py 断言人类手册“改 harness 本身”一节的清单
    "docs/runbooks/human-guide.md",
    # harness/tests/test_cli_parity.py 断言该 ADR 的合并授权表述
    "docs/architecture/adr/0004-harness-slimming.md",
})


def _normalize(path: str) -> str:
    s = path.strip().replace("\\", "/")
    while s.startswith("./"):
        s = s[2:]
    return s


def _matches_any_glob(path: str, globs: tuple[str, ...]) -> bool:
    return any(fnmatch.fnmatch(path, pat) for pat in globs)


def classify_paths(paths: list[str]) -> dict[str, bool]:
    """根据变更文件路径列表决定启用哪些域检查；空列表或含未知路径一律全量。"""
    cleaned = [_normalize(p) for p in paths if p and p.strip()]
    if not cleaned:
        return dict(FULL_SCOPE)

    scope = {"frontend": False, "rust": False, "harness": False}
    for p in cleaned:
        if p in FORCE_FULL_FILES or p.startswith(FORCE_FULL_PREFIXES):
            return dict(FULL_SCOPE)
        if p in BOTH_FE_RS_FILES:
            scope["frontend"] = True
            scope["rust"] = True
            continue
        if p.startswith(BOTH_FE_HARNESS_PREFIXES):
            scope["frontend"] = True
            scope["harness"] = True
            continue
        if p in BOTH_FE_HARNESS_FILES:
            scope["frontend"] = True
            scope["harness"] = True
            continue
        if p in BOTH_RS_HARNESS_FILES:
            scope["rust"] = True
            scope["harness"] = True
            continue
        matched = False
        if p in FRONTEND_FILES or p.startswith(FRONTEND_PREFIXES) or _matches_any_glob(p, FRONTEND_GLOBS):
            scope["frontend"] = True
            matched = True
        if p in RUST_FILES or p.startswith(RUST_PREFIXES):
            scope["rust"] = True
            matched = True
        if p in HARNESS_FILES or p.startswith(HARNESS_PREFIXES):
            scope["harness"] = True
            matched = True
        if p in DOCS_ONLY_FILES or p.startswith(DOCS_ONLY_PREFIXES) or _matches_any_glob(p, DOCS_ONLY_GLOBS):
            matched = True
        if not matched:
            return dict(FULL_SCOPE)
    return scope


def changed_paths(base: str | None = None) -> list[str]:
    ref = base or core.base_ref()
    if not ref or ref == core.EMPTY_TREE:
        return []
    res = core.git("diff", "--name-only", f"{ref}..HEAD")
    if res.returncode != 0:
        return []
    return [line for line in res.stdout.splitlines() if line.strip()]


def staged_paths() -> list[str]:
    res = core.git("diff", "--cached", "--name-only")
    if res.returncode != 0:
        return []
    return [line for line in res.stdout.splitlines() if line.strip()]


def resolve_scope(event: str, base: str | None = None, paths: list[str] | None = None) -> dict[str, bool]:
    if event != "pull_request":
        return dict(FULL_SCOPE)
    files = changed_paths(base) if paths is None else paths
    return classify_paths(files)


def resolve_local_scope(mode: str, base: str | None = None, paths: list[str] | None = None) -> dict[str, bool]:
    if paths is not None:
        return classify_paths(paths)
    if mode == "staged":
        return classify_paths(staged_paths())
    if mode == "branch":
        return classify_paths(changed_paths(base))
    return dict(FULL_SCOPE)


def main(argv: list[str] | None = None) -> int:
    core.setup_stdio()
    parser = argparse.ArgumentParser(description="计算 CI 与本地门禁变更检查范围")
    src = parser.add_mutually_exclusive_group(required=True)
    src.add_argument("--event", help="GitHub 事件名（如 pull_request / push）")
    src.add_argument("--mode", choices=["staged", "branch"], help="本地 git 钩子模式（staged=暂存区，branch=相对基线分支）")
    parser.add_argument("--base", help="比较基线引用，默认取 HX_BASE / origin/main 的 merge-base")
    parser.add_argument("--paths", nargs="*", help="直接传入变更路径列表（用于测试）")
    parser.add_argument("--github-output", help="写入 GITHUB_OUTPUT 文件路径")
    parser.add_argument("--format", choices=["human", "shell"], default="human", help="标准输出格式")
    args = parser.parse_args(argv)

    if args.event is not None:
        scope = resolve_scope(event=args.event, base=args.base, paths=args.paths)
    else:
        scope = resolve_local_scope(mode=args.mode, base=args.base, paths=args.paths)

    lines = [f"{k}={'true' if scope[k] else 'false'}" for k in ("frontend", "rust", "harness")]
    if args.github_output:
        with Path(args.github_output).open("a", encoding="utf-8", newline="\n") as fh:
            fh.write("\n".join(lines) + "\n")
    if args.format == "shell":
        # 强制 LF 行尾，避免 Windows 上 CRLF 导致 POSIX /bin/sh case 匹配失效
        try:
            sys.stdout.reconfigure(newline="\n")
        except (AttributeError, ValueError):
            pass
        sys.stdout.write("\n".join(lines) + "\n")
    else:
        print("ci-scope: " + ", ".join(lines))
    return 0


if __name__ == "__main__":
    sys.exit(main())
