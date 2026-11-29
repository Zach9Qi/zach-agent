"""harness 公共工具：路径、策略、git、回执、事件。只依赖 Python 标准库。"""
from __future__ import annotations

import fnmatch
import hashlib
import json
import os
import re
import subprocess
import sys
from datetime import datetime
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
HARNESS = ROOT / "harness"
STATE = HARNESS / "state"
RECEIPT = STATE / "receipts" / "latest.json"
EVENTS = STATE / "events.log"
STATE_PREFIX = "harness/state/"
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


def now() -> str:
    return datetime.now().strftime("%Y-%m-%d %H:%M")


def today() -> str:
    return datetime.now().strftime("%Y-%m-%d")


def read_json(path: Path, default=None):
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return default


def write_json(path: Path, data) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    os.replace(tmp, path)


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
    except ValueError:
        return None


def match_any(path: str, patterns) -> bool:
    """目录模式以 / 结尾，按前缀匹配；其余按 fnmatch（* 可跨目录）。"""
    for pat in patterns:
        if pat.endswith("/"):
            if path.startswith(pat) or path == pat.rstrip("/"):
                return True
        elif path == pat or fnmatch.fnmatch(path, pat) or fnmatch.fnmatch(path.rsplit("/", 1)[-1], pat):
            return True
    return False


def git(*args: str) -> subprocess.CompletedProcess:
    return subprocess.run(
        ["git", "-c", "core.quotepath=false", *args],
        cwd=ROOT, capture_output=True, text=True, encoding="utf-8", errors="replace",
    )


def head() -> str | None:
    r = git("rev-parse", "HEAD")
    return r.stdout.strip() if r.returncode == 0 else None


def branch() -> str:
    r = git("rev-parse", "--abbrev-ref", "HEAD")
    return r.stdout.strip() if r.returncode == 0 else "(无提交)"


def dirty_paths(include_state: bool = False) -> list[str]:
    r = git("status", "--porcelain=v1", "-z", "--untracked-files=all")
    items = r.stdout.split("\0")
    out, i = [], 0
    while i < len(items):
        entry = items[i]
        i += 1
        if len(entry) < 4:
            continue
        out.append(entry[3:])
        if entry[0] in "RC":
            i += 1  # -z 模式下重命名的原路径单独占一项
    if not include_state:
        out = [p for p in out if not p.startswith(STATE_PREFIX)]
    return sorted(set(out))


def fingerprint() -> str:
    """HEAD + 所有未提交改动的内容哈希。harness/state 不计入，hx 记账不会让回执失效。"""
    h = hashlib.sha256((head() or "no-head").encode())
    for p in dirty_paths():
        f = ROOT / p
        h.update(p.encode())
        h.update(hashlib.sha256(f.read_bytes()).digest() if f.is_file() else b"<deleted>")
    return h.hexdigest()[:16]


def same_code(a: str | None, b: str | None) -> bool:
    """两个提交之间除 harness/state 外没有差异。"""
    if not a or not b:
        return False
    if a == b:
        return True
    r = git("diff", "--name-only", a, b)
    if r.returncode != 0:
        return False
    return not [p for p in r.stdout.splitlines() if p and not p.startswith(STATE_PREFIX)]


def base_ref() -> str:
    base = os.environ.get("HX_BASE")
    cands = [base] if base else ["origin/main", "main"]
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


def npm_scripts() -> dict:
    data = read_json(ROOT / "package.json", {}) or {}
    return data.get("scripts", {}) if isinstance(data, dict) else {}


def read_receipt() -> dict | None:
    return read_json(RECEIPT)


def log_event(kind: str, **fields) -> None:
    EVENTS.parent.mkdir(parents=True, exist_ok=True)
    rec = {"at": now(), "kind": kind, **fields}
    with EVENTS.open("a", encoding="utf-8") as f:
        f.write(json.dumps(rec, ensure_ascii=False) + "\n")


def is_governed(path: str, policy: dict) -> bool:
    return not path.startswith(STATE_PREFIX) and match_any(path, policy["governed"])
