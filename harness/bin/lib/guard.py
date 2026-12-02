"""PreToolUse 守卫：只拦截读取密钥文件和高危命令。纯函数，钩子和测试共用。

写文件不再拦截：受保护路径的改动交给 PR 审查，不在本地自锁（见 ADR-0004）。
"""
from __future__ import annotations

import re

from . import core

_BRACE_INNER = re.compile(r"\{([^{}]+)\}")
_MAX_BRACE_EXPAND = 128
_NORMAL_DIR = "__normal_dir__"
_NORMAL_FILES = ("__normal__", "__normal__.txt", "__normal__.rs", ".__normal__", ".__normal__.txt")


def _expand_braces(pattern: str) -> list[str] | None:
    """展开最内层 {a,b} / {a} 花括号分支（ripgrep globset 也展开单元素花括号）；超上限返回 None 防绕过。"""
    items = [pattern]
    while True:
        next_items: list[str] = []
        changed = False
        for item in items:
            m = _BRACE_INNER.search(item)
            if m is None:
                next_items.append(item)
                continue
            changed = True
            pre, suf = item[:m.start()], item[m.end():]
            for alt in m.group(1).split(","):
                next_items.append(f"{pre}{alt}{suf}")
                if len(next_items) > _MAX_BRACE_EXPAND:
                    return None
        items = next_items
        if not changed:
            return items


def _glob_to_regex(pat: str) -> re.Pattern[str]:
    """将 POSIX glob（支持 **、*、?、[...]）编译为整串正则；* 与字符类不跨 /。"""
    out = ["^"]
    i, n = 0, len(pat)
    while i < n:
        ch = pat[i]
        if ch == "*":
            if i + 1 < n and pat[i + 1] == "*":
                while i + 1 < n and pat[i + 1] == "*":
                    i += 1
                if i + 1 < n and pat[i + 1] == "/":
                    out.append("(?:.*/)?")
                    i += 2
                    continue
                out.append(".*")
                i += 1
                continue
            out.append("[^/]*")
            i += 1
        elif ch == "?":
            out.append("[^/]")
            i += 1
        elif ch == "[":
            j = i + 1
            if j < n and pat[j] in ("!", "^"):
                j += 1
            if j < n and pat[j] == "]":
                j += 1
            while j < n and pat[j] != "]":
                j += 1
            if j >= n:
                out.append(r"\[")
                i += 1
                continue
            body = pat[i + 1:j].replace("\\", "\\\\")
            if body.startswith("!"):
                body = "^" + body[1:]
            frag = f"(?!/)[{body}]"
            try:
                re.compile(frag)
            except re.error:
                out.append(r"\[")
                i += 1
            else:
                out.append(frag)
                i = j + 1
        else:
            out.append(re.escape(ch))
            i += 1
    out.append("$")
    return re.compile("".join(out), re.IGNORECASE)


def _normalize_glob(raw: str) -> str:
    s = raw.strip().strip('"').strip("'").replace("\\", "/")
    s = re.sub(r"/{2,}", "/", s)
    while s.startswith("./"):
        s = s[2:]
    return s.rstrip("/")


def _matches_secret_glob(raw_glob: str, secrets: list[str]) -> bool:
    """判定搜索 glob 是否定向覆盖 policy['secrets']，同时放行纯通配与普通源码模式。"""
    cleaned = raw_glob.strip().strip('"').strip("'")
    if not cleaned or cleaned.startswith("!"):
        return False
    expanded = _expand_braces(cleaned)
    if expanded is None:
        return True
    for branch in expanded:
        norm = _normalize_glob(branch)
        if not norm or norm.startswith("!"):
            continue
        r = core.rel(norm)
        target = _normalize_glob(r) if r is not None else norm
        if not target:
            continue
        # 1. 具体路径或比密钥规则更具体的 glob（如 config/prod.key、./.env.local、**/*.pem）
        if core.match_any(target, secrets):
            return True
        segs = [seg for seg in target.split("/") if seg]
        if not segs:
            continue
        base_rx = _glob_to_regex(segs[-1])
        base_matches_normal = any(base_rx.match(nf) for nf in _NORMAL_FILES)
        full_rx = _glob_to_regex(target) if "/" in target else base_rx
        for rule in secrets:
            if rule.endswith("/"):
                d = rule.rstrip("/")
                if "/" not in d:
                    for seg in segs:
                        seg_rx = _glob_to_regex(seg)
                        if seg_rx.match(d) and not seg_rx.match(_NORMAL_DIR):
                            return True
                else:
                    d_ctrl = d.rsplit("/", 1)[0] + "/" + _NORMAL_DIR
                    for k in range(1, len(segs) + 1):
                        pre_rx = _glob_to_regex("/".join(segs[:k]))
                        if pre_rx.match(d) and not pre_rx.match(d_ctrl):
                            return True
            else:
                sample = re.sub(r"\[[^\]]*\]", "x", rule).replace("*", "sample").replace("?", "x")
                if "/" not in rule:
                    if not base_matches_normal and base_rx.match(sample):
                        return True
                else:
                    s_dir = sample.rsplit("/", 1)[0]
                    if full_rx.match(sample) and not any(full_rx.match(f"{s_dir}/{nf}") for nf in _NORMAL_FILES):
                        return True
    return False


def evaluate(*, command: str | None = None, read_path: str | None = None,
             read_glob: str | None = None, policy: dict | None = None) -> tuple[str, str]:
    """返回 ("allow"|"deny", 原因)。"""
    policy = policy or core.load_policy()

    if read_path:
        r = core.rel(read_path)
        target = r if r is not None else str(read_path).strip().strip('"').strip("'").replace("\\", "/")
        if core.match_any(target, policy["secrets"]):
            return "deny", f"{r or read_path} 是密钥类文件，禁止读取。"

    if read_glob and _matches_secret_glob(read_glob, policy["secrets"]):
        return "deny", f"{read_glob} 搜索模式可匹配密钥类文件，禁止读取。"

    if command:
        for rule in policy["command_rules"]:
            if re.search(rule["pattern"], command):
                return "deny", f"[{rule['id']}] {rule['message']}"
    return "allow", ""
