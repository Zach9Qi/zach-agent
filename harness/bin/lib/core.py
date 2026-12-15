"""harness 公共工具：路径、策略、git。只依赖 Python 标准库，不写任何状态文件。"""
from __future__ import annotations

import contextlib
import errno
import fnmatch
import json
import os
import re
import subprocess
import sys
import time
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


class LockBusyError(HxError):
    """跨进程文件锁已被占用且调用方指定不等待。"""


_LOCK_BUSY_ERRNOS = frozenset(
    e for e in (
        getattr(errno, "EACCES", -1),
        getattr(errno, "EAGAIN", -1),
        getattr(errno, "EWOULDBLOCK", -1),
        getattr(errno, "EDEADLK", -1),
        getattr(errno, "EDEADLOCK", -1),
    )
    if e >= 0
)


def _try_lock_fd(fd: int) -> bool:
    if os.name == "nt":
        import msvcrt

        os.lseek(fd, 0, os.SEEK_SET)
        try:
            msvcrt.locking(fd, msvcrt.LK_NBLCK, 1)
            return True
        except OSError as exc:
            if exc.errno in _LOCK_BUSY_ERRNOS:
                return False
            raise
    import fcntl

    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        return True
    except OSError as exc:
        if exc.errno in _LOCK_BUSY_ERRNOS:
            return False
        raise


def _unlock_fd(fd: int) -> None:
    if os.name == "nt":
        import msvcrt

        os.lseek(fd, 0, os.SEEK_SET)
        msvcrt.locking(fd, msvcrt.LK_UNLCK, 1)
    else:
        import fcntl

        fcntl.flock(fd, fcntl.LOCK_UN)


def _read_lock_owner(fd: int) -> str:
    """从偏移 1 读取锁持有者描述，避开 Windows 偏移 0 的强制字节锁区域。"""
    try:
        os.lseek(fd, 1, os.SEEK_SET)
        return os.read(fd, 256).decode("utf-8", errors="replace").strip()
    except OSError:
        return ""


def _write_lock_owner(fd: int, owner: str) -> None:
    try:
        payload = b" " + owner.encode("utf-8", errors="replace")[:250] + b"\n"
        os.lseek(fd, 0, os.SEEK_SET)
        os.write(fd, payload)
        os.ftruncate(fd, len(payload))
    except OSError:
        pass


@contextlib.contextmanager
def file_lock(
    lock_path: Path,
    owner: str,
    *,
    no_wait: bool = False,
    poll_interval: float = 0.25,
    on_wait=None,
):
    """跨进程互斥锁（基于 OS 字节/文件锁，进程异常退出由内核自动释放）。"""
    lock_path.parent.mkdir(parents=True, exist_ok=True)
    flags = os.O_RDWR | os.O_CREAT | getattr(os, "O_BINARY", 0)
    fd = os.open(str(lock_path), flags, 0o644)
    acquired = False
    notified = False
    try:
        while not _try_lock_fd(fd):
            holder = _read_lock_owner(fd)
            if not holder:
                time.sleep(min(poll_interval, 0.05))
                holder = _read_lock_owner(fd)
            if no_wait:
                raise LockBusyError(holder or "其他进程")
            if not notified and on_wait is not None:
                on_wait(holder or "其他进程")
                notified = True
            time.sleep(poll_interval)
        acquired = True
        _write_lock_owner(fd, owner)
        yield
    finally:
        if acquired:
            try:
                _unlock_fd(fd)
            except OSError:
                pass
        os.close(fd)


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


def _fast_git_dirs_at(base_path: Path, *, ignore_git_env: bool = False) -> tuple[Path, Path, Path] | None:
    """从 base_path 向上查找最近 .git，零子进程返回 (工作区根, git_dir, common_dir)。"""
    if not ignore_git_env and (os.environ.get("GIT_DIR") or os.environ.get("GIT_COMMON_DIR")):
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


def worktree_dirs(path: Path | None = None, *, ignore_git_env: bool = False) -> tuple[Path, Path, Path] | None:
    """返回 (工作区根, 当前 git 目录, 共享 git 目录)；不在 git 工作区内时返回 None。"""
    target = ROOT if path is None else path
    if ignore_git_env:
        return _fast_git_dirs_at(target, ignore_git_env=True)
    if not (os.environ.get("GIT_DIR") or os.environ.get("GIT_COMMON_DIR")):
        return _fast_git_dirs_at(target)
    try:
        r = subprocess.run(
            ["git", "-C", str(target), "rev-parse", "--show-toplevel", "--git-dir", "--git-common-dir"],
            capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=10,
        )
    except (OSError, subprocess.SubprocessError):
        return None
    lines = [x.strip() for x in r.stdout.splitlines() if x.strip()]
    if r.returncode != 0 or len(lines) != 3:
        return None
    top, gdir, common = Path(lines[0]), Path(lines[1]), Path(lines[2])
    if not gdir.is_absolute():
        gdir = target / gdir
    if not common.is_absolute():
        common = target / common
    return top.resolve(), gdir.resolve(), common.resolve()


def _git_dirs(path: Path) -> tuple[Path, Path] | None:
    """返回 (工作区根, 共享 git 目录)；path 不在 git 工作区内时返回 None。"""
    res = worktree_dirs(path)
    return (res[0], res[2]) if res is not None else None


def common_dir(*, ignore_git_env: bool = False) -> Path | None:
    """返回当前工作区所属仓库的共享 .git 目录（主检出与所有 linked worktree 共用）。"""
    dirs = worktree_dirs(ROOT, ignore_git_env=ignore_git_env)
    return dirs[2] if dirs is not None else None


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
