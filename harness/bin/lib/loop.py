"""无人值守循环：实现（模型 A）→ 验证 → 审查（模型 B）→ 完成 → PR。

循环本身不信任代理的自述，只看机械状态：tasks.json 的状态、验证回执、审查记录。
"""
from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import time

from . import core, tasks
from .core import HxError

LOOP_DIR = core.STATE / "loop"
TEMPLATES = core.HARNESS / "templates"
_JSON_START = re.compile(r"[\[{]")


def _scan_json_values(text: str) -> list:
    decoder = json.JSONDecoder()
    objs = []
    pos, n = 0, len(text)
    while pos < n:
        m = _JSON_START.search(text, pos)
        if not m:
            break
        start = m.start()
        try:
            obj, end = decoder.raw_decode(text, start)
        except json.JSONDecodeError:
            pos = start + 1
            continue
        objs.append(obj)
        pos = end
    return objs


def _render(name: str, values: dict) -> str:
    text = (TEMPLATES / name).read_text(encoding="utf-8")
    for k, v in values.items():
        text = text.replace("{{" + k + "}}", str(v))
    return text


def run_cli(cli: str, phase: str, prompt: str, timeout: int, log_name: str) -> tuple[int, str]:
    cfg = core.load_policy()["loop"]["clis"][cli]
    exe = shutil.which(cfg["exe"])
    if not exe:
        raise HxError(f"找不到 `{cfg['exe']}` 命令，请确认已安装并在 PATH 中。")
    cmd = [exe] + [a.replace("{prompt}", prompt) for a in cfg[phase]]
    env = {**os.environ, "HX_CLI": cli}
    try:
        r = subprocess.run(cmd, cwd=core.ROOT, capture_output=True, text=True, encoding="utf-8",
                           errors="replace", timeout=timeout, env=env)
        rc, out = r.returncode, (r.stdout or "") + ("\n[stderr]\n" + r.stderr if r.stderr else "")
    except subprocess.TimeoutExpired:
        rc, out = 124, f"超时（{timeout} 秒）"
    LOOP_DIR.mkdir(parents=True, exist_ok=True)
    (LOOP_DIR / log_name).write_text(out, encoding="utf-8")
    return rc, out


def extract_json(value, depth: int = 0):
    """从 CLI 输出里找到包含 verdict 的 JSON 对象（兼容 claude/agy 包装、多对象相连与 [stderr] 尾部）。"""
    if depth > 5:
        return None
    if isinstance(value, dict):
        if "verdict" in value and not isinstance(value["verdict"], dict):
            return value
        priority_keys = ("structured_output", "result", "response", "text", "content", "output", "message", "data")
        for k in priority_keys:
            if k in value:
                found = extract_json(value[k], depth + 1)
                if found:
                    return found
        for k, v in value.items():
            if k in priority_keys or k in ("json_schema", "schema", "$schema", "properties"):
                continue
            if isinstance(v, (dict, list, str)):
                found = extract_json(v, depth + 1)
                if found:
                    return found
        return None
    if isinstance(value, list):
        for item in reversed(value):
            found = extract_json(item, depth + 1)
            if found:
                return found
        return None
    if isinstance(value, str):
        head, sep, tail = value.partition("\n[stderr]\n")
        for seg in ([head, tail] if sep else [value]):
            s = seg.strip()
            if not s:
                continue
            for parsed in reversed(_scan_json_values(s)):
                found = extract_json(parsed, depth + 1)
                if found:
                    return found
    return None


def build_pack(tid: str) -> str:
    """审查包：spec、验收项、回执、diff。刻意不放作者的自述和进度日志，避免审查被作者叙事带偏。"""
    policy = core.load_policy()
    t = tasks.get(tasks.load(), tid)
    base = core.base_ref()
    spec = core.ROOT / t["spec"]
    spec_text = spec.read_text(encoding="utf-8") if spec.exists() else "(spec 文件缺失：这本身就是 blocker)"
    rc = core.read_receipt() or {}
    protected_patterns = policy.get("protected", [])
    changed_files = [
        p for p in core.git("diff", "--name-only", base, "HEAD").stdout.splitlines()
        if p and not p.startswith(core.STATE_PREFIX)
    ]
    excluded_protected = [p for p in changed_files if core.match_any(p, protected_patterns)]
    excludes = [
        ":(exclude)pnpm-lock.yaml", ":(exclude)bun.lock", ":(exclude)bun.lockb",
        ":(exclude)Cargo.lock", ":(exclude)harness/state",
        *[f":(exclude){p.rstrip('/')}" for p in protected_patterns if p.rstrip("/")],
    ]
    for p in excluded_protected:
        ex = f":(exclude){p}"
        if ex not in excludes:
            excludes.append(ex)
    diff = core.git("diff", "--no-color", base, "HEAD", "--", ".", *excludes).stdout
    stat = core.git("diff", "--stat", base, "HEAD", "--", ".", *excludes).stdout.strip()
    limit = policy["review"]["max_diff_chars"]
    truncated = len(diff) > limit
    stat_section = ["## 改动统计", "```", stat, "```"]
    if excluded_protected:
        stat_section.append(
            f"已排除受保护路径的正文 diff（共 {len(excluded_protected)} 个文件，不属于本任务审查范围）："
            + ", ".join(f"`{p}`" for p in excluded_protected)
        )
    stat_section.append("")
    parts = [
        f"# 审查包 {tid}：{t['title']}", "",
        f"- 风险：{t.get('risk')} · 作者模型：{t.get('author_cli')} · 基线：{base[:8]} · HEAD：{(core.head() or '')[:8]}",
        "- 作者的自述、进度日志被刻意排除。只根据 spec、代码和下面的证据判断。",
        "- 受保护路径（harness/、.claude/、.agents/ 等）的正文 diff 已排除，不纳入业务任务审查。", "",
        "## 验收项",
        *[f"- {a['id']}：{a['desc']}" + (f"（检查命令：`{a['check']}`）" if a.get("check") else "（无命令，需要你核对）")
          for a in t.get("acceptance", [])], "",
        "## 验证回执",
        f"{rc.get('mode')} · {'通过' if rc.get('passed') else '未通过'} · {rc.get('at')}",
        *[f"- {r['name']}：{r['status']}" for r in rc.get("results", [])], "",
        "## 提交", "```", core.git("log", "--oneline", f"{base}..HEAD").stdout.strip(), "```", "",
        *stat_section,
        "## Spec", spec_text, "",
        "## Diff" + ("（已截断，完整内容请用 git diff 自行查看）" if truncated else ""),
        "```diff", diff[:limit], "```",
    ]
    tasks.REVIEWS.mkdir(parents=True, exist_ok=True)
    path = tasks.REVIEWS / f"{tid}-pack.md"
    path.write_text("\n".join(parts), encoding="utf-8")
    return path.relative_to(core.ROOT).as_posix()


def review_run(tid: str, cli: str) -> str:
    t = tasks.get(tasks.load(), tid)
    if t["status"] != "review":
        raise HxError(f"{tid} 不在 review 状态")
    pack = build_pack(tid)
    prompt_path = LOOP_DIR / f"review-{tid}.md"
    LOOP_DIR.mkdir(parents=True, exist_ok=True)
    prompt_path.write_text(_render("review-prompt.md", {"TASK": tid, "PACK": pack}), encoding="utf-8")
    prompt = (
        f"按 {prompt_path.relative_to(core.ROOT).as_posix()} 的要求审查任务 {tid}；"
        "若环境提供 finish 工具则调用 finish 提交结构化结果，否则只输出 JSON。"
    )
    timeout = core.load_policy()["loop"]["review_timeout"]
    _, out = run_cli(cli, "review", prompt, timeout, f"{tid}-review-{int(time.time())}.log")
    review = extract_json(out)
    if not review:
        raise HxError(f"审查输出里没有合法 JSON，原始输出在 {LOOP_DIR.relative_to(core.ROOT).as_posix()}/")
    tasks.record_review(tid, review, reviewer_cli=cli)
    return review["verdict"]


def format_review_summary(t: dict) -> str:
    lr = t.get("last_review") or {}
    if not lr:
        return "- 无审查记录"
    reviewer = lr.get("by") or lr.get("reviewer_cli") or "未知"
    verdict = lr.get("verdict") or "未知"
    counts = lr.get("counts") or {}
    acc_items = lr.get("acceptance")
    summary = lr.get("summary", "")
    if acc_items is None and lr.get("file"):
        raw = core.read_json(core.ROOT / lr["file"], {}) or {}
        acc_items = raw.get("acceptance")
        if not summary:
            summary = raw.get("summary", "")
    lines = [
        f"- 审查者（reviewer）：{reviewer}",
        f"- 审查结论（verdict）：{verdict}",
        f"- 问题统计（counts）：blocker {counts.get('blocker', 0)} / major {counts.get('major', 0)} / minor {counts.get('minor', 0)}",
    ]
    if summary:
        lines.append(f"- 结论说明：{summary}")
    desc_map = {a["id"]: a.get("desc", "") for a in (t.get("acceptance") or []) if isinstance(a, dict) and a.get("id")}
    if acc_items:
        lines.append("- 验收核对：")
        for item in acc_items:
            aid = item.get("id", "?")
            averdict = item.get("verdict", "?")
            evidence = item.get("evidence", "")
            desc = desc_map.get(aid, "")
            label = f"{aid} [{averdict}] {desc}".rstrip()
            lines.append(f"  - {label}：{evidence}" if evidence else f"  - {label}")
    else:
        lines.append("- 验收核对：无记录")
    return "\n".join(lines)


def render_pr_body(t: dict) -> str:
    return _render("pr-body.md", {
        "TASK": t["id"],
        "TITLE": t["title"],
        "SPEC": t["spec"],
        "REVIEW_SUMMARY": format_review_summary(t),
    })


def _open_pr(t: dict) -> None:
    br = core.branch()
    if br in ("main", "master") or not shutil.which("gh") or core.git("remote", "get-url", "origin").returncode:
        tasks.inbox(f"{t['id']} 已完成，但没有开 PR（分支 {br}，或缺少 gh / origin）。")
        return
    tasks.commit_state(t["id"])
    LOOP_DIR.mkdir(parents=True, exist_ok=True)
    body = LOOP_DIR / f"pr-{t['id']}.md"
    body.write_text(render_pr_body(t), encoding="utf-8")
    core.git("push", "-u", "origin", "HEAD")
    r = subprocess.run(["gh", "pr", "create", "--title", f"{t['id']} {t['title']}", "--body-file", str(body)],
                       cwd=core.ROOT, capture_output=True, text=True, encoding="utf-8", errors="replace")
    if r.returncode != 0:
        tasks.inbox(f"{t['id']} 开 PR 失败：{r.stderr.strip()[:200]}")
        return
    if t.get("risk", "low") in core.load_policy()["loop"]["auto_merge_risk"]:
        subprocess.run(["gh", "pr", "merge", "--auto", "--squash"], cwd=core.ROOT, capture_output=True)


def loop(impl_cli: str, review_cli: str, max_iter: int | None, dry_run: bool) -> None:
    policy = core.load_policy()
    cfg = policy["loop"]
    max_iter = max_iter or cfg["max_iterations"]
    deadline = time.time() + cfg["max_minutes"] * 60
    if impl_cli == review_cli:
        print("警告：实现和审查用了同一个模型，medium/high 风险任务的审查会被拒收。")
    for i in range(1, max_iter + 1):
        if time.time() > deadline:
            tasks.inbox(f"无人值守循环达到时间上限 {cfg['max_minutes']} 分钟，已停止。")
            break
        data = tasks.load()
        t = tasks.next_task(data)
        if not t:
            print("没有可执行的任务，循环结束。")
            break
        tid = t["id"]
        print(f"\n=== 第 {i} 轮 · {tid} [{t['status']}] {t['title']}")
        if t["status"] == "review":
            if dry_run:
                print(f"(dry-run) 将用 {review_cli} 审查 {tid}")
                break
            try:
                verdict = review_run(tid, review_cli)
                print(f"审查结论：{verdict}")
                if verdict == "approve":
                    _open_pr(tasks.done(tid))
                    print(f"{tid} 完成。")
            except HxError as e:
                print(f"审查/完成失败：{e}")
                tasks.block(tid, f"审查或验收阶段失败：{str(e)[:300]}")
            continue
        if t.get("attempts", 0) >= policy["max_attempts"]:
            tasks.block(tid, f"已尝试 {t['attempts']} 次仍未完成")
            continue
        lr = t.get("last_review") or {}
        prompt_path = LOOP_DIR / f"implement-{tid}.md"
        LOOP_DIR.mkdir(parents=True, exist_ok=True)
        prompt_path.write_text(_render("loop-prompt.md", {
            "TASK": tid, "TITLE": t["title"], "SPEC": t["spec"], "CLI": impl_cli,
            "ATTEMPT": t.get("attempts", 0) + 1, "MAX": policy["max_attempts"],
            "REVIEW": lr.get("file", "无") if lr.get("verdict") == "request_changes" else "无",
        }), encoding="utf-8")
        prompt = f"阅读并严格执行 {prompt_path.relative_to(core.ROOT).as_posix()} 中的指令。"
        if dry_run:
            print(f"(dry-run) 将运行 {impl_cli}，提示词：{prompt}")
            break
        rc, _ = run_cli(impl_cli, "implement", prompt, cfg["implement_timeout"], f"{tid}-impl-{int(time.time())}.log")
        t = tasks.get(tasks.load(), tid)
        if t["status"] == "review":
            print(f"{tid} 已提交审查。")
            continue
        if t["status"] == "blocked":
            print(f"{tid} 被代理标记为阻塞：{t.get('blocked_reason')}")
            continue
        data = tasks.load()
        t = tasks.get(data, tid)
        t["attempts"] = t.get("attempts", 0) + 1
        tasks.save(data)
        core.log_event("loop_no_submit", task=tid, rc=rc, attempts=t["attempts"])
        print(f"{tid} 本轮没有提交审查（退出码 {rc}），尝试次数 {t['attempts']}。")
    print("\n循环结束。" + (f"人类收件箱有 {len(tasks.open_inbox())} 条待处理。" if tasks.open_inbox() else ""))
