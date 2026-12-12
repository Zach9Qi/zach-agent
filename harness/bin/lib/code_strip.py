"""多语言注释、字符串与 JS/TS 正则字面量剥离器（容忍不完整 diff 片段，保留换行以维持行号映射）。"""
from __future__ import annotations

from . import arch as arch_mod

_JS_REGEX_PREV_CHARS = frozenset("([,{};:?=!&|^~+-*%<>/\n\r\t")
_JS_REGEX_PREV_WORDS = frozenset({
    "return", "throw", "case", "in", "instanceof", "typeof",
    "void", "delete", "new", "yield", "await", "of", "do", "else",
})


def _can_start_js_regex(prev_ch: str, prev_word: str) -> bool:
    if not prev_ch:
        return True
    if prev_word:
        return prev_word in _JS_REGEX_PREV_WORDS
    return prev_ch in _JS_REGEX_PREV_CHARS


def _scan_js_regex_end(src: str, pos: int) -> int | None:
    """从 `/` 开始扫描单行 JS 正则字面量，跳过 `\\x` 与 `[...]` 字符集；未在同行闭合返回 None。"""
    n = len(src)
    j = pos + 1
    in_class = False
    while j < n:
        c = src[j]
        if c == "\n":
            return None
        if c == "\\" and j + 1 < n and src[j + 1] != "\n":
            j += 2
            continue
        if in_class:
            if c == "]":
                in_class = False
        elif c == "[":
            in_class = True
        elif c == "/":
            return j + 1
        j += 1
    return None


def strip_js_code(src: str) -> str:
    """剥离 JS/TS 注释、字符串与正则字面量（保留换行、字面量边界及模板 `${...}` 表达式代码），容忍不完整 diff 片段。"""
    n = len(src)
    out: list[str] = []
    i = 0
    tpl_braces: list[int] = []
    prev_ch = ""
    prev_word = ""

    def scan_template(pos: int) -> int:
        out.append("`")
        pos += 1
        while pos < n:
            c = src[pos]
            if c == "\\" and pos + 1 < n:
                out.append(" ")
                out.append("\n" if src[pos + 1] == "\n" else " ")
                pos += 2
            elif c == "`":
                out.append("`")
                return pos + 1
            elif c == "$" and pos + 1 < n and src[pos + 1] == "{":
                out.append("${")
                tpl_braces.append(0)
                return pos + 2
            else:
                out.append("\n" if c == "\n" else " ")
                pos += 1
        return pos

    while i < n:
        ch = src[i]
        if i + 1 < n and ch == "/" and src[i + 1] == "/":
            while i < n and src[i] != "\n":
                out.append(" ")
                i += 1
            continue
        if i + 1 < n and ch == "/" and src[i + 1] == "*":
            out.append("  ")
            i += 2
            while i < n:
                if i + 1 < n and src[i] == "*" and src[i + 1] == "/":
                    out.append("  ")
                    i += 2
                    break
                out.append("\n" if src[i] == "\n" else " ")
                i += 1
            continue
        if ch == "/" and _can_start_js_regex(prev_ch, prev_word):
            end = _scan_js_regex_end(src, i)
            if end is not None:
                out.append("/")
                out.append(" " * (end - i - 2))
                out.append("/")
                i = end
                prev_ch, prev_word = "/", ""
                continue
        if ch in ("'", '"'):
            quote = ch
            out.append(quote)
            i += 1
            while i < n:
                c = src[i]
                if c == "\\" and i + 1 < n:
                    out.append(" ")
                    out.append("\n" if src[i + 1] == "\n" else " ")
                    i += 2
                elif c == quote:
                    out.append(quote)
                    i += 1
                    break
                elif c == "\n":
                    out.append("\n")
                    i += 1
                    break
                else:
                    out.append(" ")
                    i += 1
            prev_ch, prev_word = quote, ""
            continue
        if ch == "`":
            i = scan_template(i)
            prev_ch, prev_word = ("{" if tpl_braces and out and out[-1] == "${" else "`"), ""
            continue
        if tpl_braces:
            if ch == "{":
                tpl_braces[-1] += 1
                out.append(ch)
                prev_ch, prev_word = "{", ""
                i += 1
                continue
            if ch == "}":
                if tpl_braces[-1] == 0:
                    tpl_braces.pop()
                    out.append("}")
                    i = scan_template(i)
                    prev_ch, prev_word = ("{" if tpl_braces and out and out[-1] == "${" else "`"), ""
                    continue
                tpl_braces[-1] -= 1
                out.append(ch)
                prev_ch, prev_word = "}", ""
                i += 1
                continue
        if ch.isalpha() or ch in ("_", "$"):
            w_start = i
            while i < n and (src[i].isalnum() or src[i] in ("_", "$")):
                i += 1
            word = src[w_start:i]
            out.append(word)
            prev_ch, prev_word = word[-1], word
            continue
        out.append(ch)
        if not ch.isspace():
            prev_ch, prev_word = ch, ""
        i += 1
    return "".join(out)


def strip_py_code(src: str) -> str:
    """剥离 Python 注释与字符串字面量（保留换行与外层引号，容忍不完整 diff 片段）。"""
    n = len(src)
    out: list[str] = []
    i = 0
    while i < n:
        ch = src[i]
        if ch == "#":
            while i < n and src[i] != "\n":
                out.append(" ")
                i += 1
            continue
        if ch in ("'", '"'):
            if i + 2 < n and src[i + 1] == ch and src[i + 2] == ch:
                delim = ch * 3
                out.append(delim)
                i += 3
                while i < n:
                    if src[i] == "\\" and i + 1 < n:
                        out.append(" ")
                        out.append("\n" if src[i + 1] == "\n" else " ")
                        i += 2
                    elif src.startswith(delim, i):
                        out.append(delim)
                        i += 3
                        break
                    else:
                        out.append("\n" if src[i] == "\n" else " ")
                        i += 1
                continue
            quote = ch
            out.append(quote)
            i += 1
            while i < n:
                c = src[i]
                if c == "\\" and i + 1 < n:
                    out.append(" ")
                    out.append("\n" if src[i + 1] == "\n" else " ")
                    i += 2
                elif c == quote:
                    out.append(quote)
                    i += 1
                    break
                elif c == "\n":
                    out.append("\n")
                    i += 1
                    break
                else:
                    out.append(" ")
                    i += 1
            continue
        out.append(ch)
        i += 1
    return "".join(out)


def strip_code_for_path(path: str, text: str) -> str:
    norm = text.replace("\r\n", "\n").replace("\r", "\n")
    if path.endswith(".rs"):
        return arch_mod._strip_rust_code(norm)
    if path.endswith((".ts", ".tsx", ".js", ".jsx")):
        return strip_js_code(norm)
    if path.endswith(".py"):
        return strip_py_code(norm)
    return norm
