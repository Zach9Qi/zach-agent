"""仓库长期维护：4 类累积文件归档（hx archive）与事件/审查统计（hx stats）。"""
from __future__ import annotations

import json
import os
import re
from collections import Counter
from datetime import datetime, timedelta
from pathlib import Path

from . import checks, core, tasks

MD_LINK = re.compile(r"(\[[^\]]*\]\()([^)\s]+)(\))")
YM_RE = re.compile(r"^\d{4}-\d{2}$")
DATE_IN_TEXT = re.compile(r"\b(\d{4}-\d{2})-\d{2}\b")
HID_RE = re.compile(r"^H-(\d{3,})$")
RULE_ID_RE = re.compile(r"^\[([a-z0-9_-]+)\]")


def _update_frontmatter(text: str, *, status: str | None = None, updated: str | None = None) -> str:
    m = tasks.FM_BLOCK.match(text)
    if not m:
        st = status or "active"
        up = updated or core.today()
        return f"---\nstatus: {st}\nupdated: {up}\n---\n\n" + text.lstrip("\n")
    has_status = False
    has_updated = False
    out = []
    for line in m.group(1).splitlines():
        if ":" in line:
            ks = line.split(":", 1)[0].strip()
            if ks == "status" and status is not None:
                out.append(f"status: {status}")
                has_status = True
                continue
            if ks == "updated" and updated is not None:
                out.append(f"updated: {updated}")
                has_updated = True
                continue
        out.append(line)
    if status is not None and not has_status:
        out.insert(0, f"status: {status}")
    if updated is not None and not has_updated:
        out.append(f"updated: {updated}")
    return "---\n" + "\n".join(out) + "\n---" + text[m.end():]


def _rewrite_md_links(text: str, src_file: Path, dst_file: Path, moved_map: dict[Path, Path]) -> str:
    src_abs = src_file.resolve()
    dst_abs = dst_file.resolve()

    def repl(m: re.Match[str]) -> str:
        prefix, raw_target, suffix = m.group(1), m.group(2), m.group(3)
        target_part, sep, anchor = raw_target.partition("#")
        if not target_part or re.match(r"^[a-zA-Z][a-zA-Z0-9+.-]*:", target_part) or target_part.startswith("/"):
            return m.group(0)
        orig_resolved = (src_abs.parent / target_part).resolve()
        new_resolved = moved_map.get(orig_resolved, orig_resolved)
        if src_abs == dst_abs and new_resolved == orig_resolved:
            return m.group(0)
        rel = os.path.relpath(new_resolved, dst_abs.parent).replace("\\", "/")
        return f"{prefix}{rel}{sep}{anchor}{suffix}"

    return MD_LINK.sub(repl, text)


def _archive_specs(data: dict, *, dry_run: bool = False) -> int:
    specs_dir = core.ROOT / "docs" / "specs"
    if not specs_dir.is_dir():
        return 0

    all_tasks: list[dict] = list(data.get("tasks") or [])
    if tasks.ARCHIVE.is_dir():
        for af in sorted(tasks.ARCHIVE.glob("tasks-*.json")):
            arch = core.read_json(af, {}) or {}
            all_tasks.extend(arch.get("tasks") or [])
    task_by_spec = {t.get("spec"): t for t in all_tasks if t.get("spec")}

    readme_path = specs_dir / "README.md"
    readme_text = readme_path.read_text(encoding="utf-8") if readme_path.is_file() else ""
    row_by_file: dict[str, str] = {}
    for line in readme_text.splitlines():
        if line.lstrip().startswith("|"):
            for m in MD_LINK.finditer(line):
                tgt = m.group(2).split("#", 1)[0]
                if tgt and "/" not in tgt:
                    row_by_file[tgt] = line.strip()

    plans: list[tuple[Path, Path, str, str]] = []
    for f in sorted(specs_dir.glob("*.md")):
        if f.name == "README.md":
            continue
        rel_p = f"docs/specs/{f.name}"
        meta = checks.frontmatter(f.read_text(encoding="utf-8")) or {}
        t = task_by_spec.get(rel_p)
        is_done = (t is not None and t.get("status") == "done") or meta.get("status") == "done"
        if not is_done:
            continue
        ym = ""
        if t and isinstance(t.get("done_at"), str) and YM_RE.match(t["done_at"][:7]):
            ym = t["done_at"][:7]
        elif isinstance(meta.get("updated"), str) and YM_RE.match(meta["updated"][:7]):
            ym = meta["updated"][:7]
        else:
            ym = core.today()[:7]
        dst = specs_dir / "archive" / ym / f.name
        tid = t["id"] if t else (meta.get("task") or f.stem.split("-", 2)[:2])
        if isinstance(tid, list):
            tid = "-".join(tid)
        title = t["title"] if t else f.stem
        row = row_by_file.get(f.name) or f"| {tid} | [{title}]({f.name}) |"
        plans.append((f, dst, ym, row))

    if not plans:
        return 0
    if dry_run:
        return len(plans)

    moved_map = {src.resolve(): dst.resolve() for src, dst, _, _ in plans}
    rel_map = {
        f"docs/specs/{src.name}": f"docs/specs/archive/{ym}/{src.name}"
        for src, _, ym, _ in plans
    }
    moved_names = {src.name for src, _, _, _ in plans}

    # 1. 写入归档 spec（修正内部相对链接并确保 status: done）
    by_month_rows: dict[str, list[str]] = {}
    for src, dst, ym, row in plans:
        raw = src.read_text(encoding="utf-8")
        rewritten = _rewrite_md_links(raw, src, dst, moved_map)
        rewritten = _update_frontmatter(rewritten, status="done")
        dst.parent.mkdir(parents=True, exist_ok=True)
        dst.write_text(rewritten, encoding="utf-8")
        src.unlink()
        by_month_rows.setdefault(ym, []).append(row)

    # 2. 更新各月份二级 README.md
    for ym, new_rows in sorted(by_month_rows.items()):
        sub_readme = specs_dir / "archive" / ym / "README.md"
        existing_rows: dict[str, str] = {}
        if sub_readme.is_file():
            for line in sub_readme.read_text(encoding="utf-8").splitlines():
                s = line.strip()
                if s.startswith("|") and not s.startswith(("| 任务", "|---")):
                    existing_rows[s] = s
        for r in new_rows:
            existing_rows[r] = r
        sorted_rows = sorted(existing_rows.values())
        sub_content = (
            f"---\nstatus: done\nupdated: {core.today()}\n---\n\n"
            f"# 已归档任务规格（{ym}）\n\n"
            "| 任务 | 规格 |\n|---|---|\n"
            + "\n".join(sorted_rows)
            + "\n"
        )
        sub_readme.write_text(sub_content, encoding="utf-8")

    # 3. 更新主索引 docs/specs/README.md
    if readme_path.is_file():
        kept_lines = []
        in_arch_sec = False
        for line in readme_text.splitlines():
            if line.strip() == "## 归档":
                in_arch_sec = True
                continue
            if in_arch_sec:
                if line.startswith("## "):
                    in_arch_sec = False
                else:
                    continue
            if line.lstrip().startswith("|") and any(f"]({name})" in line for name in moved_names):
                continue
            kept_lines.append(line)
        months = sorted(
            p.parent.name for p in (specs_dir / "archive").glob("*/README.md")
        ) if (specs_dir / "archive").is_dir() else []
        updated_readme = "\n".join(kept_lines).rstrip("\n") + "\n"
        if months:
            arch_links = "\n".join(f"- [{m}](archive/{m}/README.md)" for m in months)
            updated_readme += f"\n## 归档\n\n{arch_links}\n"
        updated_readme = _update_frontmatter(updated_readme, updated=core.today())
        readme_path.write_text(updated_readme, encoding="utf-8")

    # 4. 重写全仓其他 Markdown 文件指向已移动 spec 的相对链接
    skip_set = {
        readme_path.resolve(),
        *(dst.resolve() for _, dst, _, _ in plans),
        *((specs_dir / "archive" / ym / "README.md").resolve() for ym in by_month_rows),
    }
    for md in core.ROOT.rglob("*.md"):
        if "node_modules" in md.parts or ".git" in md.parts or md.resolve() in skip_set:
            continue
        txt = md.read_text(encoding="utf-8")
        new_txt = _rewrite_md_links(txt, md, md, moved_map)
        if new_txt != txt:
            md.write_text(new_txt, encoding="utf-8")

    # 5. 更新主任务与历史归档任务中的 spec 路径
    changed_main = False
    for t in data.get("tasks") or []:
        if t.get("spec") in rel_map:
            t["spec"] = rel_map[t["spec"]]
            changed_main = True
    if changed_main:
        tasks.save(data)
    if tasks.ARCHIVE.is_dir():
        for af in sorted(tasks.ARCHIVE.glob("tasks-*.json")):
            arch = core.read_json(af, {}) or {}
            changed_arch = False
            for t in arch.get("tasks") or []:
                if t.get("spec") in rel_map:
                    t["spec"] = rel_map[t["spec"]]
                    changed_arch = True
            if changed_arch:
                core.write_json(af, arch)

    return len(plans)


def _archive_tasks(data: dict, *, keep_done: int, dry_run: bool = False) -> int:
    needed = {
        dep
        for t in data.get("tasks") or []
        if t.get("status") != "done"
        for dep in (t.get("depends_on") or [])
    }
    cand_indices = [
        idx for idx, t in enumerate(data.get("tasks") or [])
        if t.get("status") == "done" and t["id"] not in needed
    ]
    if keep_done > 0:
        to_move_idx = set(cand_indices[:-keep_done] if len(cand_indices) > keep_done else [])
    else:
        to_move_idx = set(cand_indices)
    if not to_move_idx:
        return 0
    if dry_run:
        return len(to_move_idx)

    by_month: dict[str, list[dict]] = {}
    kept_tasks: list[dict] = []
    moved_ids: set[str] = set()
    for idx, t in enumerate(data.get("tasks") or []):
        if idx in to_move_idx:
            da = str(t.get("done_at") or "")
            ym = da[:7] if YM_RE.match(da[:7]) else core.today()[:7]
            by_month.setdefault(ym, []).append(t)
            moved_ids.add(t["id"])
        else:
            kept_tasks.append(t)

    tasks.ARCHIVE.mkdir(parents=True, exist_ok=True)
    for ym, items in sorted(by_month.items()):
        arch_file = tasks.ARCHIVE / f"tasks-{ym}.json"
        existing = core.read_json(arch_file, {"version": 1, "month": ym, "tasks": []}) or {"version": 1, "month": ym, "tasks": []}
        merged_map = {t["id"]: t for t in existing.get("tasks") or []}
        for t in items:
            merged_map[t["id"]] = t
        existing["version"] = 1
        existing["month"] = ym
        existing["tasks"] = [merged_map[k] for k in sorted(merged_map)]
        core.write_json(arch_file, existing)

    archived_ids = sorted(set(data.get("archived_done_ids") or []) | moved_ids)
    data["archived_done_ids"] = archived_ids
    data["tasks"] = kept_tasks
    tasks.save(data)
    return len(to_move_idx)


def _parse_h_row(line: str) -> tuple[str, int, str] | None:
    s = line.strip()
    if not s.startswith("|") or not s.endswith("|"):
        return None
    inner = s[1:-1]
    if "|" not in inner:
        return None
    first = inner.split("|", 1)[0].strip()
    last = inner.rsplit("|", 1)[-1].strip()
    m = HID_RE.match(first)
    if not m:
        return None
    return first, int(m.group(1)), last


def _render_changelog(rows: list[str], shard_months: list[str]) -> str:
    parts = [
        f"---\nstatus: active\nupdated: {core.today()}\n---\n",
        "# harness 改进归档记录\n",
        "由 `hx archive` 从 [harness-backlog.md](../harness-backlog.md) 自动迁入的已修复条目。\n",
    ]
    if shard_months:
        links = "、".join(f"[{m}](harness-changelog-{m}.md)" for m in shard_months)
        parts.append(f"历史分片：{links}。\n")
    parts.append("| 编号 | 现象 | 证据 | 建议 | 状态 |\n|---|---|---|---|---|")
    parts.extend(rows)
    return "\n".join(parts) + "\n"


def _archive_backlog(*, dry_run: bool = False) -> int:
    backlog_path = core.ROOT / "docs" / "exec-plans" / "harness-backlog.md"
    if not backlog_path.is_file():
        return 0
    text = backlog_path.read_text(encoding="utf-8")
    lines = text.splitlines()

    to_archive: dict[str, str] = {}
    kept_lines: list[str] = []
    max_num = 0
    for line in lines:
        parsed = _parse_h_row(line)
        if parsed:
            hid, num, status_col = parsed
            max_num = max(max_num, num)
            if status_col.startswith(("已修复", "已完成", "done")):
                to_archive[hid] = line.strip()
                continue
        if line.startswith("已修复条目归档于 "):
            continue
        kept_lines.append(line)

    if not to_archive:
        return 0
    if dry_run:
        return len(to_archive)

    completed_dir = core.ROOT / "docs" / "exec-plans" / "completed"
    completed_dir.mkdir(parents=True, exist_ok=True)
    changelog_path = completed_dir / "harness-changelog.md"

    existing_rows: dict[str, str] = {}
    if changelog_path.is_file():
        for line in changelog_path.read_text(encoding="utf-8").splitlines():
            parsed = _parse_h_row(line)
            if parsed:
                hid, num, _ = parsed
                max_num = max(max_num, num)
                existing_rows[hid] = line.strip()
    existing_rows.update(to_archive)

    for shard in completed_dir.glob("harness-changelog-*.md"):
        for line in shard.read_text(encoding="utf-8").splitlines():
            parsed = _parse_h_row(line)
            if parsed:
                max_num = max(max_num, parsed[1])

    sorted_items = sorted(existing_rows.items(), key=lambda kv: int(kv[0].split("-")[1]))
    policy = core.load_policy()
    exec_budget = next(
        (b for b in policy.get("doc_budgets", []) if b.get("glob") == "docs/exec-plans/**/*.md"),
        {"max_lines": 200, "max_chars": 12000},
    )
    char_limit = int(exec_budget.get("max_chars", 12000) * 0.8)
    line_limit = int(exec_budget.get("max_lines", 200) * 0.8)

    shard_months = sorted(
        p.stem.replace("harness-changelog-", "") for p in completed_dir.glob("harness-changelog-*.md")
    )
    active_rows = [row for _, row in sorted_items]
    candidate_text = _render_changelog(active_rows, shard_months)

    if len(candidate_text) > char_limit or len(candidate_text.splitlines()) > line_limit:
        shard_buckets: dict[str, dict[str, str]] = {}
        while len(active_rows) > 1:
            candidate_text = _render_changelog(active_rows, shard_months)
            if len(candidate_text) <= char_limit and len(candidate_text.splitlines()) <= line_limit:
                break
            oldest = active_rows.pop(0)
            parsed = _parse_h_row(oldest)
            hid = parsed[0] if parsed else oldest[:5]
            last_col = parsed[2] if parsed else ""
            m_date = DATE_IN_TEXT.search(last_col) or DATE_IN_TEXT.search(oldest)
            ym = m_date.group(1) if m_date else core.today()[:7]
            shard_buckets.setdefault(ym, {})[hid] = oldest
            if ym not in shard_months:
                shard_months = sorted([*shard_months, ym])
        for ym, rows_map in sorted(shard_buckets.items()):
            shard_file = completed_dir / f"harness-changelog-{ym}.md"
            prev_map: dict[str, str] = {}
            if shard_file.is_file():
                for line in shard_file.read_text(encoding="utf-8").splitlines():
                    p_row = _parse_h_row(line)
                    if p_row:
                        prev_map[p_row[0]] = line.strip()
            prev_map.update(rows_map)
            ordered = [v for _, v in sorted(prev_map.items(), key=lambda kv: int(kv[0].split("-")[1]))]
            shard_content = (
                f"---\nstatus: done\nupdated: {core.today()}\n---\n\n"
                f"# harness 改进归档分片（{ym}）\n\n"
                "| 编号 | 现象 | 证据 | 建议 | 状态 |\n|---|---|---|---|---|\n"
                + "\n".join(ordered)
                + "\n"
            )
            shard_file.write_text(shard_content, encoding="utf-8")
        candidate_text = _render_changelog(active_rows, shard_months)

    changelog_path.write_text(candidate_text, encoding="utf-8")

    # 确保 docs/exec-plans/README.md 链接了 completed/harness-changelog.md
    exec_readme = core.ROOT / "docs" / "exec-plans" / "README.md"
    if exec_readme.is_file():
        er_text = exec_readme.read_text(encoding="utf-8")
        if "completed/harness-changelog.md" not in er_text:
            er_lines = er_text.splitlines()
            inserted = False
            out_er = []
            for line in er_lines:
                out_er.append(line)
                if "harness-backlog.md" in line and not inserted:
                    out_er.append("- [completed/harness-changelog.md](completed/harness-changelog.md)：已修复的 harness 改进归档。")
                    inserted = True
            if not inserted:
                out_er.append("- [completed/harness-changelog.md](completed/harness-changelog.md)：已修复的 harness 改进归档。")
            er_text = _update_frontmatter("\n".join(out_er) + "\n", updated=core.today())
            exec_readme.write_text(er_text, encoding="utf-8")

    next_hid = f"H-{max_num + 1:03d}"
    note_line = f"已修复条目归档于 [completed/harness-changelog.md](completed/harness-changelog.md)（下一可用编号：`{next_hid}`）。"
    rebuilt: list[str] = []
    inserted_note = False
    for line in kept_lines:
        if not inserted_note and line.lstrip().startswith("| 编号"):
            rebuilt.append(note_line)
            rebuilt.append("")
            inserted_note = True
        rebuilt.append(line)
    if not inserted_note:
        rebuilt.append("")
        rebuilt.append(note_line)
    new_backlog = _update_frontmatter("\n".join(rebuilt).rstrip("\n") + "\n", updated=core.today())
    backlog_path.write_text(new_backlog, encoding="utf-8")
    return len(to_archive)


def run_archive(*, keep_done: int | None = None, keep_inbox: int = 0, dry_run: bool = False) -> dict[str, int]:
    policy = core.load_policy()
    if keep_done is None:
        keep_done = int(policy.get("tasks_done_keep", 0))
    data = tasks.load()
    n_specs = _archive_specs(data, dry_run=dry_run)
    n_tasks = _archive_tasks(data, keep_done=keep_done, dry_run=dry_run)
    n_backlog = _archive_backlog(dry_run=dry_run)
    n_inbox = tasks.archive_inbox(keep=keep_inbox, dry_run=dry_run)
    summary = {"specs": n_specs, "tasks": n_tasks, "backlog": n_backlog, "inbox": n_inbox}
    if not dry_run and any(summary.values()):
        core.log_event("archive", **summary)
    return summary


# ---------- 统计（hx stats） ----------

def _classify_deny(reason: str) -> str:
    m = RULE_ID_RE.match(reason)
    if m:
        return m.group(1)
    if "密钥类文件" in reason:
        return "secrets"
    if "由 hx 维护" in reason:
        return "machine-state"
    if "命令看起来会改动受保护路径" in reason:
        return "protected-cmd"
    if "受保护的 harness 文件" in reason:
        return "protected-path"
    if "仓库外的文件" in reason:
        return "outside-repo"
    return "other"


def collect_stats(*, days: int | None = 7, since: str | None = None, all_time: bool = False) -> dict:
    cutoff: str | None = None
    if not all_time:
        if since:
            s = since.strip()
            cutoff = (s + " 00:00") if len(s) == 10 else s
        elif days is not None and days > 0:
            cutoff = (datetime.now() - timedelta(days=days)).strftime("%Y-%m-%d %H:%M")

    kinds: Counter[str] = Counter()
    denies: Counter[str] = Counter()
    failed_gates: Counter[str] = Counter()
    verify_counts = {"fast_pass": 0, "fast_fail": 0, "full_pass": 0, "full_fail": 0}
    stop_blocked = 0
    stop_without_receipt = 0
    hook_errors = 0
    run_seconds: list[float] = []
    run_turns: list[float] = []
    run_tokens: Counter[str] = Counter()

    if core.EVENTS.is_file():
        for raw_line in core.EVENTS.read_text(encoding="utf-8").splitlines():
            raw_line = raw_line.strip()
            if not raw_line:
                continue
            try:
                ev = json.loads(raw_line)
            except ValueError:
                continue
            at = str(ev.get("at") or "")
            if cutoff and at and at < cutoff:
                continue
            kind = str(ev.get("kind") or "unknown")
            kinds[kind] += 1
            if kind == "deny":
                denies[_classify_deny(str(ev.get("reason") or ""))] += 1
            elif kind == "verify":
                mode = "fast" if ev.get("mode") == "fast" else "full"
                passed = bool(ev.get("passed"))
                verify_counts[f"{mode}_{'pass' if passed else 'fail'}"] += 1
                for gname in ev.get("failed") or []:
                    failed_gates[str(gname)] += 1
            elif kind == "stop_blocked":
                stop_blocked += 1
            elif kind == "stop_without_receipt":
                stop_without_receipt += 1
            elif kind == "hook_error":
                hook_errors += 1
            elif kind == "review_run":
                secs = ev.get("wall_seconds", ev.get("duration_seconds"))
                if isinstance(secs, (int, float)):
                    run_seconds.append(float(secs))
                if isinstance(ev.get("num_turns"), (int, float)):
                    run_turns.append(float(ev["num_turns"]))
                for k, v in (ev.get("usage") or {}).items():
                    if isinstance(v, (int, float)) and not isinstance(v, bool):
                        run_tokens[str(k)] += v

    review_counts = {"approve": 0, "request_changes": 0, "invalid": 0}
    finding_counts = {"blocker": 0, "major": 0, "minor": 0}
    finding_files: Counter[str] = Counter()
    if tasks.REVIEWS.is_dir():
        for rf in sorted(tasks.REVIEWS.glob("*.json")):
            rev = core.read_json(rf)
            if not isinstance(rev, dict):
                continue
            at = str(rev.get("at") or "")
            if not at:
                at = datetime.fromtimestamp(rf.stat().st_mtime).strftime("%Y-%m-%d %H:%M")
            if cutoff and at < cutoff:
                continue
            if rev.get("validation_errors"):
                review_counts["invalid"] += 1
                continue
            v = rev.get("verdict")
            if v in ("approve", "request_changes"):
                review_counts[v] += 1
            for fd in rev.get("findings") or []:
                if not isinstance(fd, dict):
                    continue
                sev = fd.get("severity")
                if sev in finding_counts:
                    finding_counts[sev] += 1
                fp = fd.get("file")
                if fp:
                    finding_files[str(fp)] += 1

    data = tasks.load()
    all_t: list[dict] = list(data.get("tasks") or [])
    if tasks.ARCHIVE.is_dir():
        for af in sorted(tasks.ARCHIVE.glob("tasks-*.json")):
            arch = core.read_json(af, {}) or {}
            all_t.extend(arch.get("tasks") or [])
    blocked_tasks = [
        {"id": t["id"], "title": t.get("title", ""), "attempts": t.get("attempts", 0), "reason": t.get("blocked_reason", "")}
        for t in all_t if t.get("status") == "blocked"
    ]
    high_retry_tasks = [
        {"id": t["id"], "title": t.get("title", ""), "attempts": t.get("attempts", 0), "status": t.get("status", "")}
        for t in all_t if int(t.get("attempts") or 0) >= 2
    ]

    return {
        "window_since": cutoff or "全部时间",
        "total_events": sum(kinds.values()),
        "kinds": dict(kinds.most_common()),
        "denies": dict(denies.most_common()),
        "verify": verify_counts,
        "failed_gates": dict(failed_gates.most_common()),
        "stop_blocked": stop_blocked,
        "stop_without_receipt": stop_without_receipt,
        "hook_errors": hook_errors,
        "reviews": {
            **review_counts,
            "findings": finding_counts,
            "top_files": dict(finding_files.most_common(5)),
        },
        "review_runs": {
            "count": kinds.get("review_run", 0),
            "avg_seconds": round(sum(run_seconds) / len(run_seconds), 1) if run_seconds else None,
            "max_seconds": max(run_seconds) if run_seconds else None,
            "avg_turns": round(sum(run_turns) / len(run_turns), 2) if run_turns else None,
            "tokens": dict(run_tokens),
        },
        "blocked_tasks": blocked_tasks,
        "high_retry_tasks": high_retry_tasks,
    }


def format_stats(st: dict) -> str:
    lines = [
        f"# harness 统计摘要（起点：{st['window_since']}）",
        f"- 事件总数：{st['total_events']} · 收尾拦截：{st['stop_blocked']} · 未验放行：{st['stop_without_receipt']} · 钩子异常：{st['hook_errors']}",
    ]
    v = st["verify"]
    lines.append(
        f"- 门禁运行：fast 通过 {v['fast_pass']} / 失败 {v['fast_fail']}；full 通过 {v['full_pass']} / 失败 {v['full_fail']}"
    )
    if st["failed_gates"]:
        fg = "，".join(f"{k}: {n}" for k, n in st["failed_gates"].items())
        lines.append(f"- 失败门禁分布：{fg}")
    else:
        lines.append("- 失败门禁分布：无")

    if st["denies"]:
        dn = "，".join(f"{k}: {n}" for k, n in st["denies"].items())
        lines.append(f"- 钩子 deny 分布：{dn}")
    else:
        lines.append("- 钩子 deny 分布：无")

    rv = st["reviews"]
    fd = rv["findings"]
    lines.append(
        f"- 审查记录：approve {rv['approve']} · request_changes {rv['request_changes']} · 拒收 {rv['invalid']} "
        f"（blocker {fd['blocker']} / major {fd['major']} / minor {fd['minor']}）"
    )
    if rv["top_files"]:
        tf = "，".join(f"{k}({n})" for k, n in rv["top_files"].items())
        lines.append(f"  审查问题高频文件：{tf}")
    rr = st.get("review_runs") or {}
    if rr.get("count"):
        tok = "，".join(f"{k} {v:,}" for k, v in (rr.get("tokens") or {}).items()) or "无记录"
        lines.append(f"- 审查耗时：{rr['count']} 次 · 平均 {rr['avg_seconds']} 秒 · 最长 {rr['max_seconds']} 秒 · "
                     f"平均轮次 {rr['avg_turns']} · token 合计：{tok}")
    else:
        lines.append("- 审查耗时：无记录")

    if st["blocked_tasks"]:
        lines.append("- 阻塞/熔断任务：")
        for bt in st["blocked_tasks"]:
            lines.append(f"  - {bt['id']}（尝试 {bt['attempts']} 次）：{bt['reason']}")
    else:
        lines.append("- 阻塞/熔断任务：无")
    return "\n".join(lines)
