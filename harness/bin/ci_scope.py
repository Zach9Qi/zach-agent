#!/usr/bin/env python3
"""CI 与本地门禁（hx gate）变更范围判定：按改动路径决定跳过哪些无关语言栈检查，未知路径或空变更一律全量。"""
from __future__ import annotations

import argparse
import fnmatch
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from lib import core  # noqa: E402

OUTPUT_KEYS = ("frontend", "e2e", "rust", "harness", "ipc-contract")
FULL_SCOPE = {k: True for k in OUTPUT_KEYS}
_ZERO_SHA = "0" * 40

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

FRONTEND_PREFIXES = ("src/", "public/")
# 仅影响前端单测/构建，不驱动 Playwright 浏览器运行态（含 scripts/ 下 Node/Bun TS/JS 工具、e2e-tauri/ 真窗 Smoke 脚本、JSON 覆写清单及 design-tokens.test.ts 直读的设计规范文档）。
FRONTEND_UNIT_ONLY_PREFIXES = ("e2e-tauri/",)
FRONTEND_UNIT_ONLY_FILES = frozenset({
    "vitest.config.ts",
    "vitest.tauri-e2e.config.ts",
    "tsconfig.json",
    "tsconfig.tauri-e2e.json",
    "src/test/setup.ts",
    "docs/design/tokens.md",
    "docs/design/anti-patterns.md",
    "docs/design/README.md",
})
FRONTEND_UNIT_ONLY_GLOBS = (
    "vitest.config.*",
    "eslint.config.*",
    "scripts/*.ts",
    "scripts/*.mts",
    "scripts/*.cts",
    "scripts/*.js",
    "scripts/*.mjs",
    "scripts/*.cjs",
    "scripts/*.json",
)
# 仅影响 Playwright E2E，不需要重跑 Vitest 全量单测（e2e/tauri-mock.ts 与 e2e/screenshot.ts 除外，受单测或构建共享）。
E2E_ONLY_PREFIXES = ("e2e/",)
E2E_ONLY_FILES = frozenset({"tsconfig.e2e.json"})
E2E_ONLY_GLOBS = ("playwright.config.*",)

BOTH_FE_E2E_FILES = frozenset({
    "e2e/tauri-mock.ts",
    "e2e/screenshot.ts",
    "index.html",
    "bunfig.toml",
})
BOTH_FE_E2E_GLOBS = (
    "vite.config.*",
    "postcss.config.*",
    "tailwind.config.*",
)
BOTH_FE_E2E_PREFIXES = ("public/",)

RUST_PREFIXES = ("crates/", "src-tauri/", ".cargo/")
RUST_FILES = frozenset({
    "Cargo.toml",
    "Cargo.lock",
    "rustfmt.toml",
    "rust-toolchain",
    "rust-toolchain.toml",
})

# 同时影响壳层构建、前端与 E2E 的配置、设计基线样式（src-tauri/tests/config_contract.rs 读取 --surface-sidebar）及跨端共享黄金契约夹具。
BOTH_FE_RS_FILES = frozenset({"src-tauri/tauri.conf.json", "src/styles.css"})
BOTH_FE_RS_PREFIXES = ("src/test/fixtures/",)
# 后端 IPC DTO、共享内核序列化类型与服务商预设/目录定义变更须同时触发前端单测
# （覆盖 ipc-golden-contract 与 scripts/sync-model-catalog 跨端契约校验），无需重跑 Playwright E2E。
BOTH_RS_FE_UNIT_PREFIXES = (
    "crates/runtime-dto/src/",
    "crates/agent-core/src/",
)
BOTH_RS_FE_UNIT_FILES = frozenset({
    "crates/runtime-config/src/provider_presets.rs",
    "crates/runtime-config/src/model_catalog.rs",
})
# 本地 ESLint 插件、.pi/extensions/ TS 扩展、架构棘轮基线、条件测试守卫与 node tsconfig 同时受前端单测与 harness 约束（不触发 E2E）。
BOTH_FE_HARNESS_PREFIXES = ("harness/eslint/", ".pi/extensions/")
BOTH_FE_HARNESS_FILES = frozenset({
    "tsconfig.node.json",
    "harness/arch-baseline.json",
    "src/test/conditional-test-guard.ts",
})
# vite.config.ts、package.json、bun.lock 同时影响前端、E2E 与 harness 测试。
BOTH_FE_E2E_HARNESS_FILES = frozenset({
    "vite.config.ts",
    "package.json",
    "bun.lock",
})
# 根 Cargo.toml 与 clippy.toml 同时受 Rust 构建与 harness 自测约束。
BOTH_RS_HARNESS_FILES = frozenset({"Cargo.toml", "clippy.toml"})

# 跨端 IPC TS 契约（ts-rs 代理等价测试 + Clippy + bun run ipc:check）必触发路径（ADR-0029 第 3 节）。
IPC_CONTRACT_FILES = frozenset({
    "Cargo.toml",
    "Cargo.lock",
    ".cargo/config.toml",
    "scripts/sync-ipc-types.ts",
    "package.json",
})
IPC_CONTRACT_PREFIXES = (
    "crates/runtime-dto/",
    "crates/agent-core/src/",
    "src/types/ipc-",
)

HARNESS_PREFIXES = ("harness/", ".githooks/", ".claude/", ".agents/", ".pi/", ".github/")
HARNESS_FILES = frozenset({"AGENTS.md", "CLAUDE.md", ".gitignore"})

# 本地 hx gate 定向 E2E 提醒与 PR CI E2E 精准触发白名单：
# 仅命中浏览器几何/布局/滚动/样式/顶层壳层路径时在 PR CI 运行 Playwright E2E，常规业务逻辑/文案/单测只跑 Vitest。
E2E_HINT_ORDER = (
    "e2e/smoke.spec.ts",
    "e2e/step-timeline.spec.ts",
    "e2e/step-timeline-live.spec.ts",
    "e2e/chat-scroll.spec.ts",
)
E2E_SMOKE_FILES = frozenset({
    "src/app/App.tsx",
    "src/features/window-chrome/TitleBar.tsx",
    "src/features/window-chrome/Sidebar.tsx",
    "src/features/window-chrome/use-window-maximized.ts",
    "src/features/settings/SettingsView.tsx",
    "src/styles.css",
})
E2E_SMOKE_PREFIXES = ("src/features/right-pane/", "src/features/window-chrome/", "src/styles/")
E2E_TIMELINE_PREFIXES = ("src/features/chat/timeline/",)
E2E_CHAT_SCROLL_FILES = frozenset({
    "src/app/App.tsx",
    "src/styles.css",
    "src/features/chat/ChatWorkspace.tsx",
    "src/features/chat/message/ChatMessageList.tsx",
    "src/features/chat/timeline/tool-details.tsx",
    "src/features/chat/timeline/code-surface.tsx",
    "src/features/chat/timeline/responsive-diff-view.tsx",
    "src/lib/ui/use-stick-to-bottom.ts",
    "src/lib/ui/scrollbar-activity.ts",
})
E2E_CHAT_SCROLL_PREFIXES = ("src/styles/", "src/features/chat/message/")
E2E_TRIGGER_FILES = E2E_SMOKE_FILES | E2E_CHAT_SCROLL_FILES
E2E_TRIGGER_PREFIXES = E2E_SMOKE_PREFIXES + E2E_TIMELINE_PREFIXES + E2E_CHAT_SCROLL_PREFIXES


def _normalize(path: str) -> str:
    s = path.strip().replace("\\", "/")
    while s.startswith("./"):
        s = s[2:]
    return s


def _matches_any_glob(path: str, globs: tuple[str, ...]) -> bool:
    return any(fnmatch.fnmatch(path, pat) for pat in globs)


def _is_frontend_unit_test(path: str) -> bool:
    """src/ 下的 *.test.* 单测文件不被 Playwright E2E 引用，改动时跳过 E2E。"""
    return path.startswith("src/") and ".test." in path.rsplit("/", 1)[-1]


def _is_non_runtime_src(path: str) -> bool:
    name = path.rsplit("/", 1)[-1]
    return ".test." in name or ".spec." in name or path.startswith("src/test/") or "/tests/" in path


def recommended_e2e_specs(paths: list[str]) -> list[str]:
    """根据变更路径推荐推 PR 前需本地补跑的定向 Playwright E2E 文件（有序、去重）。"""
    needed: set[str] = set()
    for raw in paths:
        if not raw or not raw.strip():
            continue
        p = _normalize(raw)
        if _is_non_runtime_src(p):
            continue
        if p in E2E_SMOKE_FILES or p.startswith(E2E_SMOKE_PREFIXES):
            needed.add("e2e/smoke.spec.ts")
        if p.startswith(E2E_TIMELINE_PREFIXES):
            needed.add("e2e/step-timeline.spec.ts")
            needed.add("e2e/step-timeline-live.spec.ts")
        if p in E2E_CHAT_SCROLL_FILES or p.startswith(E2E_CHAT_SCROLL_PREFIXES):
            needed.add("e2e/chat-scroll.spec.ts")
    return [spec for spec in E2E_HINT_ORDER if spec in needed]


def classify_paths(paths: list[str]) -> dict[str, bool]:
    """根据变更文件路径列表决定启用哪些域检查；空列表或含未知路径一律全量。"""
    cleaned = [_normalize(p) for p in paths if p and p.strip()]
    if not cleaned:
        return dict(FULL_SCOPE)

    scope = {k: False for k in OUTPUT_KEYS}
    for p in cleaned:
        if p in FORCE_FULL_FILES or p.startswith(FORCE_FULL_PREFIXES):
            return dict(FULL_SCOPE)
        if p in IPC_CONTRACT_FILES or p.startswith(IPC_CONTRACT_PREFIXES):
            scope["ipc-contract"] = True
        if p in BOTH_FE_RS_FILES or p.startswith(BOTH_FE_RS_PREFIXES):
            scope["frontend"] = True
            scope["e2e"] = True
            scope["rust"] = True
            continue
        if p in BOTH_RS_FE_UNIT_FILES or p.startswith(BOTH_RS_FE_UNIT_PREFIXES):
            scope["frontend"] = True
            scope["rust"] = True
            continue
        if p in BOTH_FE_E2E_HARNESS_FILES:
            scope["frontend"] = True
            scope["e2e"] = True
            scope["harness"] = True
            continue
        if p in BOTH_FE_HARNESS_FILES or p.startswith(BOTH_FE_HARNESS_PREFIXES):
            scope["frontend"] = True
            scope["harness"] = True
            continue
        if p in BOTH_RS_HARNESS_FILES:
            scope["rust"] = True
            scope["harness"] = True
            continue
        if p in BOTH_FE_E2E_FILES or p.startswith(BOTH_FE_E2E_PREFIXES) or _matches_any_glob(p, BOTH_FE_E2E_GLOBS):
            scope["frontend"] = True
            scope["e2e"] = True
            continue
        if p in E2E_ONLY_FILES or p.startswith(E2E_ONLY_PREFIXES) or _matches_any_glob(p, E2E_ONLY_GLOBS):
            scope["e2e"] = True
            continue
        if (
            p in FRONTEND_UNIT_ONLY_FILES
            or p.startswith(FRONTEND_UNIT_ONLY_PREFIXES)
            or _matches_any_glob(p, FRONTEND_UNIT_ONLY_GLOBS)
            or _is_frontend_unit_test(p)
        ):
            scope["frontend"] = True
            continue
        matched = False
        if p.startswith(FRONTEND_PREFIXES):
            scope["frontend"] = True
            if (not _is_non_runtime_src(p)) and (p in E2E_TRIGGER_FILES or p.startswith(E2E_TRIGGER_PREFIXES)):
                scope["e2e"] = True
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


def _is_valid_commit(ref: str | None) -> bool:
    if not ref or ref == _ZERO_SHA or ref == core.EMPTY_TREE:
        return False
    known, sha = core._resolve_ref_fast(ref)
    if known:
        return sha is not None
    return core.git("cat-file", "-e", f"{ref}^{{commit}}").returncode == 0


def changed_paths(base: str | None = None) -> list[str]:
    ref = base or core.base_ref()
    if not _is_valid_commit(ref):
        return []
    res = core.git("diff", "--name-only", "--no-renames", f"{ref}..HEAD")
    if res.returncode != 0:
        return []
    return [line for line in res.stdout.splitlines() if line.strip()]


def resolve_scope(event: str, base: str | None = None, paths: list[str] | None = None) -> dict[str, bool]:
    if event == "pull_request":
        files = changed_paths(base) if paths is None else paths
        return classify_paths(files)
    if event == "push":
        if paths is not None:
            return classify_paths(paths)
        if not base:
            return dict(FULL_SCOPE)
        return classify_paths(changed_paths(base))
    return dict(FULL_SCOPE)


def main(argv: list[str] | None = None) -> int:
    core.setup_stdio()
    parser = argparse.ArgumentParser(description="计算 CI 变更检查范围（本地门禁见 hx gate）")
    parser.add_argument("--event", required=True, help="GitHub 事件名（如 pull_request / push）")
    parser.add_argument("--base", help="比较基线引用，默认取 HX_BASE / origin/main 的 merge-base")
    parser.add_argument("--paths", nargs="*", help="直接传入变更路径列表（用于测试）")
    parser.add_argument("--github-output", help="写入 GITHUB_OUTPUT 文件路径")
    args = parser.parse_args(argv)

    scope = resolve_scope(event=args.event, base=args.base, paths=args.paths)
    lines = [f"{k}={'true' if scope[k] else 'false'}" for k in OUTPUT_KEYS]
    if args.github_output:
        with Path(args.github_output).open("a", encoding="utf-8", newline="\n") as fh:
            fh.write("\n".join(lines) + "\n")
    print("ci-scope: " + ", ".join(lines))
    return 0


if __name__ == "__main__":
    sys.exit(main())
