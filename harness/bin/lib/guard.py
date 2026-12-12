"""PreToolUse 守卫：只拦截读取密钥文件、高危命令和未锁定 SHA 的合并。纯函数，钩子和测试共用。

Claude 侧先由 .claude/settings.json 的原生 deny 拦截（Read 规则同时作用于 Grep/Glob），
这里是两种 CLI 共用的兜底，规则只求可读，不追求覆盖所有写法（见 ADR-0016）。
"""
from __future__ import annotations

import re
from fnmatch import fnmatchcase

from . import core, shell_lex

_BRACE_INNER = re.compile(r"\{([^{}]+)\}")
_MAX_BRACE_EXPAND = 128

# 合并锁：gh [选项] pr [选项] merge ... 所在语句（到 ; & | 或非续行的换行为止）
# 必须带 40 位十六进制的 --match-head-commit，且不得带 --admin。
_SEP = r"(?:[ \t]|[\\`]\r?\n)+"  # 空白或 bash/PowerShell 行尾续行符
# gh 与 pr、pr 与 merge 之间只允许选项（可带值，如 -R o/r），否则 gh pr create --title "merge ..." 会被误拦
_OPT = rf"-{{1,2}}[A-Za-z][\w-]*(?:=[^\s;&|]*|{_SEP}[^\s;&|-][^\s;&|]*)?"
_MERGE = re.compile(rf"\bgh(?:\.exe)?{_SEP}(?:{_OPT}{_SEP})*?pr{_SEP}(?:{_OPT}{_SEP})*?merge\b", re.I)
_STMT_REST = re.compile(r"(?:[\\`]\r?\n|[^\n;&|])*")
_PIN = re.compile(rf"--match-head-commit(?:=|{_SEP})['\"]?[0-9a-fA-F]{{40}}\b")
_PIN_PREFIX = re.compile(rf"--match-head-commit(?:=|{_SEP})$")
MERGE_LOCK_MESSAGE = ("[merge-lock] 代理自行合并须锁定已通过 CI 与审查的提交：gh pr merge <号> --squash --delete-branch "
                      "--match-head-commit <40 位完整字面 SHA>（取 reviewer approve 时的 HEAD，不用 $(...) 现取），"
                      "写在一行里；禁止 --admin 绕过分支保护。")

_LINE_CONT = re.compile(r"[\\`]\r?\n")
_GIT_NO_VERIFY = re.compile(
    r"\b(?i:git(?:\.exe)?)\b[^\n;&|]*(?:"
    r"--unset(?:-all)?\s+(?i:core\.hooksPath)\b"
    r"|\b(?i:core\.hooksPath)(?:\s*=|[ \t]+(?![|;&])\S)"
    r"|\bcommit\b[^\n;&|]*\s-(?:(?![umcCFtS])[a-zA-Z])*n"
    r")"
)
NO_VERIFY_MESSAGE = "[no-verify] 禁止绕过 git 钩子。门禁失败就修复问题本身。"

_GIT_CONFIG_GET_FLAGS = frozenset({"--get", "--get-all", "--get-regexp", "--get-urlmatch"})
_GIT_CONFIG_VAL_FLAGS = frozenset({"-f", "--file", "--blob", "--type", "--comment", "--default", "--value"})
_GIT_GLOBAL_VAL_FLAGS = frozenset({"-C", "-c", "--git-dir", "--work-tree", "--namespace", "--config-env", "--super-prefix"})
_GIT_COMMIT_SHORT_VAL_FLAGS = frozenset({"-m", "-F", "-C", "-c", "-t", "-S"})
_GIT_COMMIT_LONG_VAL_FLAGS = frozenset({
    "--message", "--file", "--reuse-message", "--reedit-message", "--fixup", "--squash",
    "--template", "--author", "--date", "--cleanup", "--pathspec-from-file", "--trailer",
})
_SHORT_FLAGS_RE = re.compile(r"^-[A-Za-z]+$")


def _git_commit_has_no_verify_flag(args: list[shell_lex.Token]) -> bool:
    """检查 git commit 解包后参数是否含 `-n`/`-an`/`--no-verify`（跳过 `-m`/`-F` 等带值参数）。"""
    j = 0
    while j < len(args):
        arg = shell_lex.unquote_token(args[j], "posix")
        if arg == "--":
            break
        if arg == "--no-verify":
            return True
        if arg in _GIT_COMMIT_SHORT_VAL_FLAGS or arg in _GIT_COMMIT_LONG_VAL_FLAGS:
            j += 2
            continue
        if _SHORT_FLAGS_RE.match(arg):
            for ch in arg[1:]:
                if ch == "n":
                    return True
                if ch in "umcCFtS":
                    break
        j += 1
    return False


def _git_stmt_no_verify_violation(stmts: list[list[shell_lex.Token]]) -> bool:
    """拦截引号包裹的 `git commit "-n"`/`'-an'`、`git -c "core.hooksPath=..."` 与 `git config [set|unset] "core.hooksPath"`。"""
    for stmt in stmts:
        idx = shell_lex.skip_command_prefixes(stmt)
        if idx >= len(stmt) or shell_lex.cmd_basename(shell_lex.unquote_token(stmt[idx], "posix")) != "git":
            continue
        j = idx + 1
        subcmd: str | None = None
        while j < len(stmt):
            arg = shell_lex.unquote_token(stmt[j], "posix")
            if arg == "-c" and j + 1 < len(stmt):
                val = shell_lex.unquote_token(stmt[j + 1], "posix").lower()
                if val.startswith("core.hookspath="):
                    return True
                j += 2
                continue
            if arg.lower().startswith("-ccore.hookspath="):
                return True
            if arg.lower().startswith("--config-env=core.hookspath="):
                return True
            if arg in _GIT_GLOBAL_VAL_FLAGS:
                j += 2
                continue
            if arg.startswith("-"):
                j += 1
                continue
            subcmd = arg.lower()
            j += 1
            break
        if subcmd == "commit":
            if _git_commit_has_no_verify_flag(stmt[j:]):
                return True
            continue
        if subcmd != "config":
            continue
        unset = False
        read_only = False
        config_subcmd: str | None = None
        positionals: list[str] = []
        while j < len(stmt):
            arg = shell_lex.unquote_token(stmt[j], "posix")
            low = arg.lower()
            if config_subcmd is None and not positionals and low in ("set", "unset", "get"):
                config_subcmd = low
                if low == "unset":
                    unset = True
                elif low == "get":
                    read_only = True
                j += 1
            elif low in ("--unset", "--unset-all"):
                unset = True
                j += 1
            elif low in _GIT_CONFIG_GET_FLAGS:
                read_only = True
                j += 1
            elif low in _GIT_CONFIG_VAL_FLAGS:
                j += 2
            elif arg == "--":
                positionals.extend(shell_lex.unquote_token(t, "posix") for t in stmt[j + 1:])
                break
            elif arg.startswith("-"):
                j += 1
            else:
                positionals.append(arg)
                j += 1
        if not positionals or positionals[0].lower() != "core.hookspath":
            continue
        if unset or (not read_only and len(positionals) >= 2):
            return True
    return False


def _no_verify_single(command: str) -> bool:
    stmts, quote_spans, has_unclosed = shell_lex.lex_statements(command, bs_escape_in_dq=True)
    neutralized = _LINE_CONT.sub(" ", shell_lex.replace_spans(command, quote_spans))
    if _GIT_NO_VERIFY.search(neutralized) or _git_stmt_no_verify_violation(stmts):
        return True
    # Windows PowerShell / cmd 中双引号内 `\"` 不转义引号：未闭合或切出新语句时按该语义复检
    if has_unclosed or ('"' in command and "\\" in command):
        ps_stmts, ps_qspans, _ = shell_lex.lex_statements(command, bs_escape_in_dq=False)
        if has_unclosed or len(ps_stmts) > len(stmts):
            ps_neutralized = _LINE_CONT.sub(" ", shell_lex.replace_spans(command, ps_qspans))
            if _GIT_NO_VERIFY.search(ps_neutralized) or _git_stmt_no_verify_violation(ps_stmts):
                return True
    return False


def no_verify_violation(command: str) -> bool:
    return any(_no_verify_single(cmd) for cmd, _ in shell_lex.expand_commands_with_spans(command))


def _has_unquoted_pin(rest: str) -> bool:
    """要求 `--match-head-commit` 在 POSIX 与 PowerShell/cmd 双语义下均位于引号外（允许 40 位 SHA 单独加引号）。"""
    for bs_escape in (True, False):
        _, qspans, _ = shell_lex.lex_statements(rest, bs_escape_in_dq=bs_escape)
        to_mask = [(s, e) for s, e in qspans if not _PIN_PREFIX.search(rest[:s])]
        if not _PIN.search(shell_lex.replace_spans(rest, to_mask)):
            return False
    return True


def _merge_lock_single_pass(masked: str, *, bs_escape_in_dq: bool) -> bool:
    _, qspans, _ = shell_lex.lex_statements(masked, bs_escape_in_dq=bs_escape_in_dq)
    cleaned = shell_lex.strip_unquoted_comments(masked, qspans)
    _, clean_qspans, _ = shell_lex.lex_statements(cleaned, bs_escape_in_dq=bs_escape_in_dq)

    for m in _MERGE.finditer(cleaned):
        enclosing = next(((s, e) for s, e in clean_qspans if s <= m.start() < e), None)
        if enclosing is not None:
            # 非子 shell 引号内出现 gh pr merge（如 python -c "..."）：截断到该引号闭合处，防外层伪造 pin
            inner_tail = cleaned[m.end():enclosing[1] - 1]
            rest = _STMT_REST.match(inner_tail).group()
            if "--admin" in rest or not _PIN.search(rest):
                return True
        else:
            rest = _STMT_REST.match(cleaned, m.end()).group()
            if "--admin" in rest or not _has_unquoted_pin(rest):
                return True
    return False


def _merge_lock_single(command: str, subshell_spans: list[tuple[int, int]]) -> bool:
    masked = shell_lex.replace_spans(command, subshell_spans)
    if _merge_lock_single_pass(masked, bs_escape_in_dq=True):
        return True
    if '"' in masked and "\\" in masked:
        if _merge_lock_single_pass(masked, bs_escape_in_dq=False):
            return True
    return False


def merge_lock_violation(command: str) -> bool:
    return any(_merge_lock_single(cmd, spans) for cmd, spans in shell_lex.expand_commands_with_spans(command))


def _expand_braces(pattern: str) -> list[str] | None:
    """由内向外展开 {a,b}（含单元素 {a}，与 ripgrep globset 一致）；分支超过上限返回 None，按命中处理。"""
    items, done = [pattern], []
    while items:
        item = items.pop()
        m = _BRACE_INNER.search(item)
        if m is None:
            done.append(item)
            continue
        items += [item[:m.start()] + alt + item[m.end():] for alt in m.group(1).split(",")]
        if len(items) + len(done) > _MAX_BRACE_EXPAND:
            return None
    return done


def _probe_pairs(segment: str, secrets: list[str]) -> list[tuple[str, str]]:
    """为单段 glob 生成 (密钥样本, 中性对照)：glob 能匹配样本却匹配不到对照，才算定向指向密钥。"""
    prefix = re.split(r"[*?\[]", segment, maxsplit=1)[0]
    # 后缀规则的样本沿用 glob 字面前缀；前缀可能已含后缀的一部分（prod.k?y），所以也在每个字面点处截断再试
    bases = {prefix} | {prefix[:i] for i, ch in enumerate(prefix) if ch == "."}
    pairs = []
    for rule in secrets:
        if rule.endswith("/"):
            continue
        if rule.startswith("*"):  # *.pem 这类后缀规则：prod*.k?y -> prodx.key，prod.k?y -> prod.key
            pairs += [(f"{b}{fill}{rule[1:]}", f"{b}{fill}.txt") for b in bases for fill in ("", "x")]
        else:  # .env / .env.* 这类前缀规则
            sample = rule.replace("*", "local")
            pairs.append((sample, re.sub(r"^\.[^.]*", "normal", sample)))
    return pairs


def _glob_targets_secret(raw_glob: str, secrets: list[str]) -> bool:
    cleaned = raw_glob.strip().strip('"').strip("'")
    if not cleaned or cleaned.startswith("!"):
        return False
    branches = _expand_braces(cleaned)
    if branches is None:
        return True
    dirs = [r.rstrip("/").lower() for r in secrets if r.endswith("/")]
    for branch in branches:
        norm = re.sub(r"/{2,}", "/", branch.replace("\\", "/").lower())
        while norm.startswith("./"):
            norm = norm[2:]
        r = core.rel(norm)
        if core.match_any(r if r is not None else norm, secrets):
            return True
        segs = [s for s in norm.split("/") if s]
        if not segs:
            continue
        for seg in segs[:-1]:
            if any(fnmatchcase(d, seg) and not fnmatchcase("normaldir", seg) for d in dirs):
                return True
        last = segs[-1]
        if any(fnmatchcase(s, last) and not fnmatchcase(n, last) for s, n in _probe_pairs(last, secrets)):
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

    if read_glob and _glob_targets_secret(read_glob, [s.lower() for s in policy["secrets"]]):
        return "deny", f"{read_glob} 搜索模式可匹配密钥类文件，禁止读取。"

    if command:
        expanded = shell_lex.expand_commands_with_spans(command)
        for cmd, _ in expanded:
            for rule in policy["command_rules"]:
                if re.search(rule["pattern"], cmd):
                    return "deny", f"[{rule['id']}] {rule['message']}"
        for cmd, _ in expanded:
            if _no_verify_single(cmd):
                return "deny", NO_VERIFY_MESSAGE
        for cmd, spans in expanded:
            if _merge_lock_single(cmd, spans):
                return "deny", MERGE_LOCK_MESSAGE
    return "allow", ""
