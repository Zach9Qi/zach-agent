"""CSS 视觉门禁（G-09 / H-040）：拦截 src/**/*.css 中除白名单 @utility 块内单条 linear-gradient 外的全部渐变。"""
from __future__ import annotations

import re

from . import core

_GRADIENT_RE = re.compile(r"(?<![A-Za-z0-9_-])([A-Za-z0-9_-]*gradient)\s*\(", re.IGNORECASE)
_WHITELIST_FILE = "src/styles.css"
_WHITELIST_UTILITY = "composer-fade"
_UTILITY_HEADER_RE = re.compile(r"@utility\s+([A-Za-z0-9_-]+)\s*\{")


def _strip_css_comments_and_strings(css: str) -> str:
    """剥离 CSS /* ... */ 注释与引号字符串字面量，保留换行与其余文本以便准确行号与匹配。"""
    n = len(css)
    out: list[str] = []
    i = 0
    while i < n:
        ch = css[i]
        if i + 1 < n and ch == "/" and css[i + 1] == "*":
            # 注释按空折叠（保留换行），防止 `linear-gradient/*x*/(` 或 `linear-grad/*x*/ient(` 绕过。
            i += 2
            while i < n:
                if i + 1 < n and css[i] == "*" and css[i + 1] == "/":
                    i += 2
                    break
                if css[i] == "\n":
                    out.append("\n")
                i += 1
            continue
        if ch in ('"', "'"):
            quote = ch
            out.append(" ")
            i += 1
            while i < n:
                c = css[i]
                if c == "\\" and i + 1 < n:
                    out.append("\n" if css[i + 1] == "\n" else " ")
                    i += 2
                elif c == quote:
                    out.append(" ")
                    i += 1
                    break
                else:
                    out.append("\n" if c == "\n" else " ")
                    i += 1
            continue
        out.append(ch)
        i += 1
    return "".join(out)


def _find_utility_spans(stripped: str, utility_name: str) -> list[tuple[int, int]]:
    """定位全部 `@utility <utility_name> { ... }` 块体的字符区间 [body_start, body_end)。"""
    spans: list[tuple[int, int]] = []
    n = len(stripped)
    for m in _UTILITY_HEADER_RE.finditer(stripped):
        if m.group(1) != utility_name:
            continue
        start = m.end()
        depth = 1
        i = start
        while i < n and depth > 0:
            if stripped[i] == "{":
                depth += 1
            elif stripped[i] == "}":
                depth -= 1
            i += 1
        if depth == 0:
            spans.append((start, i - 1))
    return spans


def scan_css_gradients(rel_path: str, css_src: str) -> list[str]:
    """扫描单个 CSS 源码，返回违反 G-09 / H-040 渐变约束的错误列表。"""
    norm = css_src.replace("\r\n", "\n").replace("\r", "\n")
    stripped = _strip_css_comments_and_strings(norm)
    allowed_spans = (
        _find_utility_spans(stripped, _WHITELIST_UTILITY)
        if rel_path == _WHITELIST_FILE
        else []
    )
    errors: list[str] = []
    whitelisted_hits = 0

    for m in _GRADIENT_RE.finditer(stripped):
        fn_name = m.group(1).lower()
        pos = m.start()
        line = stripped.count("\n", 0, pos) + 1
        in_whitelist = any(s <= pos < e for s, e in allowed_spans)
        if in_whitelist and fn_name == "linear-gradient":
            whitelisted_hits += 1
            if whitelisted_hits > 1:
                errors.append(
                    f"{rel_path}:{line}: `@utility {_WHITELIST_UTILITY}` 仅允许声明 1 条 `linear-gradient(`"
                    f"（当前累计第 {whitelisted_hits} 条，见 G-09 / H-040）。"
                )
            continue
        errors.append(
            f"{rel_path}:{line}: 禁止在 CSS 中使用渐变 `{fn_name}(`"
            f"（仅 `{_WHITELIST_FILE}` 的 `@utility {_WHITELIST_UTILITY}` 允许单条 `linear-gradient(`，见 G-09 / H-040）。"
        )
    return errors


def check_css_gradients(policy: dict, *, all_files: list[str] | None = None) -> list[str]:
    """扫描政策指定的全部前端 CSS 文件（默认 src/**/*.css）执行 G-09 / H-040 渐变门禁。"""
    cfg = policy.get("arch") or {}
    css_globs = cfg.get("css_globs") or ["src/*.css", "src/styles/*.css"]
    exclude = cfg.get("exclude") or []
    errors: list[str] = []
    for p in (core.all_files() if all_files is None else all_files):
        if not core.match_any(p, css_globs) or core.match_any(p, exclude):
            continue
        f = core.ROOT / p
        if not f.is_file():
            continue
        try:
            text = f.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError):
            continue
        errors.extend(scan_css_gradients(p, text))
    return errors
