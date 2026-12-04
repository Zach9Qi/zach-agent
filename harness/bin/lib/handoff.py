"""按分支与 worktree 隔离的本机会话交接：薄启动简报、轻量 Stop 判定与已删分支旧交接清理。

除显式调用 prune_stale() 外，本模块所有函数均为只读，不在仓库内写入任何文件。
"""
from __future__ import annotations

import re
from pathlib import Path

from . import checks, core

_UNSAFE = re.compile(r"[^A-Za-z0-9._-]+")
_STATUS_RE = re.compile(r"^\s*[-*]?\s*状态[：:]\s*(.+?)\s*$")
_ITEM_RE = re.compile(r"^\s*(?:[-*]|\d+\.)\s+(.+?)\s*$")
_TASK_ID_RE = re.compile(r"(?<![A-Za-z0-9])(T-\d+)(?![A-Za-z0-9])", re.IGNORECASE)
_NONE_VALUES = frozenset({"无", "无。", "暂无", "none", "n/a", "-", "—"})
_DEFAULT_CFG = {"dir": ".handoffs", "max_lines": 30, "max_chars": 1500}


def _cfg(policy: dict | None = None) -> dict:
    p = policy or core.load_policy()
    return {**_DEFAULT_CFG, **(p.get("handoff") or {})}


def _clip_flagged(text: str, limit: int) -> tuple[str, bool]:
    s = " ".join(text.split())
    if len(s) > limit:
        return s[:limit] + "…", True
    return s, False


def _clip(text: str, limit: int) -> str:
    return _clip_flagged(text, limit)[0]


def _is_none_value(text: str) -> bool:
    s = text.strip().strip("（）()").lower()
    return not s or s in _NONE_VALUES


def is_linked_worktree() -> bool:
    """判断当前工作区是否为独立 git worktree（linked worktree 的 .git 为文件而非目录）。"""
    return (core.ROOT / ".git").is_file()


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
    """各工作区（含独立 worktree）各自隔离其根目录下的 .handoffs/。"""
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


def branch_commits(limit: int = 3) -> tuple[list[str], int]:
    """返回当前分支相对基线的未合并提交 (最多 limit 条, 总领先数)。"""
    base = core.base_ref()
    head = core.head()
    if not head or not base or base == core.EMPTY_TREE or base == head:
        return [], 0
    ahead = _ahead_of_base()
    if ahead <= 0:
        return [], 0
    r = core.git("log", f"-n{limit}", "--format=%h %cs %s", f"{base}..HEAD")
    if r.returncode != 0:
        return [], ahead
    return [line.strip() for line in r.stdout.splitlines() if line.strip()], ahead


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


def _all_spec_tasks() -> list[dict]:
    readme = core.ROOT / "docs" / "specs" / "README.md"
    if not readme.is_file():
        return []
    try:
        text = readme.read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError):
        return []
    return checks.parse_spec_table(text)


def pending_spec_tasks() -> list[dict]:
    return [row for row in _all_spec_tasks() if row["status"].lower() != "done"]


def match_branch_task(branch: str) -> dict | None:
    """从分支名提取 T-xxx 并匹配任务表中的对应条目，找不到返回 None。"""
    m = _TASK_ID_RE.search(branch or "")
    if not m:
        return None
    tid = m.group(1).upper()
    for row in _all_spec_tasks():
        if row["id"].upper() == tid:
            return row
    return None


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


def _extract_handoff_digest(text: str) -> tuple[list[str], bool]:
    """从交接正文提取接手最小状态，并返回 (摘要行列表, 是否相对原文存在省略或截断)。"""
    status = ""
    blockers: list[str] = []
    next_steps: list[str] = []
    decisions: list[str] = []
    fallback: list[str] = []
    section = "head"
    seen_title = False
    omitted = False

    for raw in text.splitlines():
        s = raw.strip()
        if not s:
            continue
        if s.startswith("## "):
            heading = s[3:].strip()
            if "下一步" in heading:
                section = "next"
            elif "待人类决定" in heading:
                section = "decide"
            elif "现场" in heading or "阻塞" in heading:
                section = "block"
            else:
                # 跳过旧模板的“当前进展”“关键上下文与坑”等历史长段落
                section = "other"
            continue
        if s.startswith("# "):
            if not seen_title and section == "head" and not status and not fallback:
                seen_title = True
                continue
            omitted = True
            continue
        if s.startswith("#"):
            omitted = True
            continue
        m_st = _STATUS_RE.match(s)
        if m_st:
            if not status:
                status, clipped = _clip_flagged(m_st.group(1), 140)
                omitted = omitted or clipped
            else:
                omitted = True
            continue
        if s.startswith("- 更新时间") or s.startswith("* 更新时间"):
            continue
        m_it = _ITEM_RE.match(s)
        item = m_it.group(1) if m_it else s
        if _is_none_value(item):
            continue
        if section == "block":
            if len(blockers) < 2:
                val, clipped = _clip_flagged(item, 120)
                blockers.append(val)
                omitted = omitted or clipped
            else:
                omitted = True
        elif section == "next":
            if len(next_steps) < 3:
                val, clipped = _clip_flagged(item, 140)
                next_steps.append(val)
                omitted = omitted or clipped
            else:
                omitted = True
        elif section == "decide":
            if len(decisions) < 3:
                val, clipped = _clip_flagged(item, 140)
                decisions.append(val)
                omitted = omitted or clipped
            else:
                omitted = True
        elif section == "head":
            if len(fallback) < 2:
                val, clipped = _clip_flagged(item, 100)
                fallback.append(val)
                omitted = omitted or clipped
            else:
                omitted = True
        else:
            omitted = True

    lines: list[str] = []
    if status:
        lines.append(f"- 状态：{status}")
    for b in blockers:
        lines.append(f"- 现场与阻塞：{b}")
    if len(next_steps) == 1:
        lines.append(f"- 下一步：{next_steps[0]}")
    elif next_steps:
        lines.append("- 下一步：")
        for idx, step in enumerate(next_steps, 1):
            lines.append(f"  {idx}. {step}")
    if len(decisions) == 1:
        lines.append(f"- 待人类决定：{decisions[0]}")
    elif decisions:
        lines.append("- 待人类决定：")
        for d in decisions:
            lines.append(f"  - {d}")
    if lines and fallback:
        omitted = True
    if not lines:
        lines = [f"- {x}" for x in fallback] if fallback else ["（空）"]
    return lines, omitted


def extract_handoff_digest(text: str) -> list[str]:
    """从交接正文仅提取接手最小状态（状态、现场与阻塞、下一步、待人类决定），屏蔽历史明细段。"""
    return _extract_handoff_digest(text)[0]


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
    return _clip(text, 120)


def classify_handoffs(cur_branch: str, policy: dict | None = None) -> tuple[list[tuple[str, Path]], list[Path]]:
    """返回当前工作区 .handoffs/ 中的 (其他活跃本地分支交接 [(branch, path)], 已删分支遗留文件 [path])。"""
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


def _append_handoff_section(out: list[str], hf: Path, hf_rel: str, cfg: dict, policy: dict | None, *, full: bool) -> None:
    if not hf.is_file():
        out.append(f"交接未创建：改动或切换会话前按 harness/templates/handoff.md 写入 {hf_rel}。")
        return
    title = f"\n## 当前分支交接（{hf_rel}）" if full else f"\n## 当前分支交接摘要（{hf_rel}）"
    out.append(title)
    budget_err = check_budget(hf, policy)
    if budget_err:
        out.append(f"[提醒] {budget_err}")
    head_ts = _head_commit_ts()
    try:
        hf_mtime = hf.stat().st_mtime
        if head_ts is not None and hf_mtime < head_ts:
            out.append("[提醒] 当前交接文件早于最新提交，请结合 git 记录核对。")
        text = hf.read_text(encoding="utf-8").strip()
    except UnicodeDecodeError:
        out.append("（交接文件不是合法 UTF-8 编码，请改用 UTF-8 覆写）")
        return
    except OSError:
        out.append("（无法读取交接文件）")
        return

    if full:
        cap = cfg["max_chars"] + 500
        if len(text) > cap:
            text = text[:cap] + "\n…（已截断，请精简交接文件）"
        out.append(text or "（空）")
    else:
        digest_lines, omitted = _extract_handoff_digest(text)
        out.extend(digest_lines)
        if omitted:
            out.append(f"完整交接：{hf_rel}（摘要有省略，需细节时按需读取或运行 `python harness/bin/hx.py handoff --full`）")
        else:
            out.append(f"完整交接：上方已完整展示，无需重读 {hf_rel}")


def build_brief(
    policy: dict | None = None,
    *,
    full: bool = False,
    include_all: bool = False,
    compact: bool = False,
) -> str:
    """汇总按分支裁剪的薄启动简报（只读）；支持 --full 展开当前交接正文、--all 展开同工作区多分支与全局任务。"""
    cfg = _cfg(policy)
    branch = current_branch()
    is_main = branch in ("main", "master")
    hf = handoff_path(branch, policy)
    hf_rel = f"{cfg['dir']}/{hf.name}"
    dirty = dirty_files(policy)

    wt_tag = "（独立 worktree）" if is_linked_worktree() else ""
    worktree_desc = "干净" if not dirty else f"{len(dirty)} 个改动文件"
    hf_desc = "已加载" if hf.is_file() else "未创建"
    out = [f"[会话启动简报] 分支：{branch}{wt_tag} | 工作区：{worktree_desc} | 交接：{hf_rel}（{hf_desc}）"]

    if dirty:
        dirty_limit = 5 if compact else 10
        shown = ", ".join(p for _, p in dirty[:dirty_limit])
        more = f"（其余 {len(dirty) - dirty_limit} 个略）" if len(dirty) > dirty_limit else ""
        out.append(f"未提交改动：{shown}{more}")

    if compact:
        _append_handoff_section(out, hf, hf_rel, cfg, policy, full=False)
        return "\n".join(out)

    # 提交摘要：main 只锚定最新 1 条；特性分支只列尚未合入基线的提交（上限 3 条）
    if is_main:
        latest = recent_commits(1)
        if latest:
            out.append(f"最新提交：{latest[0]}")
    else:
        commits, ahead = branch_commits(3)
        if commits:
            suffix = f"（共 {ahead} 条，仅列最近 {len(commits)} 条）" if ahead > len(commits) else ""
            out.append(f"\n## 本分支未合并提交{suffix}")
            out.extend(f"- {c}" for c in commits)

    # 任务与执行计划：main 或 --all 时按需显示全局待办与进行中计划（空时省略）；特性分支仅匹配自身对应 spec
    if is_main or include_all:
        tasks = pending_spec_tasks()
        if tasks:
            out.append("\n## 待办任务（docs/specs/README.md）")
            for t in tasks:
                out.append(f"- {t['id']} [{t['status']}] {t['title']}（依赖：{t['deps']}）")
        plans = active_exec_plans()
        if len(plans) == 1:
            rel_p, title = plans[0]
            out.append(f"进行中计划：{rel_p}（{title}）")
        elif plans:
            out.append("\n## 进行中执行计划（docs/exec-plans/active/）")
            for rel_p, title in plans:
                out.append(f"- {rel_p}：{title}")
    else:
        matched = match_branch_task(branch)
        if matched:
            spec_rel = matched["spec"]
            if not spec_rel.startswith("docs/specs/"):
                spec_rel = f"docs/specs/{spec_rel}"
            out.append(f"当前任务：{matched['id']} [{matched['status']}] {matched['title']}（{spec_rel}）")

    _append_handoff_section(out, hf, hf_rel, cfg, policy, full=full)

    others, stale = classify_handoffs(branch, policy)
    if others:
        if include_all:
            out.append("\n## 同工作区其他活跃分支交接")
            for b, p in others:
                out.append(f"- {b}：{summarize_handoff(p)}")
        else:
            out.append(
                f"\n[提示] 同工作区另有 {len(others)} 份其他分支交接，查看：`python harness/bin/hx.py handoff --all`"
            )

    if stale:
        out.append(
            f"[提示] 同工作区另有 {len(stale)} 份已删除分支的旧交接，可运行 `python harness/bin/hx.py handoff --prune` 清理。"
        )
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


# 本轮开始时间的容差：git 提交时间按秒取整，且文件 mtime 与会话日志时间可能有亚秒级偏差，宁可多查不漏查
_TURN_SLACK_SECONDS = 2.0


def _head_reflog_mtime() -> float | None:
    """当前工作区 HEAD reflog 的 mtime：commit/checkout/switch/reset/merge/rebase/pull 都会追加，只读查询不会。"""
    r = core.git("rev-parse", "--git-path", "logs/HEAD")
    if r.returncode != 0 or not r.stdout.strip():
        return None
    p = Path(r.stdout.strip())
    if not p.is_absolute():
        p = core.ROOT / p
    try:
        return p.stat().st_mtime
    except OSError:
        return None


def _changed_since(since: float, hf: Path, policy: dict | None) -> bool:
    """本轮开始（since）之后，工作区改动、HEAD 移动/提交或当前分支交接是否有任何变化。"""
    threshold = since - _TURN_SLACK_SECONDS
    if hf.is_file() and hf.stat().st_mtime >= threshold:
        return True
    for ts in (_head_commit_ts(), _head_reflog_mtime()):
        if ts is not None and ts >= threshold:
            return True
    for code, rel_p in dirty_files(policy):
        target = core.ROOT / rel_p
        stamps = [_effective_mtime(target)]
        if "R" in code or "C" in code:
            # 重命名不改文件 mtime，只更新目标父目录的 mtime
            stamps.append(_effective_mtime(target.parent))
        if any(mt is not None and mt >= threshold for mt in stamps):
            return True
    return False


def _find_misnamed_handoff(hf: Path, policy: dict | None) -> Path | None:
    """检测 .handoffs/ 中把分支 '/' 错写成单连字符 '-' 的同名交接文件（如 docs-T-030.md vs docs__T-030.md）。"""
    if "__" not in hf.stem:
        return None
    hdir = handoff_dir(policy)
    if not hdir.is_dir():
        return None
    target_norm = hf.stem.replace("__", "-")
    for cand in sorted(hdir.glob("*.md")):
        if cand.name != hf.name and cand.stem.replace("__", "-") == target_norm:
            return cand
    return None


def _missing_handoff_reason(hf: Path, hf_rel: str, cfg: dict, policy: dict | None, default_msg: str) -> str:
    misnamed = _find_misnamed_handoff(hf, policy)
    if misnamed is not None:
        mis_rel = f"{cfg['dir']}/{misnamed.name}"
        return (
            f"[hx-handoff] 检测到疑似写错分支分隔符的交接文件 {mis_rel}（`/` 应映射为 `__`）；"
            f"请改写为 {hf_rel}（可用 `python harness/bin/hx.py handoff --path` 获取准确路径）"
            "并删除错名文件，然后结束回复。"
        )
    return default_msg


def stop_check(policy: dict | None = None, since: float | None = None) -> tuple[bool, str]:
    """轻量 Stop 检查（只读）：改动文件或分支新提交后确保当前分支交接已刷新且未超预算。

    since 为本轮用户消息的时间戳：给出时，本轮开始后仓库没有任何变化（如只读排查、
    其他会话留下的旧改动）直接放行，不要求本会话代写交接。
    """
    cfg = _cfg(policy)
    branch = current_branch()
    hf = handoff_path(branch, policy)
    hf_rel = f"{cfg['dir']}/{hf.name}"

    if since is not None and not _changed_since(since, hf, policy):
        return True, ""

    if hf.is_file():
        budget_err = check_budget(hf, policy)
        if budget_err:
            return False, f"[hx-handoff] {budget_err}"

    dirty = dirty_files(policy)
    if dirty:
        if not hf.is_file():
            return (
                False,
                _missing_handoff_reason(
                    hf,
                    hf_rel,
                    cfg,
                    policy,
                    f"[hx-handoff] 你本轮改动了 {len(dirty)} 个文件，尚未创建当前分支交接文件 {hf_rel}。"
                    f"请按 harness/templates/handoff.md 写入当前现场与下一步（不超过 {cfg['max_lines']} 行），然后结束回复。",
                ),
            )
        hf_mtime = hf.stat().st_mtime
        mtimes = [mt for _, rel_p in dirty if (mt := _effective_mtime(core.ROOT / rel_p)) is not None]
        if mtimes and hf_mtime < max(mtimes):
            return (
                False,
                f"[hx-handoff] 你改动了仓库文件，但交接文件 {hf_rel} 早于最新改动，尚未更新。"
                f"请覆写 {hf_rel} 记录当前现场与下一步，然后结束回复。",
            )
        return True, ""

    # 工作区干净：非主分支若有领先于基线的提交，要求交接不早于最新提交
    if branch not in ("main", "master") and _ahead_of_base() > 0:
        if not hf.is_file():
            return (
                False,
                _missing_handoff_reason(
                    hf,
                    hf_rel,
                    cfg,
                    policy,
                    f"[hx-handoff] 当前分支 {branch} 已有新提交，尚未创建交接文件 {hf_rel}。"
                    f"请按 harness/templates/handoff.md 写入现场与下一步（不超过 {cfg['max_lines']} 行），然后结束回复。",
                ),
            )
        head_ts = _head_commit_ts()
        if head_ts is not None and hf.stat().st_mtime < head_ts:
            return (
                False,
                f"[hx-handoff] 当前分支 {branch} 最新提交晚于交接文件 {hf_rel}。"
                f"请在提交后覆写 {hf_rel} 同步当前现场与下一步，然后结束回复。",
            )

    return True, ""


def prune_stale(policy: dict | None = None) -> list[Path]:
    """显式清理当前工作区 .handoffs/ 中已删除本地分支对应的旧交接文件。"""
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
