"""命令行单遍词法切分、宿主引号解包与子 shell / eval 负载递归提取（供 guard.py 共用）。"""
from __future__ import annotations

import re
from typing import NamedTuple

MAX_SUBSHELL_DEPTH = 4

_ENV_ASSIGN = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*=")
_POSIX_SHELLS = frozenset({"sh", "bash", "zsh", "dash", "ash", "ksh", "fish"})
_POSIX_C_FLAG = re.compile(r"^-[A-Za-z]*c[A-Za-z]*$")
_POSIX_VAL_FLAGS = frozenset({"-o", "+o", "-O", "+O", "--rcfile", "--init-file"})
_PS_SHELLS = frozenset({"pwsh", "powershell"})
_PS_CMD_FLAG = re.compile(r"^-(?:c|co|com|comm|comma|comman|command)$", re.I)
_PS_VAL_FLAGS = frozenset({
    "-executionpolicy", "-ep", "-inputformat", "-outputformat",
    "-windowstyle", "-workingdirectory", "-configurationname", "-settingsfile",
})
_PS_EVALS = frozenset({"iex", "invoke-expression"})
_CMD_CK_PREFIX = re.compile(r"^(?:/[A-Za-z](?::[^\s/\"']*)?)*?/[ck]", re.I)
_CMD_WRAP_VAL_FLAGS: dict[str, frozenset[str]] = {
    "command": frozenset(),
    "exec": frozenset({"-a"}),
    "nohup": frozenset(),
    "time": frozenset({"-f", "-o", "--format", "--output"}),
    "sudo": frozenset({"-u", "-g", "-h", "-p", "-C", "-T", "-U", "-r", "-t", "--user", "--group", "--host", "--prompt"}),
    "nice": frozenset({"-n", "--adjustment"}),
    "timeout": frozenset({"-k", "-s", "--kill-after", "--signal"}),
}
_ENV_VAL_FLAGS = frozenset({"-u", "--unset", "-C", "--chdir", "-S", "--split-string"})


class Piece(NamedTuple):
    quote: str  # "", "'", '"'
    raw: str
    start: int
    end: int


class Token(NamedTuple):
    pieces: tuple[Piece, ...]
    start: int
    end: int

    @property
    def raw(self) -> str:
        return "".join(p.raw for p in self.pieces)


def lex_statements(command: str, *, bs_escape_in_dq: bool = True) -> tuple[list[list[Token]], list[tuple[int, int]], bool]:
    """单遍词法切分：返回 (语句 Token 列表, 成对引号区间列表, 是否存在未闭合引号)。"""
    n = len(command)
    i = 0
    statements: list[list[Token]] = []
    cur_stmt: list[Token] = []
    quote_spans: list[tuple[int, int]] = []
    has_unclosed = False

    def flush() -> None:
        nonlocal cur_stmt
        if cur_stmt:
            statements.append(cur_stmt)
            cur_stmt = []

    while i < n:
        ch = command[i]
        if ch in " \t":
            i += 1
            continue
        if ch in ("\\", "`") and i + 1 < n and command[i + 1] in ("\n", "\r"):
            i += 3 if (command[i + 1] == "\r" and i + 2 < n and command[i + 2] == "\n") else 2
            continue
        if ch == "#":
            while i < n and command[i] != "\n":
                i += 1
            continue
        if ch in ";|&\n\r(){}":
            flush()
            i += 1
            continue

        pieces: list[Piece] = []
        tok_start = i
        while i < n:
            c = command[i]
            if c in " \t;|&()\r\n{}":
                break
            if c in ("\\", "`") and i + 1 < n and command[i + 1] in ("\n", "\r"):
                break
            if c == "'":
                j = i + 1
                while j < n and command[j] != "'":
                    j += 1
                if j < n:
                    pieces.append(Piece("'", command[i:j + 1], i, j + 1))
                    quote_spans.append((i, j + 1))
                    i = j + 1
                else:
                    has_unclosed = True
                    pieces.append(Piece("", "'", i, i + 1))
                    i += 1
            elif c == '"':
                j = i + 1
                while j < n:
                    if bs_escape_in_dq and command[j] == "\\" and j + 1 < n:
                        j += 2
                        continue
                    if command[j] == "`" and j + 1 < n:
                        j += 2
                        continue
                    if command[j] == '"':
                        break
                    j += 1
                if j < n:
                    pieces.append(Piece('"', command[i:j + 1], i, j + 1))
                    quote_spans.append((i, j + 1))
                    i = j + 1
                else:
                    has_unclosed = True
                    pieces.append(Piece("", '"', i, i + 1))
                    i += 1
            else:
                u_start = i
                while i < n:
                    uc = command[i]
                    if uc == "\\" and i + 1 < n:
                        if command[i + 1] in ("\n", "\r"):
                            break
                        i += 2
                        continue
                    if uc == "`" and i + 1 < n and command[i + 1] in ("\n", "\r"):
                        break
                    if uc in " \t;|&()\r\n{}'\"":
                        break
                    i += 1
                if i > u_start:
                    pieces.append(Piece("", command[u_start:i], u_start, i))
        if pieces:
            cur_stmt.append(Token(tuple(pieces), tok_start, i))
    flush()
    return statements, quote_spans, has_unclosed


def unquote_token(tok: Token, mode: str) -> str:
    """按宿主引号语义解包单个 Token（mode: 'posix' | 'pwsh' | 'cmd'）。"""
    out: list[str] = []
    prev_quote = ""
    for piece in tok.pieces:
        if piece.quote == "'":
            if mode == "pwsh" and prev_quote == "'":
                out.append("'")
            out.append(piece.raw[1:-1])
        elif piece.quote == '"':
            if mode in ("pwsh", "cmd") and prev_quote == '"':
                out.append('"')
            inner = piece.raw[1:-1]
            if mode == "posix":
                inner = re.sub(r"\\([\"\\`$])", r"\1", inner)
                inner = re.sub(r"\\\r?\n", "", inner)
            elif mode == "pwsh":
                inner = re.sub(r"`([\"`'$])", r"\1", inner)
                inner = re.sub(r'\\(["\\])', r"\1", inner)
            else:
                inner = re.sub(r'\\(["\\])', r"\1", inner)
            out.append(inner)
        else:
            raw = piece.raw
            if mode == "posix":
                raw = re.sub(r"\\([^\r\n])", r"\1", raw)
            out.append(raw)
        prev_quote = piece.quote
    return "".join(out)


def cmd_basename(raw_token: str) -> str:
    base = raw_token.replace("\\", "/").rsplit("/", 1)[-1].lower()
    return base[:-4] if base.endswith(".exe") else base


def skip_command_prefixes(stmt: list[Token]) -> int:
    """跳过前导 `!`、环境变量赋值与 env/command/exec/nohup/time/sudo/nice/timeout 包装，返回实际命令 Token 下标。"""
    idx = 0
    while idx < len(stmt):
        text = unquote_token(stmt[idx], "posix")
        if text == "!" or _ENV_ASSIGN.match(text):
            idx += 1
            continue
        name = cmd_basename(text)
        if name == "env":
            idx += 1
            while idx < len(stmt):
                arg = unquote_token(stmt[idx], "posix")
                if arg in _ENV_VAL_FLAGS:
                    idx += 2
                elif arg.startswith("-") or _ENV_ASSIGN.match(arg):
                    idx += 1
                else:
                    break
            continue
        val_flags = _CMD_WRAP_VAL_FLAGS.get(name)
        if val_flags is not None:
            idx += 1
            while idx < len(stmt):
                arg = unquote_token(stmt[idx], "posix")
                if arg == "--":
                    idx += 1
                    break
                if arg in val_flags:
                    idx += 2
                elif arg.startswith("-"):
                    idx += 1
                else:
                    break
            if name == "timeout" and idx < len(stmt):
                idx += 1  # 跳过 timeout <duration> 位置参数
            continue
        break
    return idx


def _extract_cmd_ck_payload(rest: list[Token]) -> tuple[str, list[Token]] | None:
    """解析 cmd /c /k（含 `/c"..."` 与 `/d/s/c"..."` 粘连写法），返回 (负载文本, 对应 Token 切片)。"""
    j = 0
    while j < len(rest):
        tok = rest[j]
        first = tok.pieces[0]
        if first.quote == "":
            m = _CMD_CK_PREFIX.match(first.raw)
            if m:
                rem = first.raw[m.end():]
                if not rem and len(tok.pieces) == 1:
                    tail = rest[j + 1:]
                    if not tail:
                        return None
                    return " ".join(unquote_token(t, "cmd") for t in tail), tail
                new_pieces = (
                    (Piece("", rem, first.start + m.end(), first.end), *tok.pieces[1:])
                    if rem
                    else tok.pieces[1:]
                )
                trimmed = Token(new_pieces, new_pieces[0].start, tok.end)
                tail = [trimmed, *rest[j + 1:]]
                return " ".join(unquote_token(t, "cmd") for t in tail), tail
        flag = unquote_token(tok, "cmd")
        if flag.startswith("/"):
            j += 1
            continue
        break
    return None


def extract_subshell_payloads(command: str) -> tuple[list[str], list[tuple[int, int]]]:
    """提取语句命令位的子 shell / eval 负载字符串及其在原串中的字符区间。"""
    stmt_groups: list[list[list[Token]]] = []
    stmts, _, has_unclosed = lex_statements(command, bs_escape_in_dq=True)
    stmt_groups.append(stmts)
    if has_unclosed or ('"' in command and "\\" in command):
        ps_stmts, _, _ = lex_statements(command, bs_escape_in_dq=False)
        stmt_groups.append(ps_stmts)
    payloads: list[str] = []
    spans: list[tuple[int, int]] = []
    seen_spans: set[tuple[int, int]] = set()

    def add_payload(text: str, tok_slice: list[Token]) -> None:
        if not text.strip():
            return
        span = (tok_slice[0].start, tok_slice[-1].end)
        if span in seen_spans:
            return
        seen_spans.add(span)
        payloads.append(text)
        spans.append(span)

    for group in stmt_groups:
        for si, stmt in enumerate(group):
            idx = skip_command_prefixes(stmt)
            if idx >= len(stmt):
                continue
            cmd_name = cmd_basename(unquote_token(stmt[idx], "posix"))
            rest = stmt[idx + 1:]

            if cmd_name in _PS_EVALS and not rest:
                if si + 1 < len(group):
                    nxt = group[si + 1]
                    gap = command[stmt[idx].end:nxt[0].start].strip()
                    if gap == "(":
                        add_payload(" ".join(unquote_token(t, "pwsh") for t in nxt), nxt)
                continue
            if not rest:
                continue

            if cmd_name in _POSIX_SHELLS:
                j = 0
                while j < len(rest):
                    flag = unquote_token(rest[j], "posix")
                    if flag == "--":
                        break
                    if flag in _POSIX_VAL_FLAGS:
                        j += 2
                        continue
                    if _POSIX_C_FLAG.match(flag):
                        k = j + 1
                        if k < len(rest) and unquote_token(rest[k], "posix") == "--":
                            k += 1
                        if k < len(rest):
                            add_payload(unquote_token(rest[k], "posix"), [rest[k]])
                        break
                    if flag.startswith(("-", "+")):
                        j += 1
                        continue
                    break
            elif cmd_name in _PS_SHELLS:
                j = 0
                while j < len(rest):
                    flag = unquote_token(rest[j], "pwsh")
                    if _PS_CMD_FLAG.match(flag):
                        tail = rest[j + 1:]
                        if tail:
                            add_payload(" ".join(unquote_token(t, "pwsh") for t in tail), tail)
                        break
                    if flag.lower() in _PS_VAL_FLAGS:
                        j += 2
                        continue
                    if flag.startswith("-"):
                        j += 1
                        continue
                    break
            elif cmd_name == "cmd":
                hit = _extract_cmd_ck_payload(rest)
                if hit is not None:
                    add_payload(hit[0], hit[1])
            elif cmd_name == "eval":
                add_payload(" ".join(unquote_token(t, "posix") for t in rest), rest)
            elif cmd_name in _PS_EVALS:
                add_payload(" ".join(unquote_token(t, "pwsh") for t in rest), rest)
    return payloads, spans


def expand_commands_with_spans(command: str) -> list[tuple[str, list[tuple[int, int]]]]:
    """广度优先展开顶层及嵌套子 shell 命令（上限 4 层），每项附带本层子 shell 负载区间。"""
    out: list[tuple[str, list[tuple[int, int]]]] = []
    seen: set[str] = {command}
    queue: list[tuple[str, int]] = [(command, 0)]
    while queue:
        cur, depth = queue.pop(0)
        if depth < MAX_SUBSHELL_DEPTH:
            payloads, spans = extract_subshell_payloads(cur)
        else:
            payloads, spans = [], []
        out.append((cur, spans))
        for p in payloads:
            if p not in seen:
                seen.add(p)
                queue.append((p, depth + 1))
    return out


def replace_spans(text: str, spans: list[tuple[int, int]], repl: str = '""') -> str:
    if not spans:
        return text
    merged = sorted(spans)
    out: list[str] = []
    pos = 0
    for s, e in merged:
        if s < pos:
            continue
        out.append(text[pos:s])
        out.append(repl)
        pos = e
    out.append(text[pos:])
    return "".join(out)


def strip_unquoted_comments(command: str, quote_spans: list[tuple[int, int]]) -> str:
    """剔除引号外的 `# ...` 行尾注释（保留引号内如 `--body "Fixes #12"` 的内容）。"""
    out: list[str] = []
    n = len(command)
    i = 0
    q_idx = 0
    qn = len(quote_spans)
    at_token_start = True
    while i < n:
        while q_idx < qn and quote_spans[q_idx][1] <= i:
            q_idx += 1
        if q_idx < qn and quote_spans[q_idx][0] == i:
            s, e = quote_spans[q_idx]
            out.append(command[s:e])
            i = e
            at_token_start = False
            continue
        ch = command[i]
        if ch == "#" and at_token_start:
            while i < n and command[i] != "\n":
                i += 1
            at_token_start = True
            continue
        out.append(ch)
        at_token_start = ch in " \t\r\n;|&(){}"
        i += 1
    return "".join(out)
