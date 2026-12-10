"""架构体量与复杂度棘轮检查（G-04 / G-05）：生产文件行数上限、软告警与 clippy::too_many_lines 豁免棘轮。"""
from __future__ import annotations

import re

from . import core

_RUST_ITEM_KEYWORDS = frozenset({
    "mod", "fn", "struct", "enum", "trait", "impl", "type",
    "const", "static", "use", "union", "extern", "async",
    "unsafe", "default", "macro_rules",
})
_ALLOW_TOO_MANY_LINES_RE = re.compile(
    r"(?:^|[,(])(?:allow|expect)\([^)]*(?:\btoo_many_lines\b|clippy::pedantic\b|\bwarnings\b)"
)


def _split_lf(text: str) -> list[str]:
    if not text:
        return []
    lines = text.split("\n")
    if lines and lines[-1] == "":
        lines.pop()
    return lines


def _strip_rust_code(src: str) -> str:
    """将 Rust 注释、字符串、原始字符串与字符字面量替换为等长空格，保留换行以维持行号映射。"""
    n = len(src)
    out: list[str] = []
    i = 0
    block_depth = 0
    while i < n:
        ch = src[i]
        if block_depth > 0:
            if i + 1 < n and ch == "/" and src[i + 1] == "*":
                block_depth += 1
                out.append("  ")
                i += 2
            elif i + 1 < n and ch == "*" and src[i + 1] == "/":
                block_depth -= 1
                out.append("  ")
                i += 2
            elif ch == "\n":
                out.append("\n")
                i += 1
            else:
                out.append(" ")
                i += 1
            continue
        if i + 1 < n and ch == "/" and src[i + 1] == "/":
            while i < n and src[i] != "\n":
                out.append(" ")
                i += 1
            continue
        if i + 1 < n and ch == "/" and src[i + 1] == "*":
            block_depth = 1
            out.append("  ")
            i += 2
            continue
        if ch == "r" and (
            i == 0
            or not (src[i - 1].isalnum() or src[i - 1] == "_")
            or (src[i - 1] in ("b", "c") and (i == 1 or not (src[i - 2].isalnum() or src[i - 2] == "_")))
        ):
            j = i + 1
            while j < n and src[j] == "#":
                j += 1
            hashes = j - (i + 1)
            if j < n and src[j] == '"':
                out.append(" " * (j - i + 1))
                i = j + 1
                end_seq = '"' + "#" * hashes
                while i < n:
                    if src.startswith(end_seq, i):
                        out.append(" " * len(end_seq))
                        i += len(end_seq)
                        break
                    out.append("\n" if src[i] == "\n" else " ")
                    i += 1
                continue
        if ch == '"':
            out.append(" ")
            i += 1
            while i < n:
                if src[i] == "\\" and i + 1 < n:
                    out.append(" ")
                    out.append("\n" if src[i + 1] == "\n" else " ")
                    i += 2
                elif src[i] == '"':
                    out.append(" ")
                    i += 1
                    break
                else:
                    out.append("\n" if src[i] == "\n" else " ")
                    i += 1
            continue
        if ch == "'" and i + 1 < n:
            if src[i + 1] == "\\":
                if i + 2 < n and src[i + 2] != "\n":
                    j = i + 3
                    while j < n and src[j] not in ("'", "\n"):
                        j += 1
                    if j < n and src[j] == "'":
                        out.append(" " * (j - i + 1))
                        i = j + 1
                        continue
            elif src[i + 1] != "\n" and i + 2 < n and src[i + 2] == "'":
                out.append("   ")
                i += 3
                continue
        out.append(ch if ord(ch) < 128 else " ")
        i += 1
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


def rust_prod_code(src: str) -> tuple[int, str]:
    """返回 Rust 源码的 (生产行数, 剥离注释/字符串并屏蔽 #[cfg(test)] 后的生产源码)。"""
    norm = src.replace("\r\n", "\n").replace("\r", "\n")
    stripped = _strip_rust_code(norm)
    chars = list(stripped)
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
                return 0, ""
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
                for k in range(item_start, pos):
                    if chars[k] != "\n":
                        chars[k] = " "
                spans.append((item_start, pos))
                i = pos
                continue
            i = end
            continue
        i += 1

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
    return max(0, len(raw_lines) - cfg_lines), masked


def rust_prod_lines(src: str) -> int:
    """统计 Rust 文件的生产行数：仅屏蔽紧随 `#[cfg(test)]` 的单个语法节点，不截断后续生产代码。"""
    return rust_prod_code(src)[0]


def check_arch(policy: dict) -> tuple[list[str], list[str]]:
    """G-04/G-05 架构棘轮检查：新文件硬上限 650 行（软告警 500 行），存量超标文件与 too_many_lines 豁免只减不增。"""
    cfg = policy.get("arch") or {}
    if not cfg:
        return [], []
    max_lines = int(cfg.get("max_prod_lines", 650))
    warn_lines_raw = cfg.get("warn_prod_lines")
    warn_lines = int(warn_lines_raw) if warn_lines_raw is not None else None
    globs = cfg.get("globs") or []
    exclude = cfg.get("exclude") or []
    baseline_rel = cfg.get("baseline")

    errors: list[str] = []
    warns: list[str] = []
    baseline: dict[str, int] = {}
    allow_baseline: dict[str, int] = {}
    if baseline_rel:
        bpath = core.ROOT / baseline_rel
        if bpath.exists():
            raw = core.read_json(bpath)
            if not isinstance(raw, dict) or not isinstance(raw.get("max_prod_lines"), dict):
                return [f"{baseline_rel}: 格式错误，须包含 max_prod_lines 对象。"], []
            for p, v in raw["max_prod_lines"].items():
                if not isinstance(v, int) or isinstance(v, bool):
                    errors.append(f"{baseline_rel}: max_prod_lines[{p}] 必须是整数。")
                elif v <= max_lines:
                    errors.append(f"{baseline_rel}: {p} 基线上限 {v} 不大于默认上限 {max_lines}，无需登记请移除。")
                else:
                    baseline[p] = v
            raw_allows = raw.get("allow_too_many_lines", {})
            if not isinstance(raw_allows, dict):
                return [f"{baseline_rel}: allow_too_many_lines 必须是对象。"], []
            for p, v in raw_allows.items():
                if not isinstance(v, int) or isinstance(v, bool):
                    errors.append(f"{baseline_rel}: allow_too_many_lines[{p}] 必须是整数。")
                elif v <= 0:
                    errors.append(f"{baseline_rel}: {p} 的 allow_too_many_lines 基线 {v} ≤ 0，无需登记请移除。")
                else:
                    allow_baseline[p] = v

    all_repo_files = core.all_files()
    changed_paths = set(core.changes().keys()) if warn_lines is not None else set()
    seen: set[str] = set()
    seen_rs: set[str] = set()
    for p in all_repo_files:
        if not core.match_any(p, globs) or core.match_any(p, exclude):
            continue
        f = core.ROOT / p
        if not f.is_file():
            continue
        seen.add(p)
        try:
            text = f.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError):
            continue
        if p.endswith(".rs"):
            seen_rs.add(p)
            lines, masked_prod = rust_prod_code(text)
            outer_allows, inner_allows = _scan_too_many_lines_allows(masked_prod)
            if inner_allows > 0:
                errors.append(
                    f"{p}: 禁止使用文件/模块级 `#![allow(...)]` 绕过 clippy::too_many_lines 门禁。"
                )
            allow_limit = allow_baseline.get(p, 0)
            if outer_allows > allow_limit:
                errors.append(
                    f"{p}: 生产代码存在 {outer_allows} 处 clippy::too_many_lines 豁免"
                    f"（基线上限 {allow_limit}）。请拆小函数，禁止新增 allow 绕过门禁。"
                )
            elif p in allow_baseline and outer_allows == 0:
                warns.append(
                    f"{p}: clippy::too_many_lines 豁免已清零，请从 {baseline_rel} 的 allow_too_many_lines 移除该条目。"
                )
            elif p in allow_baseline and outer_allows < allow_limit:
                warns.append(
                    f"{p}: clippy::too_many_lines 豁免已降至 {outer_allows} 处（低于基线 {allow_limit}），"
                    f"建议同步收紧 {baseline_rel}。"
                )
        else:
            lines = len(_split_lf(text.replace("\r\n", "\n").replace("\r", "\n")))
        if p in baseline:
            limit = baseline[p]
            if lines > limit:
                errors.append(
                    f"{p}: 生产有效行数 {lines} 超出基线棘轮上限 {limit}（新文件默认上限 {max_lines}）。请拆分模块，禁止反弹。"
                )
            elif lines <= max_lines:
                warns.append(f"{p}: 已降至 {lines} 行（≤ 默认上限 {max_lines}），请从 {baseline_rel} 移除该基线条目。")
            elif lines < limit:
                warns.append(f"{p}: 已降至 {lines} 行（低于基线 {limit}），建议同步收紧 {baseline_rel} 棘轮上限。")
        elif lines > max_lines:
            errors.append(f"{p}: 生产有效行数 {lines} 超出上限 {max_lines}。请拆分为更小模块。")
        elif warn_lines is not None and lines > warn_lines and p in changed_paths:
            warns.append(f"{p}: 生产有效行数 {lines}（超过软告警阈值 {warn_lines}，上限 {max_lines}），建议评估拆分。")

    for p in sorted(baseline):
        if p not in seen:
            errors.append(f"{baseline_rel}: max_prod_lines 中 {p} 已不存在或不在扫描范围内，请删除失效基线条目。")
    for p in sorted(allow_baseline):
        if p not in seen_rs:
            errors.append(f"{baseline_rel}: allow_too_many_lines 中 {p} 已不存在或不在扫描范围内，请删除失效基线条目。")

    return errors, warns
