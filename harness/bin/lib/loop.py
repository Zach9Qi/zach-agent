"""无人值守循环：实现（模型 A）→ 验证 → 审查（模型 B）→ 完成 → PR。

循环本身不信任代理的自述，只看机械状态：tasks.json 的状态、验证回执、审查记录。
"""
from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
import time

from . import core, tasks
from .core import HxError

LOOP_DIR = core.STATE / "loop"
TEMPLATES = core.HARNESS / "templates"
_JSON_START = re.compile(r"[\[{]")
_METRIC_KEYS = ("num_turns", "usage", "duration_seconds", "duration_ms")
LOCK_EXCLUDES = (":(exclude)pnpm-lock.yaml", ":(exclude)bun.lock", ":(exclude)bun.lockb",
                 ":(exclude)Cargo.lock", ":(exclude)harness/state")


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


def _expand_arg(arg: str, prompt: str) -> str:
    if "{schema}" in arg:
        # claude 的 --json-schema 只收内联 JSON 字符串，不认文件路径；
        # 其校验器不识别 draft 2020-12 的 $schema 声明（报 no schema with key or ref），内联时去掉
        schema = json.loads((TEMPLATES / "review-schema.json").read_text(encoding="utf-8"))
        schema.pop("$schema", None)
        arg = arg.replace("{schema}", json.dumps(schema, ensure_ascii=False, separators=(",", ":")))
    return arg.replace("{prompt}", prompt)


def run_cli(cli: str, phase: str, prompt: str, timeout: int, log_name: str) -> tuple[int, str]:
    loop_cfg = core.load_policy()["loop"]
    cfg = loop_cfg["clis"][cli]
    exe = shutil.which(cfg["exe"])
    if not exe:
        raise HxError(f"找不到 `{cfg['exe']}` 命令，请确认已安装并在 PATH 中。")
    cmd = [exe] + [_expand_arg(a, prompt) for a in cfg[phase]]
    env = {**os.environ, "HX_CLI": cli}
    heartbeat = float(loop_cfg.get("heartbeat_seconds", 60))
    start = time.monotonic()
    proc = subprocess.Popen(cmd, cwd=core.ROOT, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                            encoding="utf-8", errors="replace", env=env)
    timed_out = False
    while True:
        remaining = timeout - (time.monotonic() - start)
        if remaining <= 0:
            timed_out = True
            proc.kill()
            stdout, stderr = proc.communicate()
            break
        try:
            # communicate 超时后重试不会丢输出（官方文档保证），借此在等待中打印心跳
            stdout, stderr = proc.communicate(timeout=min(heartbeat, remaining))
            break
        except subprocess.TimeoutExpired:
            print(f"[hx] {cli} {phase} 进行中：已耗时 {int(time.monotonic() - start)} 秒", file=sys.stderr, flush=True)
    out = (stdout or "") + ("\n[stderr]\n" + stderr if stderr else "")
    if timed_out:
        rc, out = 124, f"超时（{timeout} 秒）\n" + out
    else:
        rc = proc.returncode
    LOOP_DIR.mkdir(parents=True, exist_ok=True)
    (LOOP_DIR / log_name).write_text(out, encoding="utf-8")
    return rc, out


def extract_metrics(out: str) -> dict:
    """从 CLI 包装 JSON 取轮次、耗时与 token（agy 用 duration_seconds，claude 用 duration_ms）。"""
    head = out.partition("\n[stderr]\n")[0]
    for obj in _scan_json_values(head):
        if not isinstance(obj, dict) or not any(k in obj for k in _METRIC_KEYS):
            continue
        m: dict = {}
        if isinstance(obj.get("num_turns"), (int, float)):
            m["num_turns"] = obj["num_turns"]
        if isinstance(obj.get("duration_seconds"), (int, float)):
            m["duration_seconds"] = obj["duration_seconds"]
        elif isinstance(obj.get("duration_ms"), (int, float)):
            m["duration_seconds"] = round(obj["duration_ms"] / 1000, 1)
        if isinstance(obj.get("total_cost_usd"), (int, float)):
            m["total_cost_usd"] = obj["total_cost_usd"]
        usage = obj.get("usage")
        if isinstance(usage, dict):
            flat: dict = {}
            # claude 把 thinking_tokens 嵌在 usage.output_tokens_details 里，展开一层才能和 agy 对比
            for k, v in usage.items():
                items = v.items() if isinstance(v, dict) else [(None, v)]
                for sub, val in items:
                    if isinstance(val, (int, float)) and not isinstance(val, bool):
                        flat[f"{k}.{sub}" if sub else k] = val
            m["usage"] = flat
        return m
    return {}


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


def _rereview_base(t: dict) -> tuple[dict, str | None, str]:
    """返回（上一轮审查记录, 增量基线, 说明）。只有上一轮要求修改且其 HEAD 是当前 HEAD 的祖先才走增量。"""
    lr = t.get("last_review") or {}
    if lr.get("verdict") != "request_changes":
        return {}, None, ""
    prev = lr.get("head")
    if prev and core.git("merge-base", "--is-ancestor", prev, "HEAD").returncode == 0:
        return lr, prev, ""
    return lr, None, f"上一轮审查的 HEAD `{(prev or '无')[:8]}` 不在当前分支历史中（可能被改写），已回退为全量审查包。"


def _previous_findings(lr: dict) -> list[str]:
    raw = core.read_json(core.ROOT / lr["file"], {}) if lr.get("file") else {}
    raw = raw if isinstance(raw, dict) else {}
    counts = lr.get("counts") or {}
    lines = [
        f"- 上一轮结论：{lr.get('verdict')} · 审查者 {lr.get('by') or '未知'} · HEAD {(lr.get('head') or '')[:8]} · "
        f"blocker {counts.get('blocker', 0)} / major {counts.get('major', 0)} / minor {counts.get('minor', 0)}",
    ]
    if raw.get("summary") or lr.get("summary"):
        lines.append(f"- 上一轮摘要：{raw.get('summary') or lr.get('summary')}")
    findings = [f for f in raw.get("findings") or [] if isinstance(f, dict)]
    if not findings:
        lines.append("- 上一轮 findings 记录缺失，请自行查看 git log 中的修复提交。" if not raw else "- 上一轮无 findings。")
    for i, f in enumerate(findings, 1):
        lines.append(f"{i}. [{f.get('severity')}] `{f.get('file')}:{f.get('line')}` {f.get('summary')}"
                     f" —— 场景：{f.get('failure_scenario')}")
    return lines


def build_pack(tid: str) -> str:
    """审查包：spec、验收项、回执、diff。刻意不放作者的自述和进度日志，避免审查被作者叙事带偏。

    复审（上一轮 request_changes）只放上一轮 findings 与增量 diff，全分支改动仅列文件清单，
    避免复审对未改动的旧代码重新地毯式挑刺而拉长轮次。
    """
    policy = core.load_policy()
    t = tasks.get(tasks.load(), tid)
    base = core.base_ref()
    spec = core.ROOT / t["spec"]
    spec_text = spec.read_text(encoding="utf-8") if spec.exists() else "(spec 文件缺失：这本身就是 blocker)"
    rc = core.read_receipt() or {}
    lr, inc_base, fallback_note = _rereview_base(t)
    diff_base = inc_base or base
    protected_patterns = policy.get("protected", [])
    pack_exclude = policy["review"].get("pack_exclude", [])
    changed_files = [
        p for p in core.git("diff", "--name-only", base, "HEAD").stdout.splitlines()
        if p and not p.startswith(core.STATE_PREFIX)
    ]
    excluded_protected = [p for p in changed_files if core.match_any(p, protected_patterns)]
    excluded_docs = [p for p in changed_files if p in pack_exclude]
    excludes = [
        *LOCK_EXCLUDES,
        *[f":(exclude){p.rstrip('/')}" for p in protected_patterns if p.rstrip("/")],
        *[f":(exclude){p}" for p in pack_exclude],
    ]
    for p in excluded_protected:
        ex = f":(exclude){p}"
        if ex not in excludes:
            excludes.append(ex)
    diff = core.git("diff", "--no-color", diff_base, "HEAD", "--", ".", *excludes).stdout
    stat = core.git("diff", "--stat", diff_base, "HEAD", "--", ".", *excludes).stdout.strip()
    limit = policy["review"]["max_diff_chars"]
    truncated = len(diff) > limit
    stat_title = f"## 增量改动统计（{diff_base[:8]}..HEAD）" if inc_base else "## 改动统计"
    stat_section = [stat_title, "```", stat, "```"]
    if inc_base:
        branch_files = [p for p in changed_files if p not in excluded_protected and p not in excluded_docs]
        stat_section.append(f"全分支改动文件（{base[:8]}..HEAD，共 {len(branch_files)} 个，需要上下文时用 git diff 自行查看）："
                            + ", ".join(f"`{p}`" for p in branch_files))
    if excluded_protected:
        stat_section.append(
            f"已排除受保护路径的正文 diff（共 {len(excluded_protected)} 个文件，不属于本任务审查范围）："
            + ", ".join(f"`{p}`" for p in excluded_protected)
        )
    if excluded_docs:
        stat_section.append("已排除 harness 记账文档的正文 diff（与业务无关）：" + ", ".join(f"`{p}`" for p in excluded_docs))
    stat_section.append("")
    if inc_base:
        review_section = [
            f"## 复审：第 {t.get('attempts', 0) + 1} 轮（增量 {inc_base[:8]}..HEAD）",
            "- 先逐条核验下列上一轮 findings 是否修复、修复是否引入回归；增量之外未改动的代码只报 blocker。",
            *_previous_findings(lr), "",
        ]
    elif lr:
        review_section = ["## 上一轮审查", f"- {fallback_note}", *_previous_findings(lr), ""]
    else:
        review_section = []
    diff_title = f"## 增量 Diff（{inc_base[:8]}..HEAD）" if inc_base else "## Diff"
    parts = [
        f"# 审查包 {tid}：{t['title']}", "",
        f"- 风险：{t.get('risk')} · 作者模型：{t.get('author_cli')} · 基线：{base[:8]} · HEAD：{(core.head() or '')[:8]}",
        "- 作者的自述、进度日志被刻意排除。只根据 spec、代码和下面的证据判断。",
        "- 受保护路径（harness/、.claude/、.agents/ 等）的正文 diff 已排除，不纳入业务任务审查。", "",
        *review_section,
        "## 验收项",
        *[f"- {a['id']}：{a['desc']}" + (f"（检查命令：`{a['check']}`）" if a.get("check") else "（无命令，需要你核对）")
          for a in t.get("acceptance", [])], "",
        "## 验证回执",
        f"{rc.get('mode')} · {'通过' if rc.get('passed') else '未通过'} · {rc.get('at')} · HEAD {(rc.get('head') or '')[:8]}",
        *[f"- {r['name']}：{r['status']}" for r in rc.get("results", [])], "",
        "## 提交", "```", core.git("log", "--oneline", f"{base}..HEAD").stdout.strip(), "```", "",
        *stat_section,
        "## Spec", spec_text, "",
        diff_title + ("（已截断，完整内容请用 git diff 自行查看）" if truncated else ""),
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
    started = time.monotonic()
    rc, out = run_cli(cli, "review", prompt, timeout, f"{tid}-review-{int(time.time())}.log")
    metrics = {"wall_seconds": round(time.monotonic() - started, 1), **extract_metrics(out)}
    # 不论能否解析出结论都记一笔，超时和解析失败的耗时同样是调参依据
    core.log_event("review_run", task=tid, cli=cli, rc=rc, **metrics)
    review = extract_json(out)
    if not review:
        raise HxError(f"审查输出里没有合法 JSON，原始输出在 {LOOP_DIR.relative_to(core.ROOT).as_posix()}/")
    tasks.record_review(tid, review, reviewer_cli=cli, metrics=metrics)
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
