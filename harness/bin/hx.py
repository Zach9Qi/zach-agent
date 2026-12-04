#!/usr/bin/env python3
"""hx：仓库自带的小工具集，给 git 钩子、CI 和代理用。不维护仓库内状态文件。

  hx check slop|tests|docs|pr-size  机械检查（pre-commit / CI 调用）
  hx check commit-msg --file F      检查单条提交信息（commit-msg 钩子调用）
  hx check commits [--range R]      检查分支上的全部提交信息（CI 调用）
  hx gate [--base REF]              按变更域一键执行本地门禁（替代零散手跑）
  hx sync-specs                     从各 spec frontmatter 同步 docs/specs/README.md 状态
  hx handoff [--full|--all|--path|--prune]  查看当前分支交接简报 / 全文 / 同工作区多分支 / 路径 / 清理旧交接
  hx worktree add|list|remove       管理多会话并行的独立 git worktree
  hx sync-agents [--check]          从 harness/agents/ 生成 .claude/agents 与 .agents/agents
  hx setup                          设置 core.hooksPath=.githooks 并同步子代理
"""
from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import ci_scope  # noqa: E402
from lib import checks, core, handoff, worktree  # noqa: E402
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
        c = spec["claude"]
        effort = f"effort: {c['effort']}\n" if c.get("effort") else ""
        out[core.ROOT / ".claude" / "agents" / f"{name}.md"] = (
            f"---\nname: {name}\ndescription: {_q(spec['description'])}\ntools: {c['tools']}\nmodel: {c['model']}\n"
            f"{effort}---\n" + GEN_NOTE + body)
        a = spec["agy"]
        tools = "".join(f"  - {x}\n" for x in a["tools"])
        out[core.ROOT / ".agents" / "agents" / f"{name}.md"] = (
            f"---\nname: {name}\ndescription: {_q(spec['description'])}\ntools:\n{tools}"
            f"model: {a['model']}\nsubagent: true\nmainAgent: {str(a.get('mainAgent', False)).lower()}\n"
            f"commandExecutionPolicy: {a.get('commandExecutionPolicy', 'sandbox')}\n---\n"
            + GEN_NOTE + body)
    return out


def cmd_sync_agents(check: bool) -> int:
    stale = []
    for path, content in render_agents().items():
        cur = path.read_text(encoding="utf-8") if path.exists() else None
        if cur != content:
            stale.append(path.relative_to(core.ROOT).as_posix())
            if not check:
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(content, encoding="utf-8")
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
        errors = checks.check_tests(policy)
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


def cmd_sync_specs() -> int:
    changed = checks.sync_specs()
    print("已同步任务表：" + (", ".join(changed) if changed else "无变化"))
    return 0


def _cargo_env(*, is_windows: bool | None = None) -> tuple[dict[str, str], Path | None]:
    """Windows 下 target/debug/zach-agent.exe 被运行中的 tauri dev 占用时，自动切到统一临时构建目录复用缓存。"""
    env = dict(os.environ)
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
        alt = Path(tempfile.gettempdir()) / "zach-agent-alt-target"
        env["CARGO_TARGET_DIR"] = str(alt)
        return env, alt
    except OSError:
        return env, None


def _run_gate_cmd(name: str, cmd: list[str], *, env: dict[str, str] | None = None) -> bool:
    exe = shutil.which(cmd[0]) or cmd[0]
    res = subprocess.run(
        [exe, *cmd[1:]],
        cwd=core.ROOT, capture_output=True, text=True, encoding="utf-8", errors="replace", env=env,
    )
    if res.returncode == 0:
        print(f"[gate] PASS {name}", flush=True)
        return True
    print(f"[gate] FAIL {name} (exit {res.returncode})", flush=True)
    combined = ((res.stdout or "") + "\n" + (res.stderr or "")).strip().splitlines()
    for line in combined[-30:]:
        print("  " + line, flush=True)
    return False


def cmd_gate(args) -> int:
    changed_paths = sorted(core.changes(args.base).keys())
    scope = ci_scope.classify_paths(changed_paths)
    active = [k for k in ("frontend", "rust", "harness") if scope[k]]
    print("[gate] 变更域：" + (", ".join(active) if active else "docs-only"), flush=True)
    failed: list[str] = []
    if scope["frontend"]:
        for name, cmd in (
            ("fe-lint", ["bun", "run", "lint"]),
            ("fe-typecheck", ["bun", "run", "typecheck"]),
            ("fe-test", ["bun", "run", "test"]),
        ):
            if not _run_gate_cmd(name, cmd):
                failed.append(name)
    if scope["rust"]:
        cargo_env, alt_target = _cargo_env()
        if alt_target is not None:
            print(f"[gate] 检测到 target/debug/zach-agent.exe 被占用，自动复用共享构建目录：{alt_target}", flush=True)
        for name, cmd in (
            ("rs-fmt", ["cargo", "fmt", "--all", "--", "--check"]),
            ("rs-clippy", ["cargo", "clippy", "--workspace", "--all-targets", "--", "-D", "warnings"]),
            ("rs-test", ["cargo", "test", "--workspace"]),
        ):
            if not _run_gate_cmd(name, cmd, env=cargo_env):
                failed.append(name)
    if scope["harness"]:
        if not _run_gate_cmd("harness-test", [sys.executable, "-m", "unittest", "discover", "-s", "harness/tests", "-q"]):
            failed.append("harness-test")
        if cmd_sync_agents(True) != 0:
            failed.append("sync-agents")
    prev_base = os.environ.get("HX_BASE")
    if args.base:
        os.environ["HX_BASE"] = args.base
    try:
        for what in ("slop", "tests", "docs", "pr-size"):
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
    return 0


def cmd_handoff(args) -> int:
    policy = core.load_policy()
    if args.prune:
        removed = handoff.prune_stale(policy)
        if removed:
            print("已清理已删分支的旧交接：" + ", ".join(p.name for p in removed))
        else:
            print("无可清理的旧交接文件。")
        return 0
    if args.path:
        p = handoff.handoff_path(policy=policy)
        print(f"{policy['handoff']['dir']}/{p.name}")
        return 0
    print(handoff.build_brief(policy, full=args.full, include_all=args.all))
    return 0


def cmd_worktree(args) -> int:
    if args.action == "list":
        items = worktree.list_worktrees()
        for item in items:
            tag = " [主工作区]" if item["is_primary"] else ""
            print(f"{item['branch']} ({item['head']}){tag} -> {item['path']}")
        return 0
    if args.action == "add":
        path, branch, created = worktree.add_worktree(args.branch, base=args.base, dest=args.path)
        mode = "新建分支" if created else "挂载已有分支"
        print(f"已创建 worktree（{mode}）：{branch} -> {path}")
        print("提示：纯 Rust/文档任务无需安装 node_modules；涉及前端改动时在该目录运行一次 `bun install`。")
        print("提示：Windows 若主工作区运行着 tauri dev 导致 target/ 被锁，可复用 `$env:CARGO_TARGET_DIR = \"$env:TEMP\\zach-agent-alt-target\"` 避免每任务冷编译。")
        return 0
    path, branch = worktree.remove_worktree(args.target, force=args.force)
    print(f"已移除 worktree：{branch} -> {path}")
    print(f"提示：该 worktree 的独立 .handoffs/ 已随目录清理；若分支已合并，可运行 `git branch -d {branch}`。")
    return 0


def cmd_setup() -> int:
    core.git("config", "core.hooksPath", ".githooks")
    for name in ("pre-commit", "commit-msg", "pre-push"):
        p = core.ROOT / ".githooks" / name
        if p.exists():
            p.chmod(0o755)
    print("已设置 core.hooksPath=.githooks")
    return cmd_sync_agents(check=False)


def main(argv: list[str] | None = None) -> int:
    core.setup_stdio()
    p = argparse.ArgumentParser(prog="hx", description="zach-agent 仓库工具")
    sub = p.add_subparsers(dest="cmd", required=True)
    c = sub.add_parser("check")
    c.add_argument("what", choices=["docs", "slop", "tests", "pr-size", "commit-msg", "commits"])
    c.add_argument("--all", action="store_true")
    c.add_argument("--file")
    c.add_argument("--range")
    gt = sub.add_parser("gate")
    gt.add_argument("--base")
    sub.add_parser("sync-specs")
    ho = sub.add_parser("handoff")
    ho.add_argument("--path", action="store_true")
    ho.add_argument("--prune", action="store_true")
    ho.add_argument("--full", action="store_true")
    ho.add_argument("--all", action="store_true")
    wt = sub.add_parser("worktree")
    wt_sub = wt.add_subparsers(dest="action", required=True)
    wt_add = wt_sub.add_parser("add")
    wt_add.add_argument("branch")
    wt_add.add_argument("--base")
    wt_add.add_argument("--path")
    wt_sub.add_parser("list")
    wt_rm = wt_sub.add_parser("remove")
    wt_rm.add_argument("target")
    wt_rm.add_argument("--force", action="store_true")
    sa = sub.add_parser("sync-agents")
    sa.add_argument("--check", action="store_true")
    sub.add_parser("setup")
    args = p.parse_args(argv)
    try:
        if args.cmd == "check":
            return cmd_check(args)
        if args.cmd == "gate":
            return cmd_gate(args)
        if args.cmd == "sync-specs":
            return cmd_sync_specs()
        if args.cmd == "handoff":
            return cmd_handoff(args)
        if args.cmd == "worktree":
            return cmd_worktree(args)
        if args.cmd == "sync-agents":
            return cmd_sync_agents(args.check)
        return cmd_setup()
    except HxError as e:
        print(f"hx: {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
