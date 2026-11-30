"""按分支隔离的本机会话交接：启动简报聚合、轻量 Stop 判定与已删分支旧交接清理。

除显式调用 prune_stale() 外，本模块所有函数均为只读，不在仓库内写入任何文件。
"""
from __future__ import annotations

import re
from pathlib import Path

from . import checks, core

_UNSAFE = re.compile(r"[^A-Za-z0-9._-]+")
_STATUS_RE = re.compile(r"^\s*[-*]?\s*状态[：:]\s*(.+?)\s*$")
_ITEM_RE = re.compile(r"^\s*(?:[-*]|\d+\.)\s+(.+?)\s*$")
_DEFAULT_CFG = {"dir": ".handoffs", "max_lines": 60, "max_chars": 3000}


def _cfg(policy: dict | None = None) -> dict:
    p = policy or core.load_policy()
    return {**_DEFAULT_CFG, **(p.get("handoff") or {})}


def branch_slug(branch: str) -> str:
    """将 git 分支名转成单个安全文件名（不含路径分隔符或前导点）。"""
    raw = (branch or "").strip()
    if not raw or raw == "HEAD":
        return "HEAD"
    slug = raw.replace("/", "__").replace("\\", "__")
    slug = _UNSAFE.sub("-", slug).lstrip(".").strip("-")
    return slug or "HEAD"


def current_branch() -> str:
    r = core.git("rev-parse", "--abbrev-ref", "HEAD")
    name = r.stdout.strip() if r.returncode == 0 else ""
    if not name or name == "HEAD":
        sym = core.git("symbolic-ref", "--short", "HEAD")
        if sym.returncode == 0 and sym.stdout.strip():
            return sym.stdout.strip()
        return "HEAD"
    return name


def local_branches() -> list[str] | None:
    """返回本地分支列表；git 失败时返回 None，避免上游误判活跃分支已删除。"""
    r = core.git("for-each-ref", "--format=%(refname:short)", "refs/heads")
    if r.returncode != 0:
        return None
    return [line.strip() for line in r.stdout.splitlines() if line.strip()]


def handoff_dir(policy: dict | None = None) -> Path:
    return core.ROOT / _cfg(policy)["dir"]


def handoff_path(branch: str | None = None, policy: dict | None = None) -> Path:
    b = current_branch() if branch is None else branch
    return handoff_dir(policy) / f"{branch_slug(b)}.md"


def dirty_files(policy: dict | None = None) -> list[tuple[str, str]]:
    """返回工作区改动 [(XY, rel_path)]，排除本机交接目录本身。"""
    hdir = _cfg(policy)["dir"].rstrip("/")
    r = core.git("status", "--porcelain=v1", "-z", "-uall")
    if r.returncode != 0 or not r.stdout:
        return []
    tokens = r.stdout.split("\0")
    out: list[tuple[str, str]] = []
    i = 0
    while i < len(tokens):
        entry = tokens[i]
        if not entry:
            i += 1
            continue
        code, path = entry[:2], entry[3:]
        # git status -z 对重命名/复制输出两个以 NUL 分隔的路径，跳过旧路径
        i += 2 if ("R" in code or "C" in code) else 1
        norm = path.replace("\\", "/").rstrip("/")
        if norm == hdir or norm.startswith(hdir + "/"):
            continue
        out.append((code, norm))
    return out


def recent_commits(limit: int = 5) -> list[str]:
    r = core.git("log", f"-n{limit}", "--format=%h %cs %s")
    if r.returncode != 0:
        return []
    return [line.strip() for line in r.stdout.splitlines() if line.strip()]


def _head_commit_ts() -> int | None:
    r = core.git("log", "-1", "--format=%ct", "HEAD")
    if r.returncode != 0 or not r.stdout.strip():
        return None
    try:
        return int(r.stdout.strip())
    except ValueError:
        return None


def _ahead_of_base() -> int:
    base = core.base_ref()
    if not base or base == core.EMPTY_TREE:
        return 0
    r = core.git("rev-list", "--count", f"{base}..HEAD")
    if r.returncode != 0:
        return 0
    try:
        return int(r.stdout.strip())
    except ValueError:
        return 0


def active_exec_plans() -> list[tuple[str, str]]:
    plan_dir = core.ROOT / "docs" / "exec-plans" / "active"
    if not plan_dir.is_dir():
        return []
    out: list[tuple[str, str]] = []
    for p in sorted(plan_dir.glob("*.md")):
        if p.name == "README.md":
            continue
        title = p.stem
        try:
            for line in p.read_text(encoding="utf-8").splitlines():
                if line.startswith("# "):
                    title = line[2:].strip()
                    break
        except (OSError, UnicodeDecodeError):
            pass
        out.append((p.relative_to(core.ROOT).as_posix(), title))
    return out


def pending_spec_tasks() -> list[dict]:
    readme = core.ROOT / "docs" / "specs" / "README.md"
    if not readme.is_file():
        return []
    try:
        text = readme.read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError):
        return []
    return [row for row in checks.parse_spec_table(text) if row["status"].lower() != "done"]


def check_budget(path: Path, policy: dict | None = None) -> str | None:
    cfg = _cfg(policy)
    rel_p = f"{cfg['dir']}/{path.name}"
    try:
        text = path.read_text(encoding="utf-8")
    except UnicodeDecodeError:
        return f"交接文件 {rel_p} 不是合法 UTF-8 编码，请改用 UTF-8 覆写。"
    except OSError:
        return None
    lines = len(text.splitlines())
    chars = len(text)
    if lines > cfg["max_lines"] or chars > cfg["max_chars"]:
        return (
            f"交接文件 {rel_p} 当前 {lines} 行 / {chars} 字符，超出预算"
            f"（上限 {cfg['max_lines']} 行 / {cfg['max_chars']} 字符）。请覆写精简为当前现场快照，不要追加历史。"
        )
    return None


def summarize_handoff(path: Path) -> str:
    try:
        lines = path.read_text(encoding="utf-8").splitlines()
    except (OSError, UnicodeDecodeError):
        return "无法读取（非 UTF-8 或不可读）"
    status = ""
    next_step = ""
    in_next = False
    fallback = ""
    for raw in lines:
        s = raw.strip()
        if not s:
            continue
        if s.startswith("## "):
            in_next = "下一步" in s
            continue
        if s.startswith("#"):
            continue
        m_st = _STATUS_RE.match(s)
        if m_st and not status:
            status = m_st.group(1)
            continue
        if in_next and not next_step:
            m_it = _ITEM_RE.match(s)
            next_step = m_it.group(1) if m_it else s
            continue
        if not fallback and not s.startswith("- 更新时间"):
            fallback = s
    parts = []
    if status:
        parts.append(status)
    if next_step:
        parts.append(f"下一步：{next_step}")
    text = " | ".join(parts) if parts else (fallback or "（空）")
    return text[:120] + ("…" if len(text) > 120 else "")


def classify_handoffs(cur_branch: str, policy: dict | None = None) -> tuple[list[tuple[str, Path]], list[Path]]:
    """返回 (其他活跃本地分支交接 [(branch, path)], 已删分支遗留文件 [path])。"""
    hdir = handoff_dir(policy)
    if not hdir.is_dir():
        return [], []
    branches = local_branches()
    if branches is None:
        return [], []
    cur_slug = branch_slug(cur_branch)
    slug_to_branch = {branch_slug(b): b for b in branches}
    others: list[tuple[str, Path]] = []
    stale: list[Path] = []
    for p in sorted(hdir.glob("*.md")):
        stem = p.stem
        if stem == cur_slug:
            continue
        if stem in slug_to_branch:
            others.append((slug_to_branch[stem], p))
        elif stem != "HEAD":
            stale.append(p)
    return others, stale


def build_brief(policy: dict | None = None) -> str:
    """汇总当前分支 git 事实、任务表、执行计划、当前交接与其他活跃分支摘要（只读）。"""
    cfg = _cfg(policy)
    branch = current_branch()
    hf = handoff_path(branch, policy)
    hf_rel = f"{cfg['dir']}/{hf.name}"
    dirty = dirty_files(policy)
    commits = recent_commits(5)
    tasks = pending_spec_tasks()
    plans = active_exec_plans()
    others, stale = classify_handoffs(branch, policy)

    worktree_desc = "干净" if not dirty else f"{len(dirty)} 个改动文件"
    hf_desc = "已加载" if hf.is_file() else "未创建"
    out = [f"[会话启动简报] 分支：{branch} | 工作区：{worktree_desc} | 交接：{hf_rel}（{hf_desc}）"]

    if dirty:
        shown = ", ".join(p for _, p in dirty[:10])
        more = f"（其余 {len(dirty) - 10} 个略）" if len(dirty) > 10 else ""
        out.append(f"未提交改动：{shown}{more}")

    out.append("\n## 最近提交")
    out.extend([f"- {c}" for c in commits] if commits else ["- 无提交记录"])

    out.append("\n## 任务表未完成项（docs/specs/README.md）")
    if tasks:
        for t in tasks:
            out.append(f"- {t['id']} [{t['status']}] {t['title']}（依赖：{t['deps']}）")
    else:
        out.append("- 无（已登记任务全部完成）")

    out.append("\n## 进行中执行计划（docs/exec-plans/active/）")
    if plans:
        for rel_p, title in plans:
            out.append(f"- {rel_p}：{title}")
    else:
        out.append("- 无")

    out.append(f"\n## 当前分支交接（{hf_rel}）")
    if hf.is_file():
        budget_err = check_budget(hf, policy)
        if budget_err:
            out.append(f"[提醒] {budget_err}")
        head_ts = _head_commit_ts()
        try:
            hf_mtime = hf.stat().st_mtime
            if head_ts is not None and hf_mtime < head_ts:
                out.append("[提醒] 当前交接文件早于最新提交，请结合上方 git 记录核对。")
            text = hf.read_text(encoding="utf-8").strip()
        except UnicodeDecodeError:
            text = "（交接文件不是合法 UTF-8 编码，请改用 UTF-8 覆写）"
        except OSError:
            text = "（无法读取交接文件）"
        cap = cfg["max_chars"] + 500
        if len(text) > cap:
            text = text[:cap] + "\n…（已截断，请精简交接文件）"
        out.append(text or "（空）")
    else:
        out.append(f"尚无交接记录。完成改动或切换会话前，请按 harness/templates/handoff.md 写入 {hf_rel}。")

    if others:
        out.append("\n## 其他活跃分支交接")
        for b, p in others:
            out.append(f"- {b}：{summarize_handoff(p)}")

    if stale:
        out.append(f"\n[提示] 另有 {len(stale)} 份已删除分支的旧交接，可运行 `python harness/bin/hx.py handoff --prune` 清理。")
    return "\n".join(out)


def _effective_mtime(fp: Path) -> float | None:
    """返回路径的 mtime；路径已删除时沿父目录向上回退到最近的已存在祖先（止于 core.ROOT）。"""
    cur = fp
    root_resolved = core.ROOT.resolve()
    while not cur.exists():
        if cur.resolve() == root_resolved or cur.parent == cur:
            break
        cur = cur.parent
    try:
        return cur.stat().st_mtime if cur.exists() else None
    except OSError:
        return None


def stop_check(policy: dict | None = None) -> tuple[bool, str]:
    """轻量 Stop 检查（只读）：改动文件或分支新提交后确保当前分支交接已刷新且未超预算。"""
    cfg = _cfg(policy)
    branch = current_branch()
    hf = handoff_path(branch, policy)
    hf_rel = f"{cfg['dir']}/{hf.name}"

    if hf.is_file():
        budget_err = check_budget(hf, policy)
        if budget_err:
            return False, f"[hx-handoff] {budget_err}"

    dirty = dirty_files(policy)
    if dirty:
        if not hf.is_file():
            return (
                False,
                f"[hx-handoff] 你本轮改动了 {len(dirty)} 个文件，尚未创建当前分支交接文件 {hf_rel}。"
                f"请按 harness/templates/handoff.md 写入当前进展与下一步（不超过 {cfg['max_lines']} 行），然后结束回复。",
            )
        hf_mtime = hf.stat().st_mtime
        mtimes = [mt for _, rel_p in dirty if (mt := _effective_mtime(core.ROOT / rel_p)) is not None]
        if mtimes and hf_mtime < max(mtimes):
            return (
                False,
                f"[hx-handoff] 你改动了仓库文件，但交接文件 {hf_rel} 早于最新改动，尚未更新。"
                f"请覆写 {hf_rel} 记录当前进展与下一步，然后结束回复。",
            )
        return True, ""

    # 工作区干净：非主分支若有领先于基线的提交，要求交接不早于最新提交
    if branch not in ("main", "master") and _ahead_of_base() > 0:
        if not hf.is_file():
            return (
                False,
                f"[hx-handoff] 当前分支 {branch} 已有新提交，尚未创建交接文件 {hf_rel}。"
                f"请按 harness/templates/handoff.md 写入进展、验证结果与下一步，然后结束回复。",
            )
        head_ts = _head_commit_ts()
        if head_ts is not None and hf.stat().st_mtime < head_ts:
            return (
                False,
                f"[hx-handoff] 当前分支 {branch} 最新提交晚于交接文件 {hf_rel}。"
                f"请覆写 {hf_rel} 同步当前进展与下一步，然后结束回复。",
            )

    return True, ""


def prune_stale(policy: dict | None = None) -> list[Path]:
    """显式清理已删除本地分支对应的旧交接文件。"""
    if local_branches() is None:
        raise core.HxError("无法获取本地分支列表，已中止清理以避免误删活跃分支交接。")
    _, stale = classify_handoffs(current_branch(), policy)
    removed: list[Path] = []
    for p in stale:
        try:
            p.unlink()
            removed.append(p)
        except OSError:
            continue
    return removed
