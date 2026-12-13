"""测试完整性检查（H-037 / H-050 / H-051 / H-052）：禁跳过测试、删文件豁免函数核验与同模块断言净减聚合。"""
from __future__ import annotations

import re

from . import arch as arch_mod, code_strip, core, test_guards

_MIN_WAIVER_REASON_LEN = 10
_RS_TEST_FN_RE = re.compile(
    r"#\[(?:[A-Za-z0-9_]+::)*test(?:\s*\([^]]*\))?\s*\]"
    r"(?:\s*#\[[^\]]*\])*"
    r"\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)\b"
)
_PY_TEST_FN_RE = re.compile(r"^\s*(?:async\s+)?def\s+(test_[A-Za-z0-9_]+)\s*\(", re.MULTILINE)
_JS_TEST_CALL_RE = re.compile(r"""(?:^|[^\w.$])(?:it|test)\s*\(\s*(['"`])((?:\\.|(?!\1)[^\\\r\n])*)\1""")
_JS_EACH_HEAD_RE = re.compile(r"(?:^|[^\w.$])(?:it|test)\.each\b")
_JS_TITLE_AFTER_EACH_RE = re.compile(r"""\s*\(\s*(['"`])((?:\\.|(?!\1)[^\\\r\n])*)\1""")
_IDENT_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*$")
_RS_SRC_TESTS_RE = re.compile(r"^(.+/src(?:/.*?)?/tests)(?:\.rs|/.*\.rs)$")
_RS_TEST_MOD_RE = re.compile(r"^((?:.+/)?tests/([^/]+))(?:\.rs|/.*\.rs)$")
_JS_TEST_FILE_RE = re.compile(r"^(.+)/([^/]+)\.(test|spec)\.([jt]sx?)$")

_JS_BANNED_RE = re.compile(
    r"(?<![\w.$])(?:(?:test\s*\.\s*)?describe|it|test)(?:\s*\.\s*(?:concurrent|sequential))*"
    r"\s*\.\s*(?:skip|only|todo|fixme)(?:\s*\.\s*(?:each|for|concurrent|sequential))*\s*\("
    r"|(?<![\w.$])x(?:it|describe|test)\s*\("
)
_RS_BANNED_RE = re.compile(
    r"#\[\s*(?:ignore(?:\s*=[^\]]*)?|cfg_attr\s*\([^\]]*,\s*ignore(?:\s*=[^)\]]*)?\s*\))\s*\]"
)
_PY_BANNED_RE = re.compile(r"@\s*unittest\s*\.\s*skip|pytest\s*\.\s*mark\s*\.\s*skip")
_DEFAULT_BANNED_PATTERN = (
    r"(?<![\w.$])(?:(?:test\s*\.\s*)?describe|it|test)(?:\s*\.\s*(?:concurrent|sequential))*"
    r"\s*\.\s*(?:skip|only|todo|fixme)(?:\s*\.\s*(?:each|for|concurrent|sequential))*\s*\("
    r"|(?<![\w.$])x(?:it|describe|test)\s*\("
    r"|#\[\s*(?:ignore(?:\s*=[^\]]*)?|cfg_attr\s*\([^\]]*,\s*ignore(?:\s*=[^)\]]*)?\s*\))\s*\]"
    r"|@\s*unittest\s*\.\s*skip|pytest\s*\.\s*mark\s*\.\s*skip"
)


def _find_banned_skip(path: str, ch: dict, cfg: dict) -> str | None:
    """在新增内容（必要时结合磁盘文件上下文）中跨行检测跳过/独占测试，剥离注释与字符串防误报。"""
    added = ch.get("added") or []
    non_empty = [line for line in added if line.strip()]
    if not non_empty:
        return None

    source = "\n".join(added)
    if ch.get("status") != "D":
        disk_path = core.ROOT / path
        if disk_path.is_file():
            try:
                disk_text = disk_path.read_text(encoding="utf-8")
            except (OSError, UnicodeDecodeError):
                disk_text = None
            if disk_text is not None:
                disk_lines = set(disk_text.splitlines())
                if all(line in disk_lines for line in non_empty):
                    source = disk_text

    norm_src = source.replace("\r\n", "\n").replace("\r", "\n")
    stripped = code_strip.strip_code_for_path(path, norm_src)

    patterns: list[re.Pattern[str]] = []
    if path.endswith((".ts", ".tsx", ".js", ".jsx")):
        patterns.append(_JS_BANNED_RE)
    elif path.endswith(".rs"):
        patterns.append(_RS_BANNED_RE)
    elif path.endswith(".py"):
        patterns.append(_PY_BANNED_RE)
    raw_pat = cfg.get("banned_pattern") or ""
    if not patterns or raw_pat != _DEFAULT_BANNED_PATTERN:
        if raw_pat:
            patterns.append(re.compile(raw_pat))

    for rx in patterns:
        m = rx.search(stripped)
        if m:
            snippet = " ".join(norm_src[m.start():m.end()].split())
            return snippet[:80]
    return None


def _load_waivers(policy: dict) -> tuple[dict[str, str], list[str]]:
    cfg = policy["tests"]
    wpath = core.ROOT / cfg["waivers"]
    if not wpath.exists():
        return {}, []
    raw = core.read_json(wpath, None)
    if not isinstance(raw, dict):
        return {}, [f"{cfg['waivers']}: 格式错误，必须是 JSON 对象（路径 -> 删文件豁免理由）。"]
    waivers: dict[str, str] = {}
    errors: list[str] = []
    for p, reason in raw.items():
        if not isinstance(reason, str) or len(reason.strip()) < _MIN_WAIVER_REASON_LEN:
            errors.append(
                f"{cfg['waivers']}: {p} 的豁免理由无效（须至少 {_MIN_WAIVER_REASON_LEN} 字符，列明被删测试函数与替代覆盖）。"
            )
            continue
        waivers[p] = reason.strip()
    return waivers, errors


def _skip_balanced(text: str, pos: int) -> int | None:
    """从 pos（`(` 或 `` ` ``）跳到配对结束位置之后；未闭合返回 None。"""
    n = len(text)
    if pos >= n:
        return None
    if text[pos] == "`":
        i = pos + 1
        while i < n:
            if text[i] == "\\":
                i += 2
                continue
            if text[i] == "`":
                return i + 1
            i += 1
        return None
    if text[pos] != "(":
        return None
    depth = 0
    quote: str | None = None
    i = pos
    while i < n:
        ch = text[i]
        if quote:
            if ch == "\\":
                i += 2
                continue
            if ch == quote:
                quote = None
        elif ch in ("'", '"', "`"):
            quote = ch
        elif ch == "(":
            depth += 1
        elif ch == ")":
            depth -= 1
            if depth == 0:
                return i + 1
        i += 1
    return None


def extract_test_names(path: str, text: str) -> list[str]:
    """提取被删测试文件中的测试函数/用例名（供 H-051 豁免理由覆盖校验）。"""
    if not text:
        return []
    found: list[tuple[int, str]] = []
    if path.endswith(".rs"):
        stripped = arch_mod._strip_rust_code(text)
        for m in _RS_TEST_FN_RE.finditer(stripped):
            found.append((m.start(), m.group(1)))
    elif path.endswith(".py"):
        for m in _PY_TEST_FN_RE.finditer(text):
            found.append((m.start(), m.group(1)))
    elif path.endswith((".ts", ".tsx", ".js", ".jsx")):
        cleaned = "\n".join("" if line.lstrip().startswith("//") else line for line in text.splitlines())
        for m in _JS_TEST_CALL_RE.finditer(cleaned):
            q, raw = m.group(1), m.group(2)
            if q == "`" and "${" in raw:
                continue
            found.append((m.start(), re.sub(r"\\(['\"`\\])", r"\1", raw)))
        for m in _JS_EACH_HEAD_RE.finditer(cleaned):
            pos = m.end()
            while pos < len(cleaned) and cleaned[pos].isspace():
                pos += 1
            after = _skip_balanced(cleaned, pos)
            if after is None:
                continue
            tm = _JS_TITLE_AFTER_EACH_RE.match(cleaned, after)
            if tm:
                q, raw = tm.group(1), tm.group(2)
                if not (q == "`" and "${" in raw):
                    found.append((m.start(), re.sub(r"\\(['\"`\\])", r"\1", raw)))
    found.sort(key=lambda item: item[0])
    return list(dict.fromkeys(name for _, name in found))


def _deleted_file_text(path: str, ch: dict, base: str | None) -> str:
    if base:
        r = core.git("show", f"{base}:{path}")
        if r.returncode == 0 and r.stdout:
            return r.stdout
    return "\n".join(ch.get("removed") or [])


def _waiver_mentions_test(reason: str, name: str) -> bool:
    if _IDENT_RE.match(name):
        return re.search(rf"(?<![A-Za-z0-9_]){re.escape(name)}(?![A-Za-z0-9_])", reason) is not None
    return name in reason


def _test_module_group(path: str, js_stems: dict[tuple[str, str], list[str]]) -> str:
    """将拆分为薄入口 + 子模块/兄弟文件的测试归入同一模块组（H-052）。"""
    sm = _RS_SRC_TESTS_RE.match(path)
    if sm:
        return sm.group(1)
    rm = _RS_TEST_MOD_RE.match(path)
    if rm and rm.group(2) not in ("common", "integration", "mod"):
        return rm.group(1)
    jm = _JS_TEST_FILE_RE.match(path)
    if jm:
        dir_part, stem, kind, _ = jm.groups()
        siblings = js_stems.get((dir_part, kind), [])
        prefixes = [s for s in siblings if stem == s or stem.startswith(s + "-")]
        if prefixes:
            shortest = min(prefixes, key=len)
            if shortest != stem or any(s.startswith(shortest + "-") for s in siblings):
                return f"{dir_part}/{shortest}.{kind}"
        return f"{dir_part}/{stem.split('.', 1)[0]}.{kind}"
    return path


def is_protected_test(path: str, policy: dict) -> bool:
    """判断测试文件是否属于红区核心不变量测试；未配置 protected_globs 时保守视为全保护。"""
    cfg = policy["tests"]
    protected = cfg.get("protected_globs")
    if protected is None:
        return True
    return core.match_any(path, protected)


def test_issues(path: str, ch: dict, policy: dict, *, waivers: dict[str, str] | None = None) -> tuple[list[str], list[str]]:
    """检查单个变更文件的测试完整性：全仓禁跳过；仅红区核心测试强制拦删文件与提醒断言净减，白区自由删减。"""
    cfg = policy["tests"]
    if waivers is None:
        waivers, _ = _load_waivers(policy)
    errors: list[str] = []
    warns: list[str] = []
    if core.match_any(path, cfg["banned_globs"]):
        hit = _find_banned_skip(path, ch, cfg)
        if hit:
            errors.append(f"{path}: 新增了跳过/独占测试 “{hit}”。不允许关掉测试，修实现。")
    if core.match_any(path, cfg["globs"]) and is_protected_test(path, policy):
        if ch["status"] == "D":
            if path not in waivers:
                errors.append(
                    f"{path}: 删除了红区核心测试文件。核心不变量测试须由人类在 {cfg['waivers']} 登记豁免。"
                )
        else:
            asserts = re.compile(cfg["assert_pattern"])
            removed = sum(1 for l in ch["removed"] if asserts.search(l))
            added = sum(1 for l in ch["added"] if asserts.search(l))
            if removed > added:
                warns.append(
                    f"{path}: [红区核心测试] 断言净减少 {removed - added} 条（请确认未削弱核心不变量并在 PR 说明替代覆盖）。"
                )
    return errors, warns


def check_tests(policy: dict) -> tuple[list[str], list[str]]:
    cfg = policy["tests"]
    waivers, errors = _load_waivers(policy)
    warns: list[str] = []
    changed = core.changes()
    deleted_in_diff = {p for p, ch in changed.items() if ch.get("status") == "D"}
    for p in sorted(waivers):
        if (core.ROOT / p).exists():
            errors.append(
                f"{cfg['waivers']}: {p} 仍存在于仓库中，禁止登记在删除豁免清单里，请移除该无效条目。"
            )
        elif p not in deleted_in_diff:
            warns.append(
                f"{cfg['waivers']}: {p} 为历史已删除豁免记录，可在维护 PR 中清理。"
            )

    base = core.base_ref() if (deleted_in_diff & set(waivers)) else None
    asserts_re = re.compile(cfg["assert_pattern"])
    non_deleted_tests: dict[str, tuple[int, int]] = {}
    js_stems: dict[tuple[str, str], list[str]] = {}
    for p, ch in changed.items():
        e, _ = test_issues(p, ch, policy, waivers=waivers)
        errors += e
        if not (core.match_any(p, cfg["globs"]) and is_protected_test(p, policy)):
            continue
        if ch["status"] == "D":
            if p in waivers:
                names = extract_test_names(p, _deleted_file_text(p, ch, base))
                missing = [n for n in names if not _waiver_mentions_test(waivers[p], n)]
                if missing:
                    preview = "、".join(missing[:5]) + ("…" if len(missing) > 5 else "")
                    errors.append(
                        f"{cfg['waivers']}: {p} 的豁免理由未列明全部被删测试（缺 {len(missing)} 项：{preview}）。"
                    )
        else:
            added = sum(1 for l in ch["added"] if asserts_re.search(l))
            removed = sum(1 for l in ch["removed"] if asserts_re.search(l))
            non_deleted_tests[p] = (added, removed)
            jm = _JS_TEST_FILE_RE.match(p)
            if jm:
                js_stems.setdefault((jm.group(1), jm.group(3)), []).append(jm.group(2))

    groups: dict[str, list[tuple[str, int, int]]] = {}
    for p, (added, removed) in sorted(non_deleted_tests.items()):
        groups.setdefault(_test_module_group(p, js_stems), []).append((p, added, removed))
    for group, items in sorted(groups.items()):
        has_drop = any(r > a for _, a, r in items)
        has_gain = any(a > r for _, a, r in items)
        if len(items) >= 2 and has_drop and has_gain:
            net_drop = sum(r for _, _, r in items) - sum(a for _, a, _ in items)
            if net_drop > 0:
                warns.append(
                    f"{group}（{len(items)} 个红区测试文件聚合）: 拆分/重构后断言净减少 {net_drop} 条（请确认未在搬迁中漏搬核心断言）。"
                )
        else:
            for p, added, removed in items:
                if removed > added:
                    warns.append(
                        f"{p}: [红区核心测试] 断言净减少 {removed - added} 条（请确认未削弱核心不变量并在 PR 说明替代覆盖）。"
                    )
    g_errs, g_warns = test_guards.check_test_budgets_and_patterns(policy)
    errors += g_errs
    warns += g_warns
    return errors, warns
