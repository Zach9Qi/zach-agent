#!/usr/bin/env python3
"""hx：仓库自带的小工具集，给 git 钩子、CI 和代理用。不维护仓库内状态文件。

  hx check slop|tests|docs       机械检查（pre-commit / CI 调用）
  hx check commit-msg --file F   检查单条提交信息（commit-msg 钩子调用）
  hx check commits [--range R]   检查分支上的全部提交信息（CI 调用）
  hx check pr [--body-file F]    核对 PR 正文小节与审查结论（CI 的 pr-body 调用，默认读 PR_BODY/PR_LABELS）
  hx review-needed               判定当前分支是否必须调用 reviewer，并统计非测试新增行数
  hx handoff [--path|--prune]    查看当前分支交接简报 / 路径 / 清理已删分支旧交接
  hx sync-agents [--check]       从 harness/agents/ 生成 .claude/agents 与 .agents/agents
  hx setup                       设置 core.hooksPath=.githooks 并同步子代理
"""
from __future__ import annotations

import argparse
import os
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from lib import checks, core, handoff, review  # noqa: E402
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
    elif args.what == "pr":
        # CI 上本程序与 policy 取自基线检出，--repo 指向 PR 检出：改门禁的 PR 不能由改过的门禁裁决自己
        repo = Path(args.repo).resolve() if args.repo else core.ROOT
        body = Path(args.file).read_text(encoding="utf-8-sig") if args.file else os.environ.get("PR_BODY", "")
        rows = review.merge_rows(review.spec_rows(core.ROOT), review.spec_rows(repo))
        errors = review.check_pr_body(body, review.changed_paths(repo), policy, rows,
                                      labels=review.env_labels(), branch=review.current_branch(repo))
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


def cmd_review_needed() -> int:
    policy = core.load_policy()
    branch = review.current_branch()
    tasks = review.task_ids("", branch)
    reasons = review.review_reasons(review.changed_paths(), tasks, policy, review.spec_rows(core.ROOT))
    if reasons:
        print("必须调用 reviewer：" + "；".join(reasons) + "。")
        print("门禁全绿后调用 reviewer，审到 approve 再开 PR；PR 正文“证据”写“- 审查：reviewer 各轮结论…，最终结论：approve”。")
    else:
        print("不强制 reviewer（无需审查的路径，任务 risk 为 low 或分支名不含任务号）。仍可按需调用。")
    added = review.non_test_added(review.numstat(), policy)
    limit = policy["review"]["non_test_line_limit"]
    note = f"，超过约 {limit} 行的拆分参考，在 PR“风险与人类关注点”里说明原因" if added > limit else ""
    print(f"非测试代码新增 {added} 行{note}。")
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
    print(handoff.build_brief(policy))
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
    c.add_argument("what", choices=["docs", "slop", "tests", "commit-msg", "commits", "pr"])
    c.add_argument("--all", action="store_true")
    c.add_argument("--file", "--body-file", dest="file")
    c.add_argument("--range")
    c.add_argument("--repo", help="check pr：被检查的 PR 检出目录（默认本仓库）")
    ho = sub.add_parser("handoff")
    ho.add_argument("--path", action="store_true")
    ho.add_argument("--prune", action="store_true")
    sub.add_parser("review-needed")
    sa = sub.add_parser("sync-agents")
    sa.add_argument("--check", action="store_true")
    sub.add_parser("setup")
    args = p.parse_args(argv)
    try:
        if args.cmd == "check":
            return cmd_check(args)
        if args.cmd == "handoff":
            return cmd_handoff(args)
        if args.cmd == "review-needed":
            return cmd_review_needed()
        if args.cmd == "sync-agents":
            return cmd_sync_agents(args.check)
        return cmd_setup()
    except HxError as e:
        print(f"hx: {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
