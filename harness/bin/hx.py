#!/usr/bin/env python3
"""hx：仓库自带的小工具集，给 git 钩子、CI 和代理用。不维护仓库内状态文件。

  hx check slop|tests|docs|arch|pr-size  机械检查（pre-commit / CI 调用）
  hx check commit-msg --file F      检查单条提交信息（commit-msg 钩子调用）
  hx check commits [--range R]      检查分支上的全部提交信息（CI 调用）
  hx gate [--base REF] [--no-wait]  唯一的本地门禁：按变更域跑检查（静态并行、重型跨 worktree 互斥串行）
  hx gate --staged --fast           按暂存域只跑 lint/typecheck/rs-fmt 与秒级检查（pre-commit 调用）
  hx sync-agents [--check]          从 harness/agents/ 生成 .claude/agents、.agents/agents 与 .pi/agents
  hx setup                          设置 core.hooksPath=.githooks、同步子代理并热启动 linked worktree 依赖
"""
from __future__ import annotations

import argparse
import contextlib
from concurrent.futures import ThreadPoolExecutor
from functools import lru_cache
import hashlib
import os
import shutil
import subprocess
import sys
import tempfile
import threading
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import ci_scope  # noqa: E402
from lib import checks, core  # noqa: E402
from lib.core import HxError  # noqa: E402

GEN_NOTE = "<!-- 由 `hx sync-agents` 从 harness/agents/ 生成，不要手改。 -->\n\n"


# ---------- 子代理同步 ----------

def _q(s: str) -> str:
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"') + '"'


def render_agents() -> dict[Path, str]:
    roles = core.read_json(core.HARNESS / "agents" / "roles.json")
    out = {}
    for name, spec in roles.items():
        body = (core.HARNESS / "agents" / f"{name}.md").read_text(encoding="utf-8")
        c = spec.get("claude")  # 为空表示 Claude 侧用内置角色，不生成自定义定义
        if c:
            effort = f"effort: {c['effort']}\n" if c.get("effort") else ""
            out[core.ROOT / ".claude" / "agents" / f"{name}.md"] = (
                f"---\nname: {name}\ndescription: {_q(spec['description'])}\ntools: {c['tools']}\nmodel: {c['model']}\n"
                f"{effort}---\n" + GEN_NOTE + body)
        a = spec.get("agy")
        if a:
            tools = "".join(f"  - {x}\n" for x in a["tools"])
            out[core.ROOT / ".agents" / "agents" / f"{name}.md"] = (
                f"---\nname: {name}\ndescription: {_q(spec['description'])}\ntools:\n{tools}"
                f"model: {a['model']}\nsubagent: true\nmainAgent: {str(a.get('mainAgent', False)).lower()}\n"
                f"commandExecutionPolicy: {a.get('commandExecutionPolicy', 'sandbox')}\n---\n"
                + GEN_NOTE + body)
        p = spec.get("pi")
        if p:
            model = f"model: {p['model']}\n" if p.get("model") else ""
            thinking = f"thinking: {p['thinking']}\n" if p.get("thinking") else ""
            out[core.ROOT / ".pi" / "agents" / f"{name}.md"] = (
                f"---\nname: {name}\ndescription: {_q(spec['description'])}\ntools: {p['tools']}\n"
                f"{model}{thinking}---\n" + GEN_NOTE + body)
    return out


def _orphan_generated(expected: dict[Path, str]) -> list[Path]:
    """生成目录里带生成标记、却已不在 roles.json 中的文件（角色被删或改为内置后遗留）。"""
    found = []
    for d in (core.ROOT / ".claude" / "agents", core.ROOT / ".agents" / "agents", core.ROOT / ".pi" / "agents"):
        for p in sorted(d.glob("*.md")) if d.is_dir() else []:
            if p not in expected and GEN_NOTE.strip() in p.read_text(encoding="utf-8", errors="replace"):
                found.append(p)
    return found


def cmd_sync_agents(check: bool) -> int:
    stale = []
    expected = render_agents()
    for path, content in expected.items():
        cur = path.read_text(encoding="utf-8") if path.exists() else None
        if cur != content:
            stale.append(path.relative_to(core.ROOT).as_posix())
            if not check:
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(content, encoding="utf-8", newline="\n")
    for path in _orphan_generated(expected):
        stale.append(path.relative_to(core.ROOT).as_posix())
        if not check:
            path.unlink()
    if check and stale:
        print("子代理定义与 harness/agents/ 不一致：" + ", ".join(stale) + "。运行 `hx sync-agents`。")
        return 1
    print("已同步：" + (", ".join(stale) if stale else "无变化"))
    return 0


# ---------- 检查 ----------

def cmd_check(args) -> int:
    policy = core.load_policy()
    if args.what == "docs":
        errors, warns = checks.check_docs(policy)
        for w in warns:
            print(f"提醒：{w}")
    elif args.what == "slop":
        errors = checks.check_slop(policy, all_files=args.all)
    elif args.what == "tests":
        errors, warns = checks.check_tests(policy)
        for w in warns:
            print(f"提醒：{w}")
    elif args.what == "arch":
        errors, warns = checks.check_arch(policy)
        for w in warns:
            print(f"提醒：{w}")
    elif args.what == "pr-size":
        warns = checks.check_pr_size(policy)
        for w in warns:
            print(f"提醒：{w}")
        if not warns:
            print("check pr-size：通过")
        return 0
    elif args.what == "commit-msg":
        if not args.file:
            raise HxError("check commit-msg 需要 --file")
        errors = checks.check_commit_msg(Path(args.file).read_text(encoding="utf-8"))
    else:  # commits
        rng = args.range or f"{core.base_ref()}..HEAD"
        raw = core.git("log", "--no-merges", "--format=%H%x1f%B%x1e", rng).stdout
        errors = []
        for rec in filter(None, (r.strip() for r in raw.split("\x1e"))):
            sha, _, msg = rec.partition("\x1f")
            errors += [f"{sha[:8]}: {e}" for e in checks.check_commit_msg(msg)]
    for e in errors:
        print(e)
    if not errors:
        print(f"check {args.what}：通过")
    return 1 if errors else 0


# git 钩子会注入这些仓库定位变量；传给子进程会让 harness 自测里的临时 git 夹具指回外层仓库
_GIT_HOOK_ENV = ("GIT_DIR", "GIT_WORK_TREE", "GIT_IMPLICIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR",
                 "GIT_OBJECT_DIRECTORY", "GIT_ALTERNATE_OBJECT_DIRECTORIES", "GIT_PREFIX", "GIT_SUPER_PREFIX")


def _tool_env() -> dict[str, str]:
    return {k: v for k, v in os.environ.items() if k not in _GIT_HOOK_ENV}


def _alt_target_dir(root: Path) -> Path:
    """按 worktree 绝对路径哈希分配独立回退 target 目录，避免多 worktree 争抢同一 .cargo-lock。"""
    digest = hashlib.sha256(os.path.normcase(str(root.resolve())).encode("utf-8")).hexdigest()[:8]
    return Path(tempfile.gettempdir()) / f"zach-agent-alt-target-{digest}"


def _cargo_env(*, is_windows: bool | None = None) -> tuple[dict[str, str], Path | None]:
    """构建 Cargo 运行环境：本机存在 sccache 时自动复用缓存；Windows exe 被占时按 worktree 隔离回退目录。"""
    env = _tool_env()
    if "RUSTC_WRAPPER" not in env:
        sccache = shutil.which("sccache", path=env.get("PATH", ""))
        if sccache:
            env["RUSTC_WRAPPER"] = sccache
    win = (os.name == "nt") if is_windows is None else is_windows
    if not win or env.get("CARGO_TARGET_DIR"):
        return env, None
    exe = core.ROOT / "target" / "debug" / "zach-agent.exe"
    if not exe.is_file():
        return env, None
    try:
        with exe.open("r+b"):
            return env, None
    except PermissionError:
        alt = _alt_target_dir(core.ROOT)
        env["CARGO_TARGET_DIR"] = str(alt)
        return env, alt
    except OSError:
        return env, None


def _head_branch_fast(git_dir: Path) -> str:
    try:
        text = (git_dir / "HEAD").read_text(encoding="utf-8", errors="replace").strip()
    except OSError:
        return "HEAD"
    return text[len("ref: refs/heads/"):] if text.startswith("ref: refs/heads/") else "HEAD"


_HEAVY_LOCK_ENV = "HX_HEAVY_LOCK_HELD"


@contextlib.contextmanager
def _heavy_gate_lock(*, no_wait: bool = False):
    dirs = core.worktree_dirs(core.ROOT, ignore_git_env=True)
    if dirs is None or not dirs[2].is_dir():
        yield
        return
    _, git_dir, cdir = dirs
    lock_path = (cdir / "hx-heavy.lock").resolve()
    lock_key = os.path.normcase(str(lock_path))
    if os.environ.get(_HEAVY_LOCK_ENV) == lock_key:
        yield
        return
    owner = f"{_head_branch_fast(git_dir)} pid={os.getpid()} root={core.ROOT.name}"
    with core.file_lock(
        lock_path,
        owner,
        no_wait=no_wait,
        on_wait=lambda holder: print(f"[gate] 等待其他 worktree 释放重算槽（持有者：{holder}）...", flush=True),
    ):
        prev = os.environ.get(_HEAVY_LOCK_ENV)
        os.environ[_HEAVY_LOCK_ENV] = lock_key
        try:
            yield
        finally:
            if prev is None:
                os.environ.pop(_HEAVY_LOCK_ENV, None)
            else:
                os.environ[_HEAVY_LOCK_ENV] = prev


_PRINT_LOCK = threading.Lock()


@lru_cache(maxsize=32)
def _resolve_exe(name: str, path_env: str) -> str:
    return shutil.which(name, path=path_env) or name


def _run_gate_cmd(name: str, cmd: list[str], *, env: dict[str, str] | None = None) -> bool:
    run_env = _tool_env() if env is None else env
    exe = _resolve_exe(cmd[0], run_env.get("PATH", os.environ.get("PATH", "")))
    res = subprocess.run(
        [exe, *cmd[1:]],
        cwd=core.ROOT, capture_output=True, text=True, encoding="utf-8", errors="replace",
        env=run_env,
    )
    if res.returncode == 0:
        with _PRINT_LOCK:
            print(f"[gate] PASS {name}", flush=True)
        return True
    combined = ((res.stdout or "") + "\n" + (res.stderr or "")).strip().splitlines()
    with _PRINT_LOCK:
        print(f"[gate] FAIL {name} (exit {res.returncode})", flush=True)
        for line in combined[-30:]:
            print("  " + line, flush=True)
    return False


def _staged_paths() -> list[str]:
    r = core.git("diff", "--cached", "--name-only", "--no-renames")
    return [line for line in r.stdout.splitlines() if line.strip()] if r.returncode == 0 else []


_ESLINT_EXTS = (".js", ".jsx", ".mjs", ".cjs", ".ts", ".tsx", ".mts", ".cts")
_ESLINT_IGNORED_PREFIXES = (
    "dist/", "coverage/", "target/", "src-tauri/", "node_modules/",
    "playwright-report/", "test-results/", ".claude/",
)
_FULL_LINT_TRIGGER_FILES = frozenset({
    "package.json",
    "bun.lock",
    "tsconfig.json",
    "harness/arch-baseline.json",
    "src/styles.css",
})
_FULL_LINT_TRIGGER_PREFIXES = ("harness/eslint/", "eslint.config.", "src/styles/")


def _staged_lint_cmd(paths: list[str]) -> list[str] | None:
    """pre-commit（--staged --fast）按暂存文件跑增量 ESLint；空列表或改 ESLint/样式/基线配置时回退全仓。"""
    if not paths:
        return ["bun", "run", "lint"]
    for raw in paths:
        p = raw.strip().replace("\\", "/")
        if p in _FULL_LINT_TRIGGER_FILES or p.startswith(_FULL_LINT_TRIGGER_PREFIXES):
            return ["bun", "run", "lint"]
    targets = [
        p for p in (raw.strip().replace("\\", "/") for raw in paths)
        if p.endswith(_ESLINT_EXTS)
        and not p.startswith(_ESLINT_IGNORED_PREFIXES)
        and (core.ROOT / p).is_file()
    ]
    if not targets:
        return None
    return ["bunx", "eslint", "--max-warnings", "0", *targets]


# (名称, 命令, 是否属于 --fast)；--fast 只留秒级到十秒级的静态检查，测试与 clippy 留给手跑 hx gate / CI
_FRONTEND_STEPS = (
    ("fe-lint", ["bun", "run", "lint"], True),
    ("fe-typecheck", ["bun", "run", "typecheck"], True),
    ("fe-test", ["bun", "run", "test"], False),
)
_RUST_STEPS = (
    ("rs-fmt", ["cargo", "fmt", "--all", "--", "--check"], True),
    # 日常门禁与 PR Clippy 仅检查生产目标（--lib --bins，覆盖 too_many_lines 与 G-12 let_underscore_must_use），
    # 避免对数万行测试目标重复执行 clippy-driver；全目标 --all-targets 由每日定时 CI 巡检兜底。
    ("rs-clippy", ["cargo", "clippy", "--workspace", "--lib", "--bins", "--", "-D", "warnings"], False),
    # 跳过 0 用例的 doc-tests（全仓 19 次空 rustdoc 调用），仅执行 lib/tests/bins。
    ("rs-test", ["cargo", "test", "--workspace", "--lib", "--tests", "--bins"], False),
)
_IPC_CONTRACT_STEPS = (
    ("ipc-dto-test", ["cargo", "test", "-p", "runtime-dto", "--features", "ts-export", "--lib", "--tests"], False),
    (
        "ipc-dto-clippy",
        ["cargo", "clippy", "-p", "runtime-dto", "--lib", "--features", "ts-export", "--", "-D", "warnings"],
        False,
    ),
    ("ipc-check", ["bun", "run", "ipc:check"], False),
)


def cmd_gate(args) -> int:
    # 暂存模式只看暂存区路径；默认看相对基线的全部改动（含工作区与未跟踪文件）。空列表按全量处理
    paths = _staged_paths() if args.staged else sorted(core.changes(args.base).keys())
    scope = ci_scope.classify_paths(paths)
    active = [k for k in ci_scope.OUTPUT_KEYS if scope[k]]
    mode = "暂存区" if args.staged else "分支"
    print(f"[gate] {mode}变更域：" + (", ".join(active) if active else "docs-only"), flush=True)

    # 阶段 1：秒级静态检查（fe-lint / fe-typecheck / rs-fmt）互不争抢多核，按项并行执行以加速 pre-commit 与门禁
    # 阶段 2：重型套件（fe-test / rs-clippy / rs-test / ipc-contract / harness-test）各自吃满多核，串行执行避免 Windows 下 Vitest 5s 超时抖动
    fast_jobs: list[tuple[str, list[str], dict[str, str] | None]] = []
    heavy_jobs: list[tuple[str, list[str], dict[str, str] | None]] = []

    if scope["frontend"] or scope["e2e"]:
        # 只改 e2e/（不含 e2e/tauri-mock.ts）时跳过全量 Vitest UI，但仍跑毫秒级 frontend-hygiene 覆盖 e2e/*.spec.ts 条件注册 AST 守卫
        run_vitest = scope["frontend"] and not args.fast
        for name, cmd, fast in _FRONTEND_STEPS:
            if fast:
                if name == "fe-lint" and args.staged and args.fast:
                    staged_cmd = _staged_lint_cmd(paths)
                    if staged_cmd is not None:
                        fast_jobs.append((name, staged_cmd, None))
                else:
                    fast_jobs.append((name, cmd, None))
            elif run_vitest:
                heavy_jobs.append((name, cmd, None))
        if scope["e2e"] and not scope["frontend"] and not args.fast:
            heavy_jobs.append(
                (
                    "fe-hygiene",
                    ["bunx", "vitest", "run", "--project", "node-guards", "src/test/frontend-hygiene.test.ts"],
                    None,
                )
            )
    cargo_env: dict[str, str] | None = None
    if scope["rust"] or (scope["ipc-contract"] and not args.fast):
        cargo_env, alt_target = _cargo_env()
        if alt_target is not None:
            print(f"[gate] 检测到 target/debug/zach-agent.exe 被占用，自动复用共享构建目录：{alt_target}", flush=True)
    if scope["rust"]:
        for name, cmd, fast in _RUST_STEPS:
            if fast:
                fast_jobs.append((name, cmd, cargo_env))
            elif not args.fast:
                heavy_jobs.append((name, cmd, cargo_env))
    if scope["ipc-contract"] and not args.fast:
        for name, cmd, _fast in _IPC_CONTRACT_STEPS:
            heavy_jobs.append((name, cmd, cargo_env))
    if scope["harness"] and not args.fast:
        heavy_jobs.append(("harness-test", [sys.executable, "-m", "unittest", "discover", "-s", "harness/tests", "-q"], None))
        heavy_jobs.append(("harness-pi-test", ["bun", "run", "test:harness"], None))

    failed: list[str] = []
    if len(fast_jobs) > 1:
        with ThreadPoolExecutor(max_workers=len(fast_jobs)) as pool:
            futures = [(name, pool.submit(_run_gate_cmd, name, cmd, env=env)) for name, cmd, env in fast_jobs]
            for name, fut in futures:
                if not fut.result():
                    failed.append(name)
    elif fast_jobs:
        name, cmd, env = fast_jobs[0]
        if not _run_gate_cmd(name, cmd, env=env):
            failed.append(name)

    if heavy_jobs:
        try:
            with _heavy_gate_lock(no_wait=getattr(args, "no_wait", False)):
                for name, cmd, env in heavy_jobs:
                    if not _run_gate_cmd(name, cmd, env=env):
                        failed.append(name)
        except core.LockBusyError as exc:
            print(f"[gate] 重算槽正被占用（{exc}），按 --no-wait 退出", flush=True)
            return 75

    if scope["harness"] and not args.fast and cmd_sync_agents(True) != 0:
        failed.append("sync-agents")
    prev_base = os.environ.get("HX_BASE")
    if args.base:
        os.environ["HX_BASE"] = args.base
    try:
        for what in ("slop", "tests", "docs", "arch") if args.fast else ("slop", "tests", "docs", "arch", "pr-size"):
            if cmd_check(argparse.Namespace(what=what, all=False, file=None, range=None)) != 0:
                failed.append(what)
    finally:
        if args.base:
            if prev_base is None:
                os.environ.pop("HX_BASE", None)
            else:
                os.environ["HX_BASE"] = prev_base
    if failed:
        print("[gate] 失败：" + ", ".join(failed), flush=True)
        return 1
    print("[gate] 全部通过", flush=True)
    if not args.fast:
        e2e_specs = ci_scope.recommended_e2e_specs(paths)
        if e2e_specs:
            print(
                "[gate] 提醒：本次变更涉及浏览器几何/时间轴/滚动容器，推 PR 前请运行定向 E2E："
                f"bun run test:e2e -- {' '.join(e2e_specs)}",
                flush=True,
            )
    return 0


def _prep_worktree_node_modules() -> None:
    """linked worktree 且 bun.lock 与主检出一致时，秒级联接主检出 node_modules 免重装。"""
    dirs = core.worktree_dirs(core.ROOT, ignore_git_env=True)
    if dirs is None or os.path.normcase(str(dirs[1])) == os.path.normcase(str(dirs[2])):
        return
    wt_root, _, common = dirs
    main_root = common.parent
    if common.name != ".git" or os.path.normcase(str(main_root)) == os.path.normcase(str(wt_root)):
        return
    wt_nm, main_nm = core.ROOT / "node_modules", main_root / "node_modules"
    if wt_nm.exists() or wt_nm.is_symlink() or not main_nm.is_dir():
        return
    wt_lock, main_lock = core.ROOT / "bun.lock", main_root / "bun.lock"
    try:
        if not (wt_lock.is_file() and main_lock.is_file() and wt_lock.read_bytes() == main_lock.read_bytes()):
            print("[setup] 当前 worktree 的 bun.lock 与主检出不一致，请运行 bun install")
            return
        if os.name == "nt":
            if any(ch in str(wt_nm) + str(main_nm) for ch in "&|<>^%\r\n"):
                print("[setup] 提醒：路径含 cmd 特殊字符，跳过联接，请运行 bun install")
                return
            r = subprocess.run(["cmd", "/c", "mklink", "/J", str(wt_nm), str(main_nm)], capture_output=True, text=True)
            if r.returncode != 0 or not wt_nm.exists():
                print("[setup] 提醒：未能自动联接 node_modules，请运行 bun install")
                return
        else:
            os.symlink(main_nm, wt_nm, target_is_directory=True)
        print("[setup] 已联接主检出 node_modules（若本分支修改依赖，请先删除联接再运行 bun install）")
    except OSError:
        print("[setup] 提醒：未能自动联接 node_modules，请运行 bun install")


def cmd_setup() -> int:
    core.git("config", "core.hooksPath", ".githooks")
    for name in ("pre-commit", "commit-msg", "pre-push"):
        p = core.ROOT / ".githooks" / name
        if p.exists():
            p.chmod(0o755)
    print("已设置 core.hooksPath=.githooks")
    _prep_worktree_node_modules()
    return cmd_sync_agents(check=False)


def main(argv: list[str] | None = None) -> int:
    core.setup_stdio()
    p = argparse.ArgumentParser(prog="hx", description="zach-agent 仓库工具")
    sub = p.add_subparsers(dest="cmd", required=True)
    c = sub.add_parser("check")
    c.add_argument("what", choices=["docs", "slop", "tests", "arch", "pr-size", "commit-msg", "commits"])
    c.add_argument("--all", action="store_true")
    c.add_argument("--file")
    c.add_argument("--range")
    gt = sub.add_parser("gate")
    gt.add_argument("--base")
    gt.add_argument("--staged", action="store_true", help="按暂存区路径判定变更域（pre-commit）")
    gt.add_argument("--fast", action="store_true", help="跳过单测、clippy 与 harness 自测")
    gt.add_argument("--no-wait", action="store_true", help="重算槽被其他 worktree 占用时不等待，立即返回 75")
    sa = sub.add_parser("sync-agents")
    sa.add_argument("--check", action="store_true")
    sub.add_parser("setup")
    args = p.parse_args(argv)
    try:
        if args.cmd == "check":
            return cmd_check(args)
        if args.cmd == "gate":
            return cmd_gate(args)
        if args.cmd == "sync-agents":
            return cmd_sync_agents(args.check)
        return cmd_setup()
    except HxError as e:
        print(f"hx: {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
