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
_HEX40 = re.compile(r"^[0-9a-fA-F]{40}$")
_SIMPLE_REF = re.compile(r"^[A-Za-z0-9._/-]+$")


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


def _fast_git_dirs_at(base_path: Path) -> tuple[Path, Path, Path] | None:
    """从 base_path 向上查找最近 .git，零子进程返回 (工作区根, git_dir, common_dir)。"""
    if os.environ.get("GIT_DIR") or os.environ.get("GIT_COMMON_DIR"):
        return None
    cur = base_path.resolve()
    while True:
        dot_git = cur / ".git"
        if dot_git.is_dir():
            return cur, dot_git, dot_git
        if dot_git.is_file():
            try:
                first = dot_git.read_text(encoding="utf-8", errors="replace").splitlines()[0].strip()
            except (OSError, IndexError):
                return None
            if not first.startswith("gitdir:"):
                return None
            raw = first[7:].strip()
            if not raw:
                return None
            p = Path(raw)
            git_dir = (p if p.is_absolute() else (cur / p)).resolve()
            if not git_dir.is_dir():
                return None
            common_file = git_dir / "commondir"
            if common_file.is_file():
                try:
                    c_raw = common_file.read_text(encoding="utf-8", errors="replace").strip()
                except OSError:
                    return None
                cp = Path(c_raw)
                common_dir = (cp if cp.is_absolute() else (git_dir / cp)).resolve()
            else:
                common_dir = git_dir
            return cur, git_dir, common_dir
        parent = cur.parent
        if parent == cur:
            return None
        cur = parent


def _fast_git_dirs() -> tuple[Path, Path] | None:
    """零子进程定位当前 ROOT 的 (git_dir, common_dir)；存在外置 GIT_DIR 或非标准 refs 后端时返回 None。"""
    if not (ROOT / ".git").exists():
        return None
    res = _fast_git_dirs_at(ROOT)
    if res is None or res[0] != ROOT.resolve():
        return None
    _, git_dir, common_dir = res
    if (common_dir / "reftable").exists() or not (common_dir / "refs").is_dir():
        return None
    return git_dir, common_dir


def _read_packed_ref(common_dir: Path, ref_name: str) -> str | None:
    packed = common_dir / "packed-refs"
    if not packed.is_file():
        return None
    try:
        for line in packed.read_text(encoding="utf-8", errors="replace").splitlines():
            if not line or line[0] in "#^":
                continue
            parts = line.split(" ", 1)
            if len(parts) == 2 and parts[1].strip() == ref_name and _HEX40.match(parts[0]):
                return parts[0]
    except OSError:
        return None
    return None


def _read_ref_sha(git_dir: Path, common_dir: Path, ref_name: str) -> tuple[bool, str | None]:
    """读取完整 ref（如 refs/heads/main）的 40 位 SHA；返回 (是否确定, sha_or_None)。"""
    for base in (git_dir, common_dir):
        rf = base / ref_name
        if rf.is_file():
            try:
                val = rf.read_text(encoding="utf-8", errors="replace").strip()
            except OSError:
                return False, None
            if _HEX40.match(val):
                return True, val
            return False, None
    packed_sha = _read_packed_ref(common_dir, ref_name)
    if packed_sha is not None:
        return True, packed_sha
    return True, None


def current_branch() -> str:
    """当前检出分支名（detached HEAD、无分支或非仓库返回空串）；优先零子进程读取 .git/HEAD。"""
    dirs = _fast_git_dirs()
    if dirs is not None:
        head_file = dirs[0] / "HEAD"
        try:
            text = head_file.read_text(encoding="utf-8", errors="replace").strip()
        except OSError:
            text = ""
        if text.startswith("ref: refs/heads/"):
            return text[len("ref: refs/heads/"):]
        if _HEX40.match(text):
            return ""
    r = git("branch", "--show-current")
    return r.stdout.strip() if r.returncode == 0 else ""


def _git_dirs(path: Path) -> tuple[Path, Path] | None:
    """返回 (工作区根, 共享 git 目录)；path 不在 git 工作区内时返回 None。"""
    if not (os.environ.get("GIT_DIR") or os.environ.get("GIT_COMMON_DIR")):
        fast = _fast_git_dirs_at(path)
        return (fast[0], fast[2]) if fast is not None else None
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
    dirs = _fast_git_dirs()
    if dirs is not None:
        git_dir, common_dir = dirs
        try:
            text = (git_dir / "HEAD").read_text(encoding="utf-8", errors="replace").strip()
        except OSError:
            text = ""
        if _HEX40.match(text):
            return text
        if text.startswith("ref: "):
            ref_name = text[5:].strip()
            known, sha = _read_ref_sha(git_dir, common_dir, ref_name)
            if known:
                return sha
    r = git("rev-parse", "HEAD")
    return r.stdout.strip() if r.returncode == 0 else None


def _resolve_ref_fast(cand: str) -> tuple[bool, str | None]:
    """零子进程解析简单分支/远程引用；无法确定时返回 (False, None) 交由 git 处理。"""
    if _HEX40.match(cand):
        return False, None
    if not _SIMPLE_REF.match(cand) or ".." in cand:
        return False, None
    dirs = _fast_git_dirs()
    if dirs is None:
        return False, None
    git_dir, common_dir = dirs
    candidates = [cand] if cand.startswith("refs/") else [f"refs/heads/{cand}", f"refs/remotes/{cand}"]
    for ref_name in candidates:
        known, sha = _read_ref_sha(git_dir, common_dir, ref_name)
        if not known:
            return False, None
        if sha is not None:
            return True, sha
    # 仅对内置默认分支名短路，自定义 HX_BASE 可能是 tag/短 SHA，交 git 验证
    if cand in ("origin/main", "main"):
        return True, None
    return False, None


def base_ref() -> str:
    """比较基线：优先 HX_BASE（CI 里设为 origin/<base>），不存在时回退 origin/main、main 与 HEAD 的 merge-base。"""
    base = os.environ.get("HX_BASE")
    cands = list(dict.fromkeys(c for c in (base, "origin/main", "main") if c))
    h = head()
    if not h:
        return EMPTY_TREE
    for cand in cands:
        known, sha = _resolve_ref_fast(cand)
        if known:
            if sha is None:
                continue
            if sha == h:
                return h
            mb = git("merge-base", "HEAD", cand)
            if mb.returncode == 0 and mb.stdout.strip():
                return mb.stdout.strip()
        elif git("rev-parse", "--verify", "-q", cand).returncode == 0:
            mb = git("merge-base", "HEAD", cand)
            if mb.returncode == 0 and mb.stdout.strip():
                return mb.stdout.strip()
    return h


def changed_paths(base: str | None = None) -> set[str]:
    """相对 base 的变更路径集合（含工作区与未跟踪文件），不读取 diff 正文与文件内容。"""
    base = base or base_ref()
    out: set[str] = set()
    for line in git("diff", "--name-only", "--no-renames", base).stdout.splitlines():
        if line.strip():
            out.add(line)
    for p in git("ls-files", "--others", "--exclude-standard").stdout.splitlines():
        if p.strip():
            out.add(p)
    return out


def changes(base: str | None = None) -> dict[str, dict]:
    """相对 base 的改动（含工作区与未跟踪文件）：path -> {status, added, removed}。"""
    base = base or base_ref()
    out: dict[str, dict] = {}
    cur: str | None = None
    in_header = False
    for line in git("diff", "--no-renames", "--no-color", "-U0", base).stdout.splitlines():
        if line.startswith("diff --git "):
            in_header = True
            cur = None
            body = line[11:]
            mid = (len(body) - 1) // 2
            if (
                len(body) >= 5
                and body[mid] == " "
                and body[:2] == "a/"
                and body[mid + 1:mid + 3] == "b/"
                and body[2:mid] == body[mid + 3:]
            ):
                cur = body[2:mid]
                out[cur] = {"status": "M", "added": [], "removed": []}
            continue
        if in_header:
            if line.startswith("new file mode "):
                if cur in out:
                    out[cur]["status"] = "A"
            elif line.startswith("deleted file mode "):
                if cur in out:
                    out[cur]["status"] = "D"
            elif line.startswith("--- a/"):
                p = line[6:]
                if p != cur:
                    if cur in out:
                        entry = out.pop(cur)
                        out[p] = entry
                    else:
                        out.setdefault(p, {"status": "M", "added": [], "removed": []})
                    cur = p
            elif line.startswith("+++ b/"):
                p = line[6:]
                if p != cur:
                    if cur in out:
                        entry = out.pop(cur)
                        out[p] = entry
                    else:
                        out.setdefault(p, {"status": "M", "added": [], "removed": []})
                    cur = p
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
