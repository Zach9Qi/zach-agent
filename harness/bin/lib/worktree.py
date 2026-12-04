"""多会话并行 worktree 管理：统一在主仓库同级 <repo>-wt/ 下创建、列举与移除隔离工作区。

零仓库内状态文件；直接调用原生 git worktree。
"""
from __future__ import annotations

from pathlib import Path

from . import core, handoff

PROTECTED_BRANCHES = frozenset({"main", "master"})


def primary_repo_root() -> Path:
    """返回主仓库工作区根目录（即使当前处在某个子 worktree 中也不会嵌套）。"""
    r = core.git("rev-parse", "--path-format=absolute", "--git-common-dir")
    if r.returncode == 0 and r.stdout.strip():
        common = Path(r.stdout.strip()).resolve()
        if common.name == ".git":
            return common.parent
    return core.ROOT.resolve()


def default_worktree_path(branch: str) -> Path:
    primary = primary_repo_root()
    slug = handoff.branch_slug(branch)
    return primary.parent / f"{primary.name}-wt" / slug


def _branch_exists(branch: str) -> bool:
    r = core.git("show-ref", "--verify", "--quiet", f"refs/heads/{branch}")
    return r.returncode == 0


def _validate_branch(branch: str) -> str:
    b = (branch or "").strip()
    if not b:
        raise core.HxError("分支名不能为空。")
    if b in PROTECTED_BRANCHES:
        raise core.HxError(f"禁止为保护分支 {b} 创建并行 worktree，请使用特性分支（如 task/T-011-keychain）。")
    chk = core.git("check-ref-format", "--branch", b)
    if chk.returncode != 0:
        raise core.HxError(f"非法分支名：{b!r}")
    return b


def list_worktrees() -> list[dict]:
    """解析 `git worktree list --porcelain`，返回 [{path, head, branch, is_primary}]。"""
    r = core.git("worktree", "list", "--porcelain")
    if r.returncode != 0:
        raise core.HxError(f"列出 worktree 失败：{r.stderr.strip() or r.stdout.strip()}")
    primary = primary_repo_root()
    items: list[dict] = []
    cur: dict = {}
    for raw in r.stdout.splitlines() + [""]:
        line = raw.strip()
        if not line:
            if cur.get("path"):
                p = Path(cur["path"]).resolve()
                items.append({
                    "path": p,
                    "head": cur.get("head", ""),
                    "branch": cur.get("branch", "(detached)"),
                    "is_primary": p == primary,
                })
            cur = {}
            continue
        if line.startswith("worktree "):
            cur["path"] = line[len("worktree "):].strip()
        elif line.startswith("HEAD "):
            cur["head"] = line[len("HEAD "):].strip()[:8]
        elif line.startswith("branch "):
            ref = line[len("branch "):].strip()
            cur["branch"] = ref.removeprefix("refs/heads/")
    return items


def add_worktree(branch: str, base: str | None = None, dest: str | None = None) -> tuple[Path, str, bool]:
    """创建隔离 worktree，返回 (目录路径, 分支名, 是否新建分支)。"""
    b = _validate_branch(branch)
    target = Path(dest).resolve() if dest else default_worktree_path(b)
    if target.exists():
        raise core.HxError(f"目标目录已存在：{target}。请更换 --path 或先清理旧 worktree。")
    target.parent.mkdir(parents=True, exist_ok=True)

    exists = _branch_exists(b)
    if exists:
        r = core.git("worktree", "add", str(target), b)
    else:
        start = base
        if not start:
            start = "main" if _branch_exists("main") else "HEAD"
        r = core.git("worktree", "add", "-b", b, str(target), start)
    if r.returncode != 0:
        raise core.HxError(f"创建 worktree 失败：{r.stderr.strip() or r.stdout.strip()}")
    return target, b, not exists


def remove_worktree(target: str, force: bool = False) -> tuple[Path, str]:
    """按分支名或路径移除非主 worktree，返回 (被移除路径, 对应分支)。"""
    key = (target or "").strip()
    if not key:
        raise core.HxError("请指定要移除的分支名或 worktree 目录路径。")
    items = list_worktrees()
    key_path = Path(key).resolve()
    default_path = default_worktree_path(key).resolve()
    key_slug = handoff.branch_slug(key)
    matched = None
    for item in items:
        if item["branch"] == key or item["path"] == key_path:
            matched = item
            break
    if matched is None:
        # gh pr merge --delete-branch 使 worktree 脱钩/删分支后，按默认路径或目录 slug 兜底匹配非主 worktree
        for item in items:
            if item["is_primary"]:
                continue
            if item["path"] == default_path or item["path"].name in (key, key_slug):
                matched = item
                break
    if matched is None:
        raise core.HxError(f"未找到匹配的 worktree：{key}")
    if matched["is_primary"]:
        raise core.HxError(f"禁止移除主工作区：{matched['path']}")

    cmd = ["worktree", "remove"]
    if force:
        cmd.append("--force")
    cmd.append(str(matched["path"]))
    r = core.git(*cmd)
    if r.returncode != 0:
        raise core.HxError(f"移除 worktree 失败：{r.stderr.strip() or r.stdout.strip()}")
    return matched["path"], matched["branch"]
