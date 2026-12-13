"""Rust 源码剥离与行数统计辅助：屏蔽注释、字符串与内联 `#[cfg(test)]`，并统计 `too_many_lines` 豁免。"""
from __future__ import annotations

import re

_RUST_ITEM_KEYWORDS = frozenset({
    "mod", "fn", "struct", "enum", "trait", "impl", "type",
    "const", "static", "use", "union", "extern", "async",
    "unsafe", "default", "macro_rules",
})
_ALLOW_TOO_MANY_LINES_RE = re.compile(
    r"(?:^|[,(])(?:allow|expect)\([^)]*(?:\btoo_many_lines\b|clippy::pedantic\b|\bwarnings\b)"
)
_RS_NON_NL = re.compile(r"[^\n]+")
_RS_SCAN = re.compile(r'//|/\*|(?<![A-Za-z0-9_])[bc]?r#*"|"|\'|[^\x00-\x7f]+')
_RS_BLOCK_DELIM = re.compile(r"/\*|\*/")
_RS_STR_END = re.compile(r'\\.|"', re.DOTALL)


def _split_lf(text: str) -> list[str]:
    if not text:
        return []
    lines = text.split("\n")
    if lines and lines[-1] == "":
        lines.pop()
    return lines


def _blank_keep_nl(chunk: str) -> str:
    return _RS_NON_NL.sub(lambda m: " " * len(m.group(0)), chunk)


def _strip_rust_code(src: str, *, strip_strings: bool = True) -> str:
    """将 Rust 注释（以及可选的字符串/字符字面量）替换为等长空格，保留换行以维持行号映射。"""
    n = len(src)
    out: list[str] = []
    i = 0
    while i < n:
        m = _RS_SCAN.search(src, i)
        if m is None:
            out.append(src[i:])
            break
        start = m.start()
        if start > i:
            out.append(src[i:start])
        tok = m.group(0)
        if tok == "//":
            nl = src.find("\n", m.end())
            stop = n if nl == -1 else nl
            out.append(" " * (stop - start))
            i = stop
        elif tok == "/*":
            depth, pos = 1, m.end()
            while depth > 0:
                bm = _RS_BLOCK_DELIM.search(src, pos)
                if bm is None:
                    pos = n
                    break
                depth += 1 if bm.group(0) == "/*" else -1
                pos = bm.end()
            out.append(_blank_keep_nl(src[start:pos]))
            i = pos
        elif tok == '"':
            pos = m.end()
            while True:
                sm = _RS_STR_END.search(src, pos)
                if sm is None:
                    pos = n
                    break
                pos = sm.end()
                if sm.group(0) == '"':
                    break
            chunk = src[start:pos]
            out.append(_blank_keep_nl(chunk) if strip_strings else chunk)
            i = pos
        elif tok == "'":
            if start + 1 < n and src[start + 1] == "\\" and start + 2 < n and src[start + 2] != "\n":
                j = start + 3
                while j < n and src[j] not in ("'", "\n"):
                    j += 1
                if j < n and src[j] == "'":
                    chunk = src[start:j + 1]
                    out.append((" " * len(chunk)) if strip_strings else chunk)
                    i = j + 1
                    continue
            elif start + 2 < n and src[start + 1] != "\n" and src[start + 2] == "'":
                out.append("   " if strip_strings else src[start:start + 3])
                i = start + 3
                continue
            out.append("'")
            i = start + 1
        elif tok.endswith('"'):
            end_seq = '"' + "#" * tok.count("#")
            end = src.find(end_seq, m.end())
            stop = n if end == -1 else end + len(end_seq)
            chunk = src[start:stop]
            out.append(_blank_keep_nl(chunk) if strip_strings else chunk)
            i = stop
        else:
            chunk = src[start:m.end()]
            out.append((" " * len(chunk)) if strip_strings else chunk)
            i = m.end()
    return "".join(out)


def _skip_balanced_brackets(s: str, start: int) -> int | None:
    depth = 0
    i = start
    n = len(s)
    while i < n:
        if s[i] == "[":
            depth += 1
        elif s[i] == "]":
            depth -= 1
            if depth == 0:
                return i + 1
        i += 1
    return None


def _starts_rust_item(stripped: str, pos: int) -> bool:
    """判断 #[cfg(test)] 后的节点是否为顶层/模块/impl 级语法项（而非函数参数、结构体字段、枚举变体或分支）。"""
    n = len(stripped)
    while pos < n and stripped[pos].isspace():
        pos += 1
    if stripped.startswith("pub", pos) and (
        pos + 3 == n or not (stripped[pos + 3].isalnum() or stripped[pos + 3] == "_")
    ):
        nxt = pos + 3
        while nxt < n and stripped[nxt].isspace():
            nxt += 1
        if nxt < n and stripped[nxt] == "(":
            depth = 0
            while nxt < n:
                if stripped[nxt] == "(":
                    depth += 1
                elif stripped[nxt] == ")":
                    depth -= 1
                    if depth == 0:
                        nxt += 1
                        break
                nxt += 1
            while nxt < n and stripped[nxt].isspace():
                nxt += 1
        pos = nxt
    end = pos
    while end < n and (stripped[end].isalnum() or stripped[end] == "_"):
        end += 1
    kw = stripped[pos:end]
    if kw not in _RUST_ITEM_KEYWORDS:
        return False
    after = end
    while after < n and stripped[after].isspace():
        after += 1
    return after >= n or stripped[after] != ":"


def _scan_too_many_lines_allows(masked_prod: str) -> tuple[int, int]:
    """返回 (外层属性豁免数, 文件/模块级 #![...] 豁免数)。输入须已剥离注释、字符串与 #[cfg(test)]。"""
    if "#" not in masked_prod or ("allow" not in masked_prod and "expect" not in masked_prod):
        return 0, 0
    outer = 0
    inner = 0
    n = len(masked_prod)
    i = 0
    while i + 1 < n:
        if masked_prod[i] == "#":
            is_inner = i + 2 < n and masked_prod[i + 1] == "!" and masked_prod[i + 2] == "["
            is_outer = masked_prod[i + 1] == "["
            if is_inner or is_outer:
                bstart = i + 2 if is_inner else i + 1
                end = _skip_balanced_brackets(masked_prod, bstart)
                if end is None:
                    break
                compact = "".join(masked_prod[bstart + 1:end - 1].split())
                hits = len(_ALLOW_TOO_MANY_LINES_RE.findall(compact))
                if hits:
                    if is_inner:
                        inner += hits
                    else:
                        outer += hits
                i = end
                continue
        i += 1
    return outer, inner


def _find_cfg_test_spans(stripped: str) -> tuple[bool, list[tuple[int, int]]]:
    """返回 (整文件是否被 #![cfg(test)] 标记, 内联 #[cfg(test)] 字符范围列表)。"""
    if "cfg" not in stripped or "test" not in stripped or ("#[" not in stripped and "#![" not in stripped):
        return False, []
    chars = stripped
    n = len(chars)
    i = 0
    brace_depth = 0
    spans: list[tuple[int, int]] = []
    while i + 1 < n:
        if chars[i] == "{":
            brace_depth += 1
            i += 1
            continue
        if chars[i] == "}":
            brace_depth = max(0, brace_depth - 1)
            i += 1
            continue
        if chars[i] == "#" and chars[i + 1] == "!" and i + 2 < n and chars[i + 2] == "[":
            end = _skip_balanced_brackets(stripped, i + 2)
            if end is None:
                break
            if brace_depth == 0 and "".join(stripped[i + 3:end - 1].split()) == "cfg(test)":
                return True, []
            i = end
            continue
        if chars[i] == "#" and chars[i + 1] == "[":
            end = _skip_balanced_brackets(stripped, i + 1)
            if end is None:
                break
            if "".join(stripped[i + 2:end - 1].split()) == "cfg(test)":
                item_start = i
                pos = end
                while True:
                    while pos < n and chars[pos].isspace():
                        pos += 1
                    if pos + 1 < n and chars[pos] == "#" and chars[pos + 1] == "[":
                        nxt = _skip_balanced_brackets(stripped, pos + 1)
                        if nxt is not None:
                            pos = nxt
                            continue
                    break
                is_item = _starts_rust_item(stripped, pos)
                paren = bracket = brace = angle = 0
                seen_brace = False
                while pos < n:
                    c = chars[pos]
                    if c == "(":
                        paren += 1
                    elif c == ")":
                        if not seen_brace and paren == 0 and bracket == 0:
                            break
                        if paren > 0:
                            paren -= 1
                    elif c == "[":
                        bracket += 1
                    elif c == "]":
                        if not seen_brace and paren == 0 and bracket == 0:
                            break
                        if bracket > 0:
                            bracket -= 1
                    elif c == "{" and ((paren == 0 and bracket == 0) or seen_brace):
                        brace += 1
                        seen_brace = True
                    elif c == "}":
                        if seen_brace:
                            brace -= 1
                            pos += 1
                            if brace <= 0:
                                break
                            continue
                        if paren == 0 and bracket == 0:
                            break
                    elif not is_item and not seen_brace and paren == 0 and bracket == 0:
                        if c == "<":
                            angle += 1
                        elif c == ">":
                            prev = chars[pos - 1] if pos > 0 else ""
                            if prev == "=":
                                angle = 0
                            elif prev != "-" and angle > 0:
                                angle -= 1
                        elif c == "," and angle == 0:
                            pos += 1
                            break
                        elif c == ";" and angle == 0:
                            pos += 1
                            break
                    elif c == ";" and not seen_brace and paren == 0 and bracket == 0:
                        pos += 1
                        break
                    pos += 1
                spans.append((item_start, pos))
                i = pos
                continue
            i = end
            continue
        i += 1
    return False, spans


def strip_rust_comments(src: str) -> str:
    """去除 Rust 注释，保留字面量字符串内容与换行映射。"""
    norm = src.replace("\r\n", "\n").replace("\r", "\n")
    return _strip_rust_code(norm, strip_strings=False)


def rust_cfg_test_code(src: str) -> str:
    """提取源码中的 #[cfg(test)] 区域（含字符串字面量、已去注释）。"""
    norm = src.replace("\r\n", "\n").replace("\r", "\n")
    stripped = _strip_rust_code(norm, strip_strings=True)
    whole_file, spans = _find_cfg_test_spans(stripped)
    if not whole_file and not spans:
        return ""
    comment_free = _strip_rust_code(norm, strip_strings=False)
    if whole_file:
        return comment_free
    return "\n".join(comment_free[s:e] for s, e in spans)


def rust_line_stats(src: str) -> tuple[int, int, str]:
    """返回 Rust 源码的 (生产行数, 内联 #[cfg(test)] 行数, 屏蔽注释/字符串与 #[cfg(test)] 后的生产源码)。"""
    norm = src.replace("\r\n", "\n").replace("\r", "\n")
    stripped = _strip_rust_code(norm)
    whole_file, spans = _find_cfg_test_spans(stripped)
    if whole_file:
        return 0, len(_split_lf(norm)), ""
    if not spans:
        return len(_split_lf(norm)), 0, stripped
    chars = list(stripped)
    for item_start, pos in spans:
        for k in range(item_start, pos):
            if chars[k] != "\n":
                chars[k] = " "
    masked = "".join(chars)
    raw_lines = _split_lf(norm)
    masked_lines = _split_lf(masked)
    offset = 0
    cfg_lines = 0
    for line in masked_lines:
        ls = offset
        le = offset + len(line) + 1
        offset = le
        if not line.strip() and any(s < le and e > ls for s, e in spans):
            cfg_lines += 1
    return max(0, len(raw_lines) - cfg_lines), cfg_lines, masked


def rust_prod_code(src: str) -> tuple[int, str]:
    """返回 Rust 源码的 (生产行数, 剥离注释/字符串并屏蔽 #[cfg(test)] 后的生产源码)。"""
    prod, _inline_tests, masked = rust_line_stats(src)
    return prod, masked


def rust_prod_lines(src: str) -> int:
    """统计 Rust 文件的生产行数：仅屏蔽紧随 `#[cfg(test)]` 的单个语法节点，不截断后续生产代码。"""
    return rust_line_stats(src)[0]


def rust_arch_metrics(src: str) -> tuple[int, int, int, int]:
    """返回 (生产行数, 内联测试行数, 外层 too_many_lines 豁免数, 文件级 #![allow] 豁免数)；无相关关键字时跳过全文件词法剥离。"""
    norm = src.replace("\r\n", "\n").replace("\r", "\n")
    has_cfg_test = "cfg" in norm and "test" in norm
    has_allow = "too_many_lines" in norm or "pedantic" in norm or "warnings" in norm
    if not has_cfg_test and not has_allow:
        return len(_split_lf(norm)), 0, 0, 0
    prod, inline_tests, masked_prod = rust_line_stats(norm)
    outer_allows, inner_allows = _scan_too_many_lines_allows(masked_prod)
    return prod, inline_tests, outer_allows, inner_allows
