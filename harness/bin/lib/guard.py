"""PreToolUse 守卫：只拦截读取密钥文件和高危命令。纯函数，钩子和测试共用。

写文件不再拦截：受保护路径的改动交给 PR 审查，不在本地自锁（见 ADR-0004）。
"""
from __future__ import annotations

import re

from . import core

_BRACE_INNER = re.compile(r"\{([^{}]+)\}")
_MAX_BRACE_EXPAND = 128
_MAX_SEG_TOKENS = 256
_SLASH = ord("/")
_ALL_NON_SLASH: tuple[tuple[int, int], ...] = ((0, _SLASH - 1), (_SLASH + 1, 0x10FFFF))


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


def _merge_intervals(raw: list[tuple[int, int]]) -> tuple[tuple[int, int], ...]:
    """合并闭区间并排除 '/'（0x2F），保证单段 token 永不跨路径分隔符。"""
    clean: list[tuple[int, int]] = []
    for lo, hi in raw:
        if lo > hi:
            continue
        if lo <= _SLASH <= hi:
            if lo < _SLASH:
                clean.append((lo, _SLASH - 1))
            if _SLASH < hi:
                clean.append((_SLASH + 1, hi))
        else:
            clean.append((lo, hi))
    if not clean:
        return ()
    clean.sort()
    merged = [clean[0]]
    for lo, hi in clean[1:]:
        prev_lo, prev_hi = merged[-1]
        if lo <= prev_hi + 1:
            merged[-1] = (prev_lo, max(prev_hi, hi))
        else:
            merged.append((lo, hi))
    return tuple(merged)


def _complement_intervals(ivs: tuple[tuple[int, int], ...]) -> tuple[tuple[int, int], ...]:
    res: list[tuple[int, int]] = []
    for u_lo, u_hi in _ALL_NON_SLASH:
        cur = u_lo
        for lo, hi in ivs:
            if hi < cur:
                continue
            if lo > u_hi:
                break
            if lo > cur:
                res.append((cur, min(lo - 1, u_hi)))
            cur = max(cur, hi + 1)
            if cur > u_hi:
                break
        if cur <= u_hi:
            res.append((cur, u_hi))
    return tuple(res)


def _intervals_intersect(a: tuple[tuple[int, int], ...], b: tuple[tuple[int, int], ...]) -> bool:
    i = j = 0
    while i < len(a) and j < len(b):
        if max(a[i][0], b[j][0]) <= min(a[i][1], b[j][1]):
            return True
        if a[i][1] < b[j][1]:
            i += 1
        else:
            j += 1
    return False


def _rep_char(ivs: tuple[tuple[int, int], ...]) -> str:
    for lo, hi in ivs:
        if lo <= ord("a") <= hi:
            return "a"
    for lo, hi in ivs:
        cand = max(lo, 0x21)
        if cand <= min(hi, 0x7E):
            return chr(cand)
    return chr(ivs[0][0])


def _char_intervals(ch: str) -> tuple[tuple[int, int], ...]:
    cp = ord(ch.lower())
    return () if cp == _SLASH else ((cp, cp),)


def _class_intervals(body: str) -> tuple[tuple[int, int], ...] | None:
    """解析 [...] 内容为大小写不敏感的非 '/' 闭区间；反向范围返回 None 以退回字面匹配。"""
    neg = False
    i = 0
    if body and body[0] in ("!", "^"):
        neg = True
        i = 1
    raw: list[tuple[int, int]] = []
    n = len(body)
    while i < n:
        if i + 2 < n and body[i + 1] == "-":
            lo_c, hi_c = body[i], body[i + 2]
            if ord(lo_c) > ord(hi_c):
                return None
            if ord(hi_c) <= 0x7F:
                for cp in range(ord(lo_c), ord(hi_c) + 1):
                    c_low = ord(chr(cp).lower())
                    raw.append((c_low, c_low))
            else:
                raw.append((ord(lo_c.lower()), ord(hi_c.lower())))
            i += 3
        else:
            c_low = ord(body[i].lower())
            raw.append((c_low, c_low))
            i += 1
    ivs = _merge_intervals(raw)
    return _complement_intervals(ivs) if neg else ivs


def _tokenize_seg(seg: str) -> list[tuple[tuple[int, int], ...] | None]:
    """将不含 / 的单段 glob 拆为 token：None 表示 '*'，否则为非 '/' 闭区间元组。"""
    tokens: list[tuple[tuple[int, int], ...] | None] = []
    i, n = 0, len(seg)
    while i < n:
        ch = seg[i]
        if ch == "*":
            while i + 1 < n and seg[i + 1] == "*":
                i += 1
            if not tokens or tokens[-1] is not None:
                tokens.append(None)
            i += 1
        elif ch == "?":
            tokens.append(_ALL_NON_SLASH)
            i += 1
        elif ch == "[":
            j = i + 1
            if j < n and seg[j] in ("!", "^"):
                j += 1
            if j < n and seg[j] == "]":
                j += 1
            while j < n and seg[j] != "]":
                j += 1
            if j < n:
                ivs = _class_intervals(seg[i + 1:j])
                if ivs is not None:
                    tokens.append(ivs)
                    i = j + 1
                    continue
            tokens.append(_char_intervals("["))
            i += 1
        else:
            tokens.append(_char_intervals(ch))
            i += 1
    return tokens


def _tokens_match_str(tokens: list[tuple[tuple[int, int], ...] | None], text: str) -> bool:
    ns = len(text)
    dp = [False] * (ns + 1)
    dp[0] = True
    for tok in tokens:
        nxt = [False] * (ns + 1)
        if tok is None:
            seen = False
            for j in range(ns + 1):
                seen = seen or dp[j]
                nxt[j] = seen
        else:
            for j in range(ns):
                if dp[j]:
                    cp = ord(text[j].lower())
                    if any(lo <= cp <= hi for lo, hi in tok):
                        nxt[j + 1] = True
        dp = nxt
    return dp[ns]


def _rule_neutral_slots(tokens: list[tuple[tuple[int, int], ...] | None], *, is_dir: bool) -> list[str]:
    """为规则的每个连续非 '*' 特征段生成等语义的中性对照串，用于区分定向命中与普通后缀/全仓通配。"""
    slots = [""] * len(tokens)
    dot = _char_intervals(".")
    i, n = 0, len(tokens)
    while i < n:
        if tokens[i] is None:
            i += 1
            continue
        start = i
        while i < n and tokens[i] is not None:
            i += 1
        end = i
        if is_dir:
            slots[start] = "normaldir"
            continue
        starts_dot = bool(tokens[start]) and _intervals_intersect(tokens[start], dot)
        ends_dot = bool(tokens[end - 1]) and _intervals_intersect(tokens[end - 1], dot)
        inner_dot = any(bool(t) and _intervals_intersect(t, dot) for t in tokens[start + 1:end - 1])
        if starts_dot and ends_dot and end - start > 1:
            slots[start] = "normal."
        elif starts_dot and not ends_dot and not inner_dot:
            slots[start] = ".normal" if start > 0 else "normal.txt"
        else:
            slots[start] = "normal.txt" if (starts_dot or ends_dot or inner_dot) else "normal"
    return slots


def _seg_targets_rule(glob_seg: str, rule_seg: str, *, is_dir: bool) -> bool:
    """用最短公共串 DP 判断 glob_seg 是否与 rule_seg 相交且定向依赖其密钥特征（不匹配中性对照串）。"""
    a = _tokenize_seg(glob_seg)
    if len(a) > _MAX_SEG_TOKENS:
        return True
    b = _tokenize_seg(rule_seg)
    slots = _rule_neutral_slots(b, is_dir=is_dir)
    na, nb = len(a), len(b)
    dp: list[list[tuple[int, str] | None]] = [[None] * (nb + 1) for _ in range(na + 1)]
    dp[na][nb] = (0, "")
    for i in range(na, -1, -1):
        for j in range(nb, -1, -1):
            if i == na and j == nb:
                continue
            best: tuple[int, str] | None = None

            def offer(cand: tuple[int, str] | None, add_len: int, prefix: str) -> None:
                nonlocal best
                if cand is None:
                    return
                item = (cand[0] + add_len, prefix + cand[1])
                if best is None or item[0] < best[0]:
                    best = item

            if i < na and a[i] is None:
                offer(dp[i + 1][j], 0, "")
                if j < nb:
                    if b[j] is None:
                        offer(dp[i][j + 1], 0, "")
                    elif b[j]:
                        offer(dp[i][j + 1], 1, slots[j])
            elif j < nb and b[j] is None:
                offer(dp[i][j + 1], 0, "")
                if i < na and a[i]:
                    offer(dp[i + 1][j], 1, _rep_char(a[i]))
            elif i < na and j < nb and a[i] and b[j] and _intervals_intersect(a[i], b[j]):
                offer(dp[i + 1][j + 1], 1, slots[j])
            dp[i][j] = best

    hit = dp[0][0]
    return hit is not None and not _tokens_match_str(a, hit[1])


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
        if core.match_any(target, secrets):
            return True
        segs = [seg for seg in target.split("/") if seg]
        if not segs:
            continue
        for rule in secrets:
            if rule.endswith("/"):
                d = rule.rstrip("/")
                d_segs = [seg for seg in d.split("/") if seg]
                if len(d_segs) == 1:
                    if any(_seg_targets_rule(seg, d_segs[0], is_dir=True) for seg in segs):
                        return True
                elif len(d_segs) > 1 and len(segs) >= len(d_segs):
                    if all(_seg_targets_rule(segs[idx], d_segs[idx], is_dir=True)
                           for idx in range(len(d_segs))):
                        return True
            else:
                r_segs = [seg for seg in rule.split("/") if seg]
                if len(r_segs) == 1:
                    if _seg_targets_rule(segs[-1], r_segs[0], is_dir=False):
                        return True
                elif len(r_segs) > 1 and len(segs) == len(r_segs):
                    if all(_seg_targets_rule(segs[idx], r_segs[idx], is_dir=idx < len(r_segs) - 1)
                           for idx in range(len(r_segs))):
                        return True
    return False


def _strip_quoted_strings(command: str) -> str:
    """按 PowerShell 引号规则将成对单/双引号内文本替换为空引号，避免字面量中的 ';' 误触分号链规则。

    双引号仅认 PowerShell 转义 `` `" `` 与 `""`、单引号仅认 `''`，绝不把 `\\` 当转义符（避免 Windows 路径 `"C:\\wt\\"` 吞并后续命令）；
    未闭合引号保持原样不剥离（fail-closed）。
    """
    out: list[str] = []
    i, n = 0, len(command)
    while i < n:
        ch = command[i]
        if ch in ("'", '"'):
            quote = ch
            j = i + 1
            while j < n:
                if quote == '"' and command[j] == "`" and j + 1 < n:
                    j += 2
                    continue
                if command[j] == quote:
                    if j + 1 < n and command[j + 1] == quote:
                        j += 2
                        continue
                    break
                j += 1
            if j < n:
                out.append(quote + quote)
                i = j + 1
                continue
            out.append(command[i:])
            break
        out.append(ch)
        i += 1
    return "".join(out)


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
        stripped = None
        for rule in policy["command_rules"]:
            target_cmd = command
            if rule["id"] == "unsafe-ps-chain":
                if stripped is None:
                    stripped = _strip_quoted_strings(command)
                target_cmd = stripped
            if re.search(rule["pattern"], target_cmd):
                return "deny", f"[{rule['id']}] {rule['message']}"
    return "allow", ""
