"""任务状态机、审查记录、进度日志、人类收件箱、启动简报。"""
from __future__ import annotations

import os
import re
import subprocess
import sys

from . import core
from .core import HxError

TASKS = core.STATE / "tasks.json"
PROGRESS = core.STATE / "progress.md"
INBOX = core.STATE / "inbox.md"
ARCHIVE = core.STATE / "archive"
REVIEWS = core.STATE / "reviews"
ID_RE = re.compile(r"^T-\d{3,}$")
FM_BLOCK = re.compile(r"^---\r?\n(.*?)\r?\n---(?=\r?\n|$)", re.S)
PROGRESS_HEADER = "# 进度日志\n\n只能用 `hx log` 追加。超过保留条数的旧条目自动移到 archive/。\n"
INBOX_HEADER = "# 人类收件箱\n\n代理需要人类决定或执行的事项。处理完把 `[ ]` 改成 `[x]`。\n"


# ---------- 存取 ----------

def load() -> dict:
    return core.read_json(TASKS, {"version": 1, "tasks": []})


def save(data: dict) -> None:
    core.write_json(TASKS, data)


def done_ids(data: dict) -> set[str]:
    return {t["id"] for t in data["tasks"] if t["status"] == "done"} | set(data.get("archived_done_ids") or [])


def get(data: dict, tid: str) -> dict:
    for t in data["tasks"]:
        if t["id"] == tid:
            return t
    if tid in set(data.get("archived_done_ids") or []):
        raise HxError(f"任务 {tid} 已完成并归档（查看详情请用 `hx task show {tid}`）")
    raise HxError(f"任务不存在：{tid}")


def get_including_archive(data: dict, tid: str) -> dict:
    for t in data["tasks"]:
        if t["id"] == tid:
            return t
    if ARCHIVE.is_dir():
        for f in sorted(ARCHIVE.glob("tasks-*.json"), reverse=True):
            arch = core.read_json(f, {}) or {}
            for t in arch.get("tasks") or []:
                if t.get("id") == tid:
                    return t
    if tid in set(data.get("archived_done_ids") or []):
        return {"id": tid, "status": "done", "archived": True}
    raise HxError(f"任务不存在：{tid}")


def validate_task(t: dict, existing: set[str]) -> list[str]:
    errs = []
    if not ID_RE.match(t.get("id", "")):
        errs.append("id 必须形如 T-001")
    if t.get("id") in existing:
        errs.append(f"id 重复：{t.get('id')}")
    for k in ("title", "spec", "acceptance"):
        if not t.get(k):
            errs.append(f"缺少字段 {k}")
    if t.get("risk", "low") not in ("low", "medium", "high"):
        errs.append("risk 只能是 low / medium / high")
    acc = t.get("acceptance") or []
    if any(not a.get("id") or not a.get("desc") for a in acc):
        errs.append("每个验收项都要有 id 和 desc")
    if acc and not any(a.get("check") for a in acc):
        errs.append("至少一个验收项要有可执行的 check 命令，否则完成与否无法机械判定")
    if t.get("spec") and not (core.ROOT / t["spec"]).exists():
        errs.append(f"spec 文件不存在：{t['spec']}（先写 spec，再建任务）")
    return errs


def add(new_tasks: list[dict]) -> list[str]:
    data = load()
    existing = {t["id"] for t in data["tasks"]} | set(data.get("archived_done_ids") or [])
    errs = []
    for t in new_tasks:
        e = validate_task(t, existing)
        errs += [f"{t.get('id', '?')}: {x}" for x in e]
        existing.add(t.get("id"))
    if errs:
        raise HxError("任务校验失败：\n" + "\n".join(errs))
    for t in new_tasks:
        t.setdefault("status", "todo")
        t.setdefault("priority", 5)
        t.setdefault("risk", "low")
        t.setdefault("depends_on", [])
        t.setdefault("human_gate", False)
        t.update(attempts=0, human_approved=False, last_review=None, author_cli=None)
        data["tasks"].append(t)
    save(data)
    for t in new_tasks:
        if t["human_gate"]:
            inbox(f"{t['id']} 需要人类批准 spec 才能开始：读 {t['spec']} 的“待澄清”，同意后运行 "
                  f"`$env:HX_HUMAN=1; python harness/bin/hx.py task approve {t['id']}`。")
    return [t["id"] for t in new_tasks]


# ---------- 状态机 ----------

def next_task(data: dict) -> dict | None:
    for status in ("in_progress", "review"):
        for t in data["tasks"]:
            if t["status"] == status:
                return t
    done_set = done_ids(data)
    cands = [t for t in data["tasks"]
             if t["status"] == "todo" and set(t.get("depends_on", [])) <= done_set
             and not (t.get("human_gate") and not t.get("human_approved"))]
    return min(cands, key=lambda t: (t.get("priority", 9), t["id"]), default=None)


def start(tid: str, cli: str) -> dict:
    data = load()
    t = get(data, tid)
    busy = [x["id"] for x in data["tasks"] if x["status"] == "in_progress" and x["id"] != tid]
    if busy:
        raise HxError(f"一次只做一个任务：{busy[0]} 还在进行中。先 submit 或 block 它。")
    if t["status"] not in ("todo", "in_progress"):
        raise HxError(f"{tid} 当前状态是 {t['status']}，不能开始")
    done_set = done_ids(data)
    missing = set(t.get("depends_on", [])) - done_set
    if missing:
        raise HxError(f"{tid} 依赖的任务未完成：{', '.join(sorted(missing))}")
    if t.get("human_gate") and not t.get("human_approved"):
        raise HxError(f"{tid} 需要人类先批准 spec（hx inbox 里已有请求）")
    t["status"] = "in_progress"
    t["author_cli"] = cli
    t.setdefault("started_at", core.now())
    save(data)
    core.log_event("task_start", task=tid, cli=cli)
    return t


def _require_receipt(clean_required: bool = True) -> dict:
    rc = core.read_receipt()
    if not rc or rc.get("mode") != "full" or not rc.get("passed"):
        raise HxError("需要一次通过的 `hx verify --full`。")
    if clean_required and not rc.get("clean"):
        raise HxError("验证必须在全部改动提交之后运行（回执显示当时工作区不干净）。先 commit，再 verify --full。")
    if not core.same_code(rc.get("head"), core.head()):
        raise HxError("验证回执对应的代码与当前 HEAD 不同。重新运行 `hx verify --full`。")
    return rc


def submit(tid: str) -> dict:
    data = load()
    t = get(data, tid)
    if t["status"] != "in_progress":
        raise HxError(f"{tid} 当前状态是 {t['status']}，只有 in_progress 可以提交审查")
    dirty = core.dirty_paths()
    if dirty:
        raise HxError(f"还有未提交的改动：{', '.join(dirty[:5])}。先 commit。")
    _require_receipt()
    t["status"] = "review"
    t["submitted_head"] = core.head()
    save(data)
    if t.get("risk") == "high":
        inbox(f"{tid}（高风险）已提交审查，合并前需要人类在 PR 上加 `{core.load_policy()['labels']['human']}` 标签。")
    core.log_event("task_submit", task=tid, head=t["submitted_head"])
    return t


def covered_by_receipt(cmd: str, rc: dict | None, policy: dict) -> bool:
    """验收命令拆开 `&&` 后，每一段都与某个 full 门禁命令逐字相同且回执里该门禁为 pass，才算已覆盖。

    只做逐字匹配：自定义命令、参数不同或门禁在回执里是 skip/fail 的，一律照跑。
    调用方必须先用 _require_receipt 确认回执是 full、通过且与当前 HEAD 一致。
    """
    if not rc:
        return False
    passed = {r.get("name") for r in rc.get("results") or [] if r.get("status") == "pass"}
    gate_cmds = {" ".join(g["cmd"].split()) for g in policy.get("gates", [])
                 if "full" in g.get("modes", []) and g.get("name") in passed}
    parts = [" ".join(p.split()) for p in cmd.split("&&")]
    return bool(parts) and all(p and p in gate_cmds for p in parts)


def run_acceptance(t: dict, receipt: dict | None = None) -> list[str]:
    failures = []
    policy = core.load_policy()
    skipped = []
    for a in t.get("acceptance", []):
        cmd = a.get("check")
        if not cmd:
            continue
        if covered_by_receipt(cmd, receipt, policy):
            skipped.append(a["id"])
            continue
        cmd = cmd.replace("{py}", f'"{sys.executable}"')
        r = subprocess.run(cmd, shell=True, cwd=core.ROOT, capture_output=True, text=True,
                           encoding="utf-8", errors="replace", timeout=1800)
        if r.returncode != 0:
            tail = "\n".join(((r.stdout or "") + (r.stderr or "")).strip().splitlines()[-15:])
            failures.append(f"{a['id']} 失败：{cmd}\n{tail}")
    if skipped:
        core.log_event("acceptance_skipped", task=t.get("id"), ids=skipped, head=(receipt or {}).get("head"))
    return failures


def _mark_spec_done(spec_rel: str | None) -> str | None:
    if not spec_rel:
        return None
    p = core.ROOT / spec_rel
    if not p.is_file():
        return None
    text = p.read_text(encoding="utf-8")
    m = FM_BLOCK.match(text)
    if not m:
        return None
    has_status = False
    has_updated = False
    new_lines = []
    for line in m.group(1).splitlines():
        if ":" in line:
            ks = line.split(":", 1)[0].strip()
            if ks == "status":
                new_lines.append("status: done")
                has_status = True
                continue
            if ks == "updated":
                new_lines.append(f"updated: {core.today()}")
                has_updated = True
                continue
        new_lines.append(line)
    if not has_status:
        return None
    if not has_updated:
        new_lines.append(f"updated: {core.today()}")
    updated_text = "---\n" + "\n".join(new_lines) + "\n---" + text[m.end():]
    if updated_text != text:
        p.write_text(updated_text, encoding="utf-8")
        return spec_rel
    return None


def commit_state(tid: str, extra_paths: list[str] | None = None) -> bool:
    """若 harness/state/（及关联 spec）下受 Git 跟踪的文件有未提交改动，自动暂存并提交。"""
    targets = ["harness/state", *(p for p in (extra_paths or []) if p)]
    r = core.git("status", "--porcelain=v1", "-z", "--untracked-files=no", "--", *targets)
    if r.returncode != 0:
        return False
    items = r.stdout.split("\0")
    changed, i = [], 0
    while i < len(items):
        entry = items[i]
        i += 1
        if len(entry) < 4:
            continue
        changed.append(entry[3:])
        if entry[0] in "RC":
            i += 1
    changed = sorted(set(changed))
    if not changed:
        return False
    add_res = core.git("add", "--", *changed)
    if add_res.returncode != 0:
        raise HxError(f"暂存状态文件失败：{add_res.stderr.strip() or add_res.stdout.strip()}")
    if core.git("diff", "--cached", "--quiet", "--", *changed).returncode == 0:
        return False
    cm_res = core.git("commit", "-m", f"chore(state): 记录 {tid} 完成状态", "--", *changed)
    if cm_res.returncode != 0:
        raise HxError(f"提交状态文件失败：{cm_res.stderr.strip() or cm_res.stdout.strip()}")
    return True


def done(tid: str) -> dict:
    data = load()
    t = get(data, tid)
    if t["status"] != "review":
        raise HxError(f"{tid} 当前状态是 {t['status']}，必须先 submit 并通过审查")
    lr = t.get("last_review") or {}
    if lr.get("verdict") != "approve":
        raise HxError(f"{tid} 没有通过的审查记录。运行 `hx review run {tid} --cli <另一个模型>`。")
    if not core.same_code(lr.get("head"), core.head()):
        raise HxError("审查之后代码又变了，需要重新审查。")
    rc = _require_receipt()
    failures = run_acceptance(t, receipt=rc)
    if failures:
        raise HxError("验收检查未通过：\n" + "\n\n".join(failures))
    t["status"] = "done"
    t["done_at"] = core.now()
    save(data)
    updated_spec = _mark_spec_done(t.get("spec"))
    commit_state(tid, [updated_spec] if updated_spec else None)
    core.log_event("task_done", task=tid)
    return t


def block(tid: str, reason: str) -> dict:
    if len(reason.strip()) < 10:
        raise HxError("阻塞原因要具体（至少 10 个字符）：卡在哪、试过什么、需要谁做什么决定。")
    data = load()
    t = get(data, tid)
    t["status"] = "blocked"
    t["blocked_reason"] = reason
    save(data)
    inbox(f"{tid} 已阻塞：{reason}")
    core.log_event("task_block", task=tid, reason=reason)
    return t


def approve(tid: str) -> dict:
    if os.environ.get("HX_HUMAN") != "1":
        raise HxError("这是人类操作：在你自己的终端里设置 HX_HUMAN=1 后运行。")
    data = load()
    t = get(data, tid)
    t["human_approved"] = True
    if t["status"] == "blocked":
        t["status"] = "todo"
        t["attempts"] = 0
    save(data)
    core.log_event("task_approve", task=tid)
    return t


# ---------- 审查记录 ----------

def validate_review(review: dict, task: dict, policy: dict) -> list[str]:
    errs = []
    verdict = review.get("verdict")
    if verdict not in ("approve", "request_changes"):
        errs.append("verdict 必须是 approve 或 request_changes")
    findings = review.get("findings")
    if not isinstance(findings, list):
        errs.append("findings 必须是数组（没有问题就给空数组）")
        findings = []
    vague = [v.lower() for v in policy["review"]["vague_evidence"]]
    for i, f in enumerate(findings):
        for k in ("severity", "file", "line", "summary", "failure_scenario"):
            if f.get(k) in (None, ""):
                errs.append(f"findings[{i}] 缺少 {k}")
        if f.get("severity") not in ("blocker", "major", "minor"):
            errs.append(f"findings[{i}].severity 只能是 blocker / major / minor")
        if len(str(f.get("failure_scenario", ""))) < 15:
            errs.append(f"findings[{i}] 的 failure_scenario 太短：写清楚什么输入/状态导致什么错误结果")
    serious = [f for f in findings if f.get("severity") in ("blocker", "major")]
    if verdict == "approve" and serious:
        errs.append("存在 blocker/major 问题却给了 approve")
    acc = {a.get("id"): a for a in review.get("acceptance") or [] if isinstance(a, dict)}
    for a in task.get("acceptance", []):
        got = acc.get(a["id"])
        if verdict == "approve":
            if not got or got.get("verdict") != "met":
                errs.append(f"approve 要求每个验收项都是 met：{a['id']} 不满足或缺失")
                continue
            ev = str(got.get("evidence", ""))
            if len(ev) < 15 or any(v in ev.lower() for v in vague):
                errs.append(f"验收项 {a['id']} 的证据不具体（需要命令输出、测试名或代码位置）")
    if verdict == "approve" and not findings:
        checked = review.get("checked") or []
        need = policy["review"]["min_checked_when_clean"]
        if len(checked) < need:
            errs.append(f"零问题的 approve 需要在 checked 里列出至少 {need} 种你尝试打破它的方式及结果")
    return errs


def record_review(tid: str, review: dict, reviewer_cli: str, metrics: dict | None = None) -> dict:
    policy = core.load_policy()
    data = load()
    t = get(data, tid)
    if t["status"] != "review":
        raise HxError(f"{tid} 当前状态是 {t['status']}，不在审查中")
    review["task"] = tid
    review["head"] = core.head()
    review["reviewer_cli"] = reviewer_cli
    review.setdefault("at", core.now())
    if metrics:
        review["metrics"] = metrics
    errs = validate_review(review, t, policy)
    author = t.get("author_cli")
    if t.get("risk", "low") in policy["require_cross_model_review"] and author and author == reviewer_cli:
        errs.append(f"{t['risk']} 风险任务要求跨模型审查：作者用的是 {author}，审查也是 {reviewer_cli}")
    REVIEWS.mkdir(parents=True, exist_ok=True)
    path = REVIEWS / f"{tid}-{(review['head'] or 'nohead')[:8]}.json"
    review["validation_errors"] = errs
    core.write_json(path, review)
    if errs:
        core.log_event("review_invalid", task=tid, errors=len(errs))
        raise HxError("审查记录不合格，未采纳：\n- " + "\n- ".join(errs))
    counts = {s: sum(1 for f in review["findings"] if f.get("severity") == s) for s in ("blocker", "major", "minor")}
    acc_summary = [
        {"id": a.get("id", ""), "verdict": a.get("verdict", ""), "evidence": a.get("evidence", "")}
        for a in (review.get("acceptance") or []) if isinstance(a, dict)
    ]
    t["last_review"] = {
        "verdict": review["verdict"],
        "head": review["head"],
        "by": reviewer_cli,
        "file": path.relative_to(core.ROOT).as_posix(),
        "counts": counts,
        "summary": review.get("summary", ""),
        "acceptance": acc_summary,
    }
    if metrics:
        t["last_review"]["metrics"] = metrics
    if review["verdict"] == "request_changes":
        t["status"] = "in_progress"
        t["attempts"] = t.get("attempts", 0) + 1
        if t["attempts"] >= policy["max_attempts"]:
            t["status"] = "blocked"
            t["blocked_reason"] = f"审查连续 {t['attempts']} 次不通过"
            inbox(f"{tid} 审查 {t['attempts']} 次不通过，已熔断。看 {t['last_review']['file']} 决定：拆小任务、改 spec 或人工介入。")
    save(data)
    core.log_event("review", task=tid, verdict=review["verdict"], by=reviewer_cli, **counts)
    return t


# ---------- 进度日志与收件箱 ----------

def _split_entries(text: str) -> tuple[str, list[str]]:
    parts = re.split(r"(?m)^(?=## )", text)
    return parts[0], [p.rstrip("\n") + "\n" for p in parts[1:]]


def log_progress(task: str, did: str, evidence: str, nxt: str, who: str) -> None:
    policy = core.load_policy()
    if len(evidence.strip()) < 10 or not re.search(r"[0-9`]", evidence):
        raise HxError("证据要可核对：写出跑过的命令（用反引号）或数字结果，例如 \"`hx verify --full` 11 项通过\"。")
    text = PROGRESS.read_text(encoding="utf-8") if PROGRESS.exists() else PROGRESS_HEADER
    header, entries = _split_entries(text)
    entries.append(f"## {core.now()} · {task or '-'} · {who}\n- 完成：{did}\n- 证据：{evidence}\n- 下一步：{nxt}\n")
    keep = policy["progress_keep"]
    if len(entries) > keep:
        old, entries = entries[:-keep], entries[-keep:]
        ARCHIVE.mkdir(parents=True, exist_ok=True)
        arch = ARCHIVE / f"progress-{core.today()[:7]}.md"
        with arch.open("a", encoding="utf-8") as f:
            f.write("\n".join(old) + "\n")
    PROGRESS.write_text(header.rstrip("\n") + "\n\n" + "\n".join(entries), encoding="utf-8")
    core.log_event("progress", task=task, who=who)


def recent_progress(n: int) -> list[str]:
    if not PROGRESS.exists():
        return []
    _, entries = _split_entries(PROGRESS.read_text(encoding="utf-8"))
    return entries[-n:]


def _split_inbox(text: str) -> tuple[str, list[str]]:
    parts = re.split(r"(?m)^(?=- \[[ xX]\])", text)
    return parts[0], [p.rstrip("\n") + "\n" for p in parts[1:]]


def archive_inbox(*, keep: int | None = None, dry_run: bool = False) -> int:
    if not INBOX.exists():
        return 0
    if keep is None:
        keep = core.load_policy().get("inbox_keep", 5)
    text = INBOX.read_text(encoding="utf-8")
    header, items = _split_inbox(text)
    done_idx = [i for i, it in enumerate(items) if it.startswith(("- [x]", "- [X]"))]
    if len(done_idx) <= keep:
        return 0
    to_archive_set = set(done_idx[:-keep] if keep > 0 else done_idx)
    by_month: dict[str, list[str]] = {}
    kept: list[str] = []
    for i, it in enumerate(items):
        if i in to_archive_set:
            m = re.search(r"\b(\d{4}-\d{2})-\d{2}\b", it)
            ym = m.group(1) if m else core.today()[:7]
            by_month.setdefault(ym, []).append(it.rstrip("\n"))
        else:
            kept.append(it.rstrip("\n"))
    if not dry_run:
        ARCHIVE.mkdir(parents=True, exist_ok=True)
        for ym, rows in sorted(by_month.items()):
            arch = ARCHIVE / f"inbox-{ym}.md"
            prefix = "" if arch.exists() else "# 人类收件箱归档\n\n"
            with arch.open("a", encoding="utf-8") as f:
                f.write(prefix + "\n".join(rows) + "\n")
        suffix = ("\n\n" + "\n".join(kept) + "\n") if kept else "\n"
        INBOX.write_text(header.rstrip("\n") + suffix, encoding="utf-8")
    return len(to_archive_set)


def inbox(msg: str) -> None:
    text = INBOX.read_text(encoding="utf-8") if INBOX.exists() else INBOX_HEADER
    if msg not in text:
        INBOX.write_text(text.rstrip("\n") + f"\n- [ ] {core.now()} {msg}\n", encoding="utf-8")
    archive_inbox()


def open_inbox() -> list[str]:
    if not INBOX.exists():
        return []
    return [l for l in INBOX.read_text(encoding="utf-8").splitlines() if l.startswith("- [ ]")]


# ---------- 启动简报 ----------

def boot() -> str:
    data = load()
    rc = core.read_receipt()
    dirty = core.dirty_paths()
    lines = ["# 会话启动简报（hx boot）", "",
             f"分支 {core.branch()} · HEAD {(core.head() or '无')[:8]} · 未提交改动 {len(dirty)} 个"]
    if rc:
        fresh = rc.get("fingerprint") == core.fingerprint()
        lines.append(f"最近验证：{rc['mode']} {'通过' if rc['passed'] else '失败'} · {rc['at']} · "
                     f"{'与当前代码一致' if fresh else '已过期'}")
        if not rc["passed"]:
            lines += [f"  失败门禁：{', '.join(r['name'] for r in rc['results'] if r['status'] == 'fail')}"]
    cur = next_task(data)
    if cur:
        lines += ["", f"## 当前任务 {cur['id']} [{cur['status']}] {cur['title']}",
                  f"spec：{cur['spec']} · 风险 {cur.get('risk')} · 尝试 {cur.get('attempts', 0)}/{core.load_policy()['max_attempts']}"]
        for a in cur.get("acceptance", []):
            lines.append(f"- {a['id']} {a['desc']}" + (f"（检查：`{a['check']}`）" if a.get("check") else ""))
        lr = cur.get("last_review")
        if lr and lr.get("verdict") == "request_changes":
            lines.append(f"上次审查要求修改：{lr['file']}（blocker {lr['counts']['blocker']} / major {lr['counts']['major']}）。先读它。")
        if cur["status"] == "todo":
            lines.append(f"开始：`hx task start {cur['id']} --cli <claude|agy>`")
        elif cur["status"] == "review":
            lines.append(f"等待审查：`hx review run {cur['id']} --cli <与作者不同的模型>`")
    else:
        lines += ["", "## 没有可执行的任务", "不要自己发明任务。需要新功能时由 planner 根据 docs/product/ 拆分，或在 hx inbox 请求人类。"]
    todo = [t for t in data["tasks"] if t["status"] == "todo" and t is not cur][:3]
    if todo:
        lines += ["", "接下来：" + "；".join(f"{t['id']} {t['title']}" for t in todo)]
    blocked = [t for t in data["tasks"] if t["status"] == "blocked"]
    if blocked:
        lines += ["", "阻塞中：" + "；".join(f"{t['id']}（{t.get('blocked_reason', '')[:40]}）" for t in blocked)]
    pending = open_inbox()
    if pending:
        lines += ["", f"人类收件箱未处理 {len(pending)} 条（hx inbox 查看）。"]
    recent = recent_progress(3)
    if recent:
        lines += ["", "## 最近进度"] + [e.rstrip() for e in recent]
    lines += ["", "规则：先读 AGENTS.md；一次一个任务；先写失败的测试；结束前 `hx verify --full` 并 `hx log`。"]
    return "\n".join(lines)
