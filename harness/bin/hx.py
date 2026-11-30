#!/usr/bin/env python3
"""hx：harness 的唯一命令入口。代理和人类都通过它操作任务、验证、审查和日志。

常用：
  hx boot                        会话启动简报
  hx verify --fast|--full        运行门禁并写回执
  hx task next|start|submit|done|block|list|show|add
  hx log --task T --did .. --evidence .. --next ..
  hx review pack|run|record T
  hx archive                     归档已完成 spec、任务、改进清单与收件箱
  hx stats                       按时间窗口统计钩子拦截、失败门禁与审查问题
  hx loop --cli claude --reviewer agy
"""
from __future__ import annotations

import argparse
import json
import os
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from lib import checks, core, gates, loop, maintenance, tasks  # noqa: E402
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
        out[core.ROOT / ".claude" / "agents" / f"{name}.md"] = (
            f"---\nname: {name}\ndescription: {_q(spec['description'])}\ntools: {c['tools']}\nmodel: {c['model']}\n---\n"
            + GEN_NOTE + body)
        a = spec["agy"]
        tools = "".join(f"  - {x}\n" for x in a["tools"])
        out[core.ROOT / ".agents" / "agents" / f"{name}.md"] = (
            f"---\nname: {name}\ndescription: {_q(spec['description'])}\ntools:\n{tools}"
            f"model: {a['model']}\nsubagent: true\nmainAgent: {str(a.get('mainAgent', False)).lower()}\n"
            f"commandExecutionPolicy: {a.get('commandExecutionPolicy', 'sandbox')}\n---\n"
            + GEN_NOTE + body)
    return out


def cmd_sync_agents(args) -> int:
    stale = []
    for path, content in render_agents().items():
        cur = path.read_text(encoding="utf-8") if path.exists() else None
        if cur != content:
            stale.append(path.relative_to(core.ROOT).as_posix())
            if not args.check:
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(content, encoding="utf-8")
    if args.check and stale:
        print("子代理定义与 harness/agents/ 不一致：" + ", ".join(stale) + "。运行 `hx sync-agents`（需要 harness 模式）。")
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
    elif args.what == "commit-msg":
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


# ---------- 任务 ----------

def _print_task(t: dict) -> None:
    print(json.dumps(t, ensure_ascii=False, indent=2))


def cmd_task(args) -> int:
    a = args.action
    if a == "list":
        data = tasks.load()
        items = data["tasks"] if args.all else [t for t in data["tasks"] if t["status"] != "done"]
        for t in items:
            print(f"{t['id']} [{t['status']}] P{t.get('priority')} {t.get('risk')} {t['title']}")
        archived = data.get("archived_done_ids") or []
        if args.all and archived:
            print(f"（另有 {len(archived)} 个已归档完成任务：{', '.join(archived)}）")
        elif not items:
            print("暂无任务。" if args.all else "没有未完成的任务（加 --all 查看已完成任务）。")
    elif a == "next":
        t = tasks.next_task(tasks.load())
        print(f"{t['id']} [{t['status']}] {t['title']} · spec: {t['spec']}" if t else "没有可执行的任务。")
    elif a == "show":
        _print_task(tasks.get_including_archive(tasks.load(), args.id))
    elif a == "start":
        t = tasks.start(args.id, args.cli or os.environ.get("HX_CLI", "unknown"))
        print(f"{t['id']} 开始。先读 spec：{t['spec']}")
    elif a == "submit":
        tasks.submit(args.id)
        print(f"{args.id} 已提交审查。审查用另一个模型：`hx review run {args.id} --cli <claude|agy>`")
    elif a == "done":
        tasks.done(args.id)
        print(f"{args.id} 完成。")
    elif a == "block":
        tasks.block(args.id, args.reason or "")
        print(f"{args.id} 已阻塞，已写入人类收件箱。")
    elif a == "approve":
        tasks.approve(args.id)
        print(f"{args.id} 已由人类批准。")
    elif a == "add":
        items = json.loads(Path(args.file).read_text(encoding="utf-8"))
        ids = tasks.add(items if isinstance(items, list) else [items])
        print("已添加：" + ", ".join(ids))
    return 0


def cmd_review(args) -> int:
    if args.action == "pack":
        print(loop.build_pack(args.id))
    elif args.action == "run":
        print("审查结论：" + loop.review_run(args.id, args.cli))
    else:  # record：交互式会话里子代理产出的审查 JSON
        review = loop.extract_json(Path(args.file).read_text(encoding="utf-8"))
        if not review:
            raise HxError("文件里没有包含 verdict 的 JSON")
        t = tasks.record_review(args.id, review, reviewer_cli=args.cli)
        print(f"已记录：{t['last_review']['verdict']}，任务状态 {t['status']}")
    return 0


# ---------- git 钩子 / CI / 发布 ----------

def cmd_githook(args) -> int:
    if args.hook == "pre-commit":
        staged = [p for p in core.git("diff", "--cached", "--name-only").stdout.splitlines() if p]
        if staged and all(p.startswith(core.STATE_PREFIX) for p in staged):
            return 0
        return 0 if gates.run("fast") else 1
    if args.hook == "commit-msg":
        errs = checks.check_commit_msg(Path(args.file).read_text(encoding="utf-8"))
        for e in errs:
            print(e)
        return 1 if errs else 0
    # pre-push：stdin 每行 "<local ref> <local sha> <remote ref> <remote sha>"
    for line in sys.stdin.read().splitlines():
        parts = line.split()
        if len(parts) == 4 and parts[2] in ("refs/heads/main", "refs/heads/master") and os.environ.get("HX_HUMAN") != "1":
            print("禁止直接推送 main，请推到分支并开 PR。")
            return 1
    return 0 if gates.run("full") else 1


def cmd_ci_gate(args) -> int:
    policy = core.load_policy()
    labels = set()
    ev = core.read_json(Path(os.environ.get("GITHUB_EVENT_PATH", "-")), {}) or {}
    for lb in (ev.get("pull_request") or {}).get("labels", []):
        labels.add(lb.get("name"))
    base = core.base_ref()
    changed = [p for p in core.git("diff", "--name-only", base, "HEAD").stdout.splitlines() if p]
    errors = []
    prot = [p for p in changed if core.match_any(p, policy["protected"]) and not p.startswith(core.STATE_PREFIX)]
    if prot and policy["labels"]["harness"] not in labels:
        errors.append(f"改动了受保护的 harness 文件（{', '.join(prot[:5])}），需要人类加 `{policy['labels']['harness']}` 标签。")
    msgs = core.git("log", "--no-merges", "--format=%B", f"{base}..HEAD").stdout
    ids = set(re.findall(r"(?m)^Task: (T-\d{3,})\s*$", msgs))
    data = tasks.load()
    for tid in sorted(ids):
        try:
            t = tasks.get_including_archive(data, tid)
        except HxError:
            errors.append(f"提交引用了不存在的任务 {tid}")
            continue
        if t.get("risk") == "high" and policy["labels"]["human"] not in labels:
            errors.append(f"{tid} 是高风险任务，需要人类加 `{policy['labels']['human']}` 标签。")
    for e in errors:
        print(e)
    print("ci-gate：" + ("失败" if errors else "通过"))
    return 1 if errors else 0


def cmd_release_check(args) -> int:
    errors = []
    if core.branch() != "main":
        errors.append("必须在 main 上发布")
    if core.dirty_paths(include_state=True):
        errors.append("工作区不干净")
    versions = {}
    pkg = core.read_json(core.ROOT / "package.json", {}) or {}
    if pkg.get("version"):
        versions["package.json"] = pkg["version"]
    conf = core.read_json(core.ROOT / "src-tauri" / "tauri.conf.json", {}) or {}
    if conf.get("version"):
        versions["tauri.conf.json"] = conf["version"]
    cargo = core.ROOT / "src-tauri" / "Cargo.toml"
    if cargo.exists():
        m = re.search(r'(?m)^version\s*=\s*"([^"]+)"', cargo.read_text(encoding="utf-8"))
        if m:
            versions["Cargo.toml"] = m.group(1)
    if len(set(versions.values())) > 1:
        errors.append(f"版本号不一致：{versions}")
    ver = next(iter(versions.values()), None)
    changelog = core.ROOT / "CHANGELOG.md"
    if not ver or not changelog.exists() or f"## {ver}" not in changelog.read_text(encoding="utf-8"):
        errors.append(f"CHANGELOG.md 缺少 `## {ver}` 段落")
    if not gates.run("full"):
        errors.append("verify --full 未通过")
    for e in errors:
        print(e)
    print(f"release-check {ver}：" + ("失败" if errors else "通过，可由人类打 tag v" + str(ver)))
    return 1 if errors else 0


def cmd_setup(args) -> int:
    core.git("config", "core.hooksPath", ".githooks")
    for name in ("pre-commit", "commit-msg", "pre-push"):
        p = core.ROOT / ".githooks" / name
        if p.exists():
            p.chmod(0o755)
    print("已设置 core.hooksPath=.githooks")
    return cmd_sync_agents(argparse.Namespace(check=False))


def main() -> int:
    core.setup_stdio()
    p = argparse.ArgumentParser(prog="hx", description="zach-agent harness")
    sub = p.add_subparsers(dest="cmd", required=True)
    sub.add_parser("boot")
    v = sub.add_parser("verify")
    g = v.add_mutually_exclusive_group()
    g.add_argument("--fast", action="store_true")
    g.add_argument("--full", action="store_true")
    v.add_argument("--ci", action="store_true")
    c = sub.add_parser("check")
    c.add_argument("what", choices=["docs", "slop", "tests", "commit-msg", "commits"])
    c.add_argument("--all", action="store_true")
    c.add_argument("--file")
    c.add_argument("--range")
    t = sub.add_parser("task")
    t.add_argument("action", choices=["list", "next", "show", "start", "submit", "done", "block", "approve", "add"])
    t.add_argument("id", nargs="?")
    t.add_argument("--cli", choices=["claude", "agy"])
    t.add_argument("--reason")
    t.add_argument("--file")
    t.add_argument("--all", action="store_true")
    lg = sub.add_parser("log")
    lg.add_argument("--task", default="")
    lg.add_argument("--did", required=True)
    lg.add_argument("--evidence", required=True)
    lg.add_argument("--next", required=True)
    lg.add_argument("--who", default=os.environ.get("HX_CLI", "agent"))
    r = sub.add_parser("review")
    r.add_argument("action", choices=["pack", "run", "record"])
    r.add_argument("id")
    r.add_argument("--cli", choices=["claude", "agy"], default="agy")
    r.add_argument("--file")
    lp = sub.add_parser("loop")
    lp.add_argument("--cli", choices=["claude", "agy"], default="claude")
    lp.add_argument("--reviewer", choices=["claude", "agy"], default="agy")
    lp.add_argument("--max-iters", type=int)
    lp.add_argument("--dry-run", action="store_true")
    sa = sub.add_parser("sync-agents")
    sa.add_argument("--check", action="store_true")
    sub.add_parser("inbox")
    ar = sub.add_parser("archive")
    ar.add_argument("--keep-done", type=int, default=None)
    ar.add_argument("--keep-inbox", type=int, default=0)
    ar.add_argument("--dry-run", action="store_true")
    st = sub.add_parser("stats")
    st.add_argument("--days", type=int, default=7)
    st.add_argument("--since")
    st.add_argument("--all", action="store_true")
    st.add_argument("--json", action="store_true")
    gh = sub.add_parser("githook")
    gh.add_argument("hook", choices=["pre-commit", "commit-msg", "pre-push"])
    gh.add_argument("file", nargs="?")
    gh.add_argument("rest", nargs="*")
    sub.add_parser("ci-gate")
    sub.add_parser("release-check")
    sub.add_parser("setup")
    args = p.parse_args()

    try:
        if args.cmd == "boot":
            print(tasks.boot())
            return 0
        if args.cmd == "verify":
            return 0 if gates.run("fast" if args.fast else "full", ci=args.ci) else 1
        if args.cmd == "check":
            return cmd_check(args)
        if args.cmd == "task":
            if args.action not in ("list", "next", "add") and not args.id:
                raise HxError("需要任务 id")
            return cmd_task(args)
        if args.cmd == "log":
            tasks.log_progress(args.task, args.did, args.evidence, args.next, args.who)
            print("已记录进度。")
            return 0
        if args.cmd == "review":
            return cmd_review(args)
        if args.cmd == "loop":
            loop.loop(args.cli, args.reviewer, args.max_iters, args.dry_run)
            return 0
        if args.cmd == "sync-agents":
            return cmd_sync_agents(args)
        if args.cmd == "inbox":
            items = tasks.open_inbox()
            print("\n".join(items) if items else "收件箱为空。")
            return 0
        if args.cmd == "archive":
            res = maintenance.run_archive(keep_done=args.keep_done, keep_inbox=args.keep_inbox, dry_run=args.dry_run)
            prefix = "(dry-run) 将归档" if args.dry_run else "已归档"
            print(f"{prefix}：spec {res['specs']} 份 · 任务 {res['tasks']} 个 · 改进项 {res['backlog']} 条 · 收件箱 {res['inbox']} 条")
            return 0
        if args.cmd == "stats":
            report = maintenance.collect_stats(days=args.days, since=args.since, all_time=args.all)
            print(json.dumps(report, ensure_ascii=False, indent=2) if args.json else maintenance.format_stats(report))
            return 0
        if args.cmd == "githook":
            return cmd_githook(args)
        if args.cmd == "ci-gate":
            return cmd_ci_gate(args)
        if args.cmd == "release-check":
            return cmd_release_check(args)
        if args.cmd == "setup":
            return cmd_setup(args)
    except HxError as e:
        print(f"hx: {e}", file=sys.stderr)
        return 2
    return 1


if __name__ == "__main__":
    sys.exit(main())
