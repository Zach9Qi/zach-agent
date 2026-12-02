"""harness 公共工具：路径、策略、git。只依赖 Python 标准库，不写任何状态文件。"""
from __future__ import annotations

import fnmatch
import json
import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
HARNESS = ROOT / "harness"
EMPTY_TREE = "4b825dc642cb6eb9a060e54bf8d69288fbee4904"
CJK = re.compile(r"[一-鿿]")
_MSYS = re.compile(r"^/([a-zA-Z])/")


class HxError(Exception):
    """可预期的失败：打印给代理看，不打印堆栈。"""


def setup_stdio() -> None:
    for stream in (sys.stdout, sys.stderr):
        try:
            stream.reconfigure(encoding="utf-8")
        except (AttributeError, ValueError):
            pass


def load_policy() -> dict:
    return json.loads((HARNESS / "policy.json").read_text(encoding="utf-8"))


def read_json(path: Path, default=None):
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return default


def rel(path) -> str | None:
    """转成相对仓库根的 posix 路径；在仓库外返回 None。"""
    s = str(path).strip().strip('"').strip("'")
    if os.name == "nt":
        s = _MSYS.sub(lambda m: m.group(1) + ":/", s)
    p = Path(s)
    if not p.is_absolute():
        p = ROOT / p
    try:
        return p.resolve().relative_to(ROOT.resolve()).as_posix()
    except (ValueError, OSError):
        return None


def match_any(path: str, patterns) -> bool:
    """目录模式以 / 结尾（单段目录匹配任意层级，多段按前缀匹配）；其余按 fnmatch（* 可跨目录）。"""
    for pat in patterns:
        if pat.endswith("/"):
            d = pat.rstrip("/")
            if path.startswith(pat) or path == d or ("/" not in d and d in path.split("/")):
                return True
        elif path == pat or fnmatch.fnmatch(path, pat) or fnmatch.fnmatch(path.rsplit("/", 1)[-1], pat):
            return True
    return False


def git(*args: str) -> subprocess.CompletedProcess:
    return subprocess.run(
        ["git", "-c", "core.quotepath=false", *args],
        cwd=ROOT, capture_output=True, text=True, encoding="utf-8", errors="replace",
    )


def _git_dirs(path: Path) -> tuple[Path, Path] | None:
    """返回 (工作区根, 共享 git 目录)；path 不在 git 工作区内时返回 None。"""
    try:
        r = subprocess.run(
            ["git", "-C", str(path), "rev-parse", "--show-toplevel", "--git-common-dir"],
            capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=10,
        )
    except (OSError, subprocess.SubprocessError):
        return None
    lines = [x.strip() for x in r.stdout.splitlines() if x.strip()]
    if r.returncode != 0 or len(lines) != 2:
        return None
    top, common = Path(lines[0]), Path(lines[1])
    if not common.is_absolute():
        common = path / common
    return top.resolve(), common.resolve()


def session_root(cwd: str | os.PathLike | None, anchor: Path | None = None) -> Path | None:
    """把会话 cwd 解析为与 anchor 同一仓库的工作区根（主检出或 linked worktree）。

    Claude Desktop 的 worktree 会话经 $CLAUDE_PROJECT_DIR 运行主检出里的钩子，仅凭脚本位置
    会误判为主检出；cwd 不在同一仓库（共享 git 目录不同）或无法解析时返回 None，调用方保持原 ROOT。
    """
    if not cwd or not str(cwd).strip():
        return None
    s = str(cwd).strip()
    if os.name == "nt":
        s = _MSYS.sub(lambda m: m.group(1) + ":/", s)
    path = Path(s)
    if not path.is_dir():
        return None
    mine = _git_dirs(path)
    base = _git_dirs(Path(anchor) if anchor is not None else ROOT)
    if mine is None or base is None:
        return None
    if os.path.normcase(str(mine[1])) != os.path.normcase(str(base[1])):
        return None
    return mine[0]


def head() -> str | None:
    r = git("rev-parse", "HEAD")
    return r.stdout.strip() if r.returncode == 0 else None


def base_ref() -> str:
    """比较基线：优先 HX_BASE（CI 里设为 origin/<base>），不存在时回退 origin/main、main 与 HEAD 的 merge-base。"""
    base = os.environ.get("HX_BASE")
    cands = list(dict.fromkeys(c for c in (base, "origin/main", "main") if c))
    h = head()
    for cand in cands:
        if git("rev-parse", "--verify", "-q", cand).returncode == 0 and h:
            mb = git("merge-base", "HEAD", cand)
            if mb.returncode == 0 and mb.stdout.strip():
                return mb.stdout.strip()
    return h or EMPTY_TREE


def changes(base: str | None = None) -> dict[str, dict]:
    """相对 base 的改动（含工作区与未跟踪文件）：path -> {status, added, removed}。"""
    base = base or base_ref()
    out: dict[str, dict] = {}
    for line in git("diff", "--name-status", "--no-renames", base).stdout.splitlines():
        parts = line.split("\t")
        if len(parts) >= 2:
            out[parts[-1]] = {"status": parts[0][:1], "added": [], "removed": []}
    cur, in_header = None, False
    for line in git("diff", "--no-renames", "--no-color", "-U0", base).stdout.splitlines():
        if line.startswith("diff --git "):
            in_header, cur = True, None
            continue
        if in_header:
            if line.startswith("--- a/"):
                cur = line[6:]
            elif line.startswith("+++ b/"):
                cur = line[6:]
            elif line.startswith("@@"):
                in_header = False
            continue
        if cur in out:
            if line.startswith("+"):
                out[cur]["added"].append(line[1:])
            elif line.startswith("-"):
                out[cur]["removed"].append(line[1:])
    for p in git("ls-files", "--others", "--exclude-standard").stdout.splitlines():
        f = ROOT / p
        try:
            text = f.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError):
            text = ""
        out[p] = {"status": "A", "added": text.splitlines(), "removed": []}
    return out


def all_files() -> list[str]:
    return git("ls-files", "-co", "--exclude-standard").stdout.splitlines()
