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


# git 在钩子里会注入这些变量（worktree 下是绝对路径）；继承下去，-C/cwd 指定的仓库会被忽略
GIT_LOCATION_ENV = ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR", "GIT_PREFIX",
                    "GIT_OBJECT_DIRECTORY", "GIT_ALTERNATE_OBJECT_DIRECTORIES")


def clean_git_env(env: dict | None = None) -> dict:
    return {k: v for k, v in (os.environ if env is None else env).items() if k not in GIT_LOCATION_ENV}


def git(*args: str, cwd: Path | None = None) -> subprocess.CompletedProcess:
    # cwd 供钩子使用：会话可能在 worktree 里开 PR，而钩子脚本取自主检出；显式指定仓库时不能被注入的 GIT_DIR 带偏
    return subprocess.run(
        ["git", "-c", "core.quotepath=false", *args],
        cwd=cwd or ROOT, capture_output=True, text=True, encoding="utf-8", errors="replace",
        env=clean_git_env() if cwd is not None else None,
    )


def head(cwd: Path | None = None) -> str | None:
    r = git("rev-parse", "HEAD", cwd=cwd)
    return r.stdout.strip() if r.returncode == 0 else None


def base_ref(cwd: Path | None = None) -> str:
    """比较基线：优先 HX_BASE（CI 里设为 origin/<base>），不存在时回退 origin/main、main 与 HEAD 的 merge-base。"""
    base = os.environ.get("HX_BASE")
    cands = list(dict.fromkeys(c for c in (base, "origin/main", "main") if c))
    h = head(cwd)
    for cand in cands:
        if git("rev-parse", "--verify", "-q", cand, cwd=cwd).returncode == 0 and h:
            mb = git("merge-base", "HEAD", cand, cwd=cwd)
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
