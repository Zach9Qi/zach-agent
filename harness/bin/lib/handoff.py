"""git 即交接：SessionStart 只读简报，Stop 只在有未提交的已跟踪改动时拦一次（见 ADR-0016）。

本模块全部只读，不在仓库内写文件。交接文件只在“有未提交半成品”时由代理手写。
"""
from __future__ import annotations

import os
import re
import shutil
import subprocess
from pathlib import Path

from . import checks, core

_UNSAFE = re.compile(r"[^A-Za-z0-9._-]+")
_TASK_ID = re.compile(r"(?<![A-Za-z0-9])(T-\d+)(?![A-Za-z0-9])", re.IGNORECASE)
_EXACT_TASK_ID = re.compile(r"^T-\d+$", re.IGNORECASE)
# 只取任务表每行的前两格（编号、规格链接），不依赖状态等其余列
_SPEC_ROW = re.compile(r"^\|\s*(T-\d+)\s*\|\s*\[([^\]]+)\]\(([^)\s]+)\)")
_MAIN = ("main", "master")
_DEFAULT_CFG = {"dir": ".handoffs", "max_lines": 20}


def _cfg(policy: dict | None) -> dict:
    return {**_DEFAULT_CFG, **((policy or core.load_policy()).get("handoff") or {})}


def branch_slug(branch: str) -> str:
    """分支名转单个安全文件名：`/` 转 `__`，不含路径分隔符或前导点。"""
    raw = (branch or "").strip()
    if not raw or raw == "HEAD":
        return "HEAD"
    slug = _UNSAFE.sub("-", raw.replace("/", "__").replace("\\", "__")).lstrip(".").strip("-")
    return slug or "HEAD"


def current_branch() -> str:
    return core.current_branch() or "HEAD"


def handoff_path(policy: dict | None = None, branch: str | None = None) -> Path:
    return core.ROOT / _cfg(policy)["dir"] / f"{branch_slug(branch or current_branch())}.md"


def prefetch_path(task_id: str) -> Path | None:
    """任务预取调研简报路径（存于共享 .git/hx-prefetch/，跨 worktree 复用且不污染工作区）。"""
    tid = (task_id or "").strip().upper()
    if not _EXACT_TASK_ID.match(tid):
        return None
    cdir = core.common_dir()
    if cdir is None or not cdir.is_dir():
        return None
    return cdir / "hx-prefetch" / f"{tid}.md"


def _existing_prefetch(task_id: str) -> Path | None:
    pf = prefetch_path(task_id)
    if pf is None:
        return None
    try:
        return pf if pf.is_file() else None
    except OSError:
        return None


def dirty_files() -> list[str]:
    """未提交的已跟踪文件改动（含暂存），不含未跟踪文件。"""
    r = core.git("status", "--porcelain=v1", "-z", "--untracked-files=no")
    tokens = r.stdout.split("\0") if r.returncode == 0 else []
    out: list[str] = []
    i = 0
    while i < len(tokens):
        entry = tokens[i]
        i += 1
        if len(entry) < 4:
            continue
        if "R" in entry[:2] or "C" in entry[:2]:
            i += 1  # -z 输出中重命名/复制的原路径占下一个 token
        out.append(entry[3:])
    return out


def pr_label(branch: str) -> str:
    """当前分支对应的 PR（如 `#12 OPEN`）；没有 gh、无 PR 或超时都返回空串。"""
    if branch in (*_MAIN, "HEAD") or os.environ.get("HX_NO_GH") or not shutil.which("gh"):
        return ""
    try:
        r = subprocess.run(["gh", "pr", "view", branch, "--json", "number,state", "-q", '"#\\(.number) \\(.state)"'],
                           cwd=core.ROOT, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=5)
    except (OSError, subprocess.SubprocessError):
        return ""
    return r.stdout.strip() if r.returncode == 0 else ""


def spec_tasks() -> list[dict]:
    """按任务表顺序返回 [{id, title, spec, status}]，状态取自各 spec 的 frontmatter。"""
    readme = core.ROOT / "docs" / "specs" / "README.md"
    try:
        lines = readme.read_text(encoding="utf-8").splitlines()
    except (OSError, UnicodeDecodeError):
        return []
    out = []
    for line in lines:
        m = _SPEC_ROW.match(line.strip())
        if not m:
            continue
        spec = readme.parent / m.group(3)
        try:
            meta = checks.frontmatter(spec.read_text(encoding="utf-8")) or {}
        except (OSError, UnicodeDecodeError):
            meta = {}
        out.append({"id": m.group(1), "title": m.group(2).strip(), "spec": f"docs/specs/{m.group(3)}",
                    "status": str(meta.get("status", "?")).lower()})
    return out


def _head_commit_ts() -> float | None:
    """HEAD 提交的 committer 时间戳（秒）；无提交或 git 失败时返回 None。"""
    r = core.git("log", "-1", "--format=%ct", "HEAD")
    if r.returncode != 0:
        return None
    try:
        return float(r.stdout.strip())
    except ValueError:
        return None


def build_brief(policy: dict | None = None) -> str:
    cfg = _cfg(policy)
    branch = current_branch()
    hf = handoff_path(policy, branch)
    pr = pr_label(branch)
    dirty = dirty_files()
    out = [f"[会话启动简报] 分支：{branch}{f'（PR {pr}）' if pr else ''} | 未提交的已跟踪改动：{len(dirty)} 个"]

    head = core.head()
    on_branch = False
    base = core.EMPTY_TREE
    if branch not in _MAIN and head is not None:
        base = core.base_ref()
        on_branch = base not in (head, core.EMPTY_TREE)

    log_lines: list[str] = []
    log_head_ts: float | None = None
    if head is not None:
        log = core.git("log", "-3", "--format=%ct\x1f- %h %cs %s", *([f"{base}..HEAD"] if on_branch else []))
        if log.returncode == 0 and log.stdout.strip():
            for raw_line in log.stdout.splitlines():
                ts_str, sep, entry = raw_line.partition("\x1f")
                if not sep:
                    continue
                if log_head_ts is None:
                    try:
                        log_head_ts = float(ts_str.strip())
                    except ValueError:
                        pass
                log_lines.append(entry)
    if log_lines:
        out.append("\n## 本分支相对 main 的最近提交" if on_branch else "\n## 最近提交")
        out.append("\n".join(log_lines))

    tasks = spec_tasks()
    m = _TASK_ID.search(branch)
    current = next((t for t in tasks if m and t["id"].upper() == m.group(1).upper()), None)
    if current:
        out.append(f"当前任务：{current['id']} [{current['status']}] {current['title']}（{current['spec']}）")
        if current["status"] != "done":
            pf = _existing_prefetch(current["id"])
            if pf is not None:
                out.append(f"预取调研：{pf.as_posix()}（开写前直接读取）")
    pending = [t for t in tasks if t["status"] != "done"][:3]
    if pending:
        out.append("\n## 未完成任务（按任务表顺序，前 3 个）")
        for t in pending:
            pf = _existing_prefetch(t["id"])
            tag = f" [已预取: {pf.as_posix()}]" if pf is not None else ""
            out.append(f"- {t['id']} [{t['status']}] {t['title']}（{t['spec']}）{tag}")

    if hf.is_file():
        if dirty or head is None:
            head_ts = None
        elif log_head_ts is not None:
            head_ts = log_head_ts
        else:
            head_ts = _head_commit_ts()
        try:
            stale = not dirty and head_ts is not None and hf.stat().st_mtime < head_ts
            text = None if stale else hf.read_text(encoding="utf-8", errors="replace").strip()
        except OSError:
            text = None
        if text is not None:
            out.append(f"\n## 交接（{cfg['dir']}/{hf.name}）\n{text or '（空）'}")
    return "\n".join(out)


def _change_mtime(rel_path: str) -> float:
    """改动时间；文件已删除时取最近一级仍存在的父目录（删除会更新父目录 mtime）。"""
    p = core.ROOT / rel_path
    while not p.exists() and p != core.ROOT and p.parent != p:
        p = p.parent
    return p.stat().st_mtime


def stop_check(policy: dict | None = None) -> tuple[bool, str]:
    """没有未提交的已跟踪改动，或交接文件不早于全部改动时放行；否则返回拦截原因。"""
    dirty = dirty_files()
    if not dirty:
        return True, ""
    branch = current_branch()
    hf = handoff_path(policy, branch)
    if hf.is_file() and all(_change_mtime(p) <= hf.stat().st_mtime for p in dirty):
        return True, ""
    cfg = _cfg(policy)
    commit_hint = "先拉任务分支再提交" if branch in _MAIN else "提交到当前分支（WIP 提交可以）"
    return False, (
        f"[hx-handoff] 工作区有 {len(dirty)} 个未提交的已跟踪文件改动。结束前二选一：{commit_hint}；"
        f"或写交接 {cfg['dir']}/{hf.name}（≤ {cfg['max_lines']} 行，只写未提交改动的意图、卡点和下一步）。"
    )
