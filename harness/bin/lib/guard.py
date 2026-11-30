"""工具调用守卫与收尾门禁。纯函数，钩子和测试共用。"""
from __future__ import annotations

import ast
import os
import posixpath
import re
import textwrap

from . import core

HX_CALL = re.compile(r"harness[\\/]+bin[\\/]+hx\.py$")
HEREDOC = re.compile(r"(<<-?\s*(['\"]?)([A-Za-z_]\w*)\2)([^\n]*)\n(?:(.*?)\n)?[ \t]*\3[ \t]*(?=\n|$)", re.S)
HD_TOKEN = re.compile(r"^__HX_HD_(\d+)__$")
ENV_TMP_PREFIX = re.compile(r"^(\$\{?(?:TMPDIR|TEMP|TMP)\}?|\$env:(?:TMPDIR|TEMP|TMP))(?=/|$)", re.I)
WIN_DRIVE = re.compile(r"^[a-zA-Z]:(?:/|$)")
MSYS_DRIVE = re.compile(r"^/([a-zA-Z])(?=/|$)")
VAR_REF = re.compile(r"\$\{([A-Za-z_]\w*)\}|\$env:([A-Za-z_]\w*)|\$([A-Za-z_]\w*)")
MKTEMP_ASSIGN = re.compile(r"^\$?([A-Za-z_]\w*)\s*=\s*(?:\$\(\s*mktemp\b[^)]*\)|`\s*mktemp\b[^`]*`)")
PS_VAR_ASSIGN = re.compile(r"^\$([A-Za-z_]\w*)\s*=\s*(\"[^\"]*\"|'[^']*'|[^\s;|&<>]+)\s*$")
SH_LEADING_ASSIGN = re.compile(r"^([A-Za-z_]\w*)=(\"[^\"]*\"|'[^']*'|[^\s;|&<>]+)(?:\s+|$)")

PY_PATH_CTORS = {"Path", "PurePath", "PosixPath", "WindowsPath", "PurePosixPath", "PureWindowsPath"}
PY_TEMP_CALLS = {"mkdtemp", "NamedTemporaryFile", "TemporaryDirectory", "gettempdir"}
PY_TEMP_ENV_KEYS = {"TEMP", "TMP", "TMPDIR"}
PY_SINGLE_WRITE_FUNCS = {"remove", "unlink", "mkdir", "makedirs", "rmdir", "removedirs", "chmod", "truncate", "rmtree"}
PY_BOTH_WRITE_FUNCS = {"rename", "replace", "renames", "move"}
PY_DST_WRITE_FUNCS = {"copy", "copy2", "copyfile", "copytree"}
PY_WRITE_METHODS = {"write_text", "write_bytes", "unlink", "touch", "mkdir", "rmdir", "chmod"}


def evaluate(*, command: str | None = None, path: str | None = None,
             read_path: str | None = None, policy: dict | None = None, env=None) -> tuple[str, str]:
    """返回 ("allow"|"deny", 原因)。"""
    policy = policy or core.load_policy()
    env = os.environ if env is None else env
    unlocked = env.get(policy["unlock_env"]) == "1"

    if read_path:
        r = core.rel(read_path)
        target = r if r is not None else str(read_path).strip().strip('"').strip("'").replace("\\", "/")
        if core.match_any(target, policy["secrets"]):
            return "deny", f"{r or read_path} 是密钥类文件，禁止读取。"

    if path:
        r = core.rel(path)
        if r is None:
            return "deny", f"禁止写入仓库外的文件：{path}"
        if core.match_any(r, policy["secrets"]):
            return "deny", f"{r} 是密钥类文件，代理不得写入。"
        if not unlocked:
            if core.match_any(r, policy["machine_state"]):
                return "deny", f"{r} 由 hx 维护，只能通过 hx 命令修改（hx task / hx log / hx review）。"
            if core.match_any(r, policy["protected"]):
                return "deny", (f"{r} 是受保护的 harness 文件。改进建议写进 "
                                "docs/exec-plans/harness-backlog.md，由人类开启 harness 模式后实施。")

    if command:
        for rule in policy["command_rules"]:
            if re.search(rule["pattern"], command):
                return "deny", f"[{rule['id']}] {rule['message']}"
        if not unlocked and _writes_protected(command, policy):
            return "deny", ("命令看起来会改动受保护路径（harness/、.claude/、.agents/、.githooks/、.github/、"
                            "AGENTS.md、CLAUDE.md）。状态用 hx 命令改；harness 改进写进 harness-backlog.md。")
    return "allow", ""


def _root_posix() -> str:
    return core.ROOT.resolve().as_posix().rstrip("/")


def _resolve_abs(raw: str, cwd: str, root: str) -> str | None:
    s = raw.strip().strip("'\"`").replace("\\", "/")
    if not s or s.lower() in ("/dev/null", "nul", "-"):
        return None
    if s == "~" or s.startswith("~/"):
        s = os.path.expanduser(s).replace("\\", "/")
    s = ENV_TMP_PREFIX.sub("/tmp/_hx_env_tmp", s)
    if WIN_DRIVE.match(root):
        s = MSYS_DRIVE.sub(lambda m: m.group(1) + ":", s)
    if WIN_DRIVE.match(s):
        return posixpath.normpath(s if "/" in s[2:] else s + "/")
    if s.startswith("/"):
        return posixpath.normpath(s)
    return posixpath.normpath(cwd.rstrip("/") + "/" + s)


def _rel_to_root(raw: str, cwd: str, root: str) -> str | None:
    abs_p = _resolve_abs(raw, cwd, root)
    if abs_p is None:
        return None
    cmp_p = abs_p.lower() if WIN_DRIVE.match(root) else abs_p
    cmp_r = root.lower() if WIN_DRIVE.match(root) else root
    if cmp_p == cmp_r:
        return "."
    if cmp_p.startswith(cmp_r + "/"):
        return abs_p[len(root) + 1:]
    return None


def _hits_guarded(raw: str, guarded: list[str], cwd: str, root: str, *, allow_root: bool = True) -> bool:
    rel = _rel_to_root(raw, cwd, root)
    if rel is None:
        return False
    if rel == ".":
        return not allow_root
    return core.match_any(rel, guarded)


def _expand_vars(text: str, vars_map: dict[str, str]) -> str:
    def repl(m: re.Match[str]) -> str:
        name = m.group(1) or m.group(2) or m.group(3) or ""
        return vars_map.get(name, m.group(0))
    return VAR_REF.sub(repl, text)


def _call_qualname(node: ast.AST) -> tuple[str | None, str]:
    if isinstance(node, ast.Name):
        return None, node.id
    if isinstance(node, ast.Attribute):
        if isinstance(node.value, ast.Name):
            return node.value.id, node.attr
        return "*", node.attr
    return None, ""


def _eval_py_path(node: ast.AST | None, env: dict[str, set[str] | None]) -> set[str] | None:
    if node is None:
        return None
    if isinstance(node, ast.Constant) and isinstance(node.value, str):
        return {node.value}
    if isinstance(node, ast.Name):
        return env.get(node.id)
    if isinstance(node, ast.JoinedStr):
        acc = {""}
        for part in node.values:
            sub = _eval_py_path(part, env) if not isinstance(part, ast.FormattedValue) else _eval_py_path(part.value, env)
            if sub is None:
                if acc == {""}:
                    return None
                sub = {"_hx_dyn_"}
            acc = {a + b for a in acc for b in sub}
        return acc
    if isinstance(node, ast.BinOp) and isinstance(node.op, (ast.Div, ast.Add)):
        left = _eval_py_path(node.left, env)
        right = _eval_py_path(node.right, env)
        if left is None:
            return None
        if right is None:
            right = {"_hx_dyn_"}
        if isinstance(node.op, ast.Div):
            return {posixpath.join(a.replace("\\", "/"), b.replace("\\", "/")) for a in left for b in right}
        return {a + b for a in left for b in right}
    if isinstance(node, ast.Attribute) and node.attr == "parent":
        base = _eval_py_path(node.value, env)
        return {posixpath.dirname(p.replace("\\", "/").rstrip("/")) or "." for p in base} if base else None
    if isinstance(node, ast.Subscript):
        is_environ = (
            (isinstance(node.value, ast.Name) and node.value.id == "environ")
            or (
                isinstance(node.value, ast.Attribute)
                and node.value.attr == "environ"
                and isinstance(node.value.value, ast.Name)
                and node.value.value.id == "os"
            )
        )
        if is_environ and isinstance(node.slice, ast.Constant) and isinstance(node.slice.value, str):
            if node.slice.value.upper() in PY_TEMP_ENV_KEYS:
                return {"/tmp/_hx_env_tmp"}
    if isinstance(node, ast.Call):
        mod, fn = _call_qualname(node.func)
        if fn in PY_TEMP_CALLS:
            return {"/tmp/_hx_env_tmp" if fn == "gettempdir" else "/tmp/_hx_tmp"}
        is_env_get = (mod in (None, "os") and fn == "getenv") or (
            fn == "get"
            and isinstance(node.func, ast.Attribute)
            and (
                (isinstance(node.func.value, ast.Name) and node.func.value.id == "environ")
                or (
                    isinstance(node.func.value, ast.Attribute)
                    and node.func.value.attr == "environ"
                    and isinstance(node.func.value.value, ast.Name)
                    and node.func.value.value.id == "os"
                )
            )
        )
        if is_env_get and node.args and isinstance(node.args[0], ast.Constant) and isinstance(node.args[0].value, str):
            if node.args[0].value.upper() in PY_TEMP_ENV_KEYS:
                return {"/tmp/_hx_env_tmp"}
        if fn in PY_PATH_CTORS:
            if not node.args:
                return {"."}
            cur = {""}
            for idx, arg in enumerate(node.args):
                part = _eval_py_path(arg, env)
                if part is None:
                    return None if idx == 0 else {posixpath.join(a, "_hx_dyn_") for a in cur}
                cur = part if idx == 0 else {posixpath.join(a.replace("\\", "/"), b.replace("\\", "/")) for a in cur for b in part}
            return cur
        if fn == "join" and mod in ("path", "posixpath", "ntpath", "*"):
            cur = {""}
            for idx, arg in enumerate(node.args):
                part = _eval_py_path(arg, env)
                if part is None:
                    return None if idx == 0 else {posixpath.join(a, "_hx_dyn_") for a in cur}
                cur = part if idx == 0 else {posixpath.join(a.replace("\\", "/"), b.replace("\\", "/")) for a in cur for b in part}
            return cur
        if fn in ("abspath", "realpath", "normpath", "expanduser") and mod in ("path", "posixpath", "ntpath", "*") and len(node.args) == 1:
            return _eval_py_path(node.args[0], env)
        if fn in ("resolve", "expanduser", "absolute") and not node.args:
            return _eval_py_path(node.func.value, env) if isinstance(node.func, ast.Attribute) else None
    return None


def _kw_arg(call: ast.Call, name: str) -> ast.AST | None:
    for kw in call.keywords:
        if kw.arg == name:
            return kw.value
    return None


def _is_write_mode(mode_node: ast.AST | None) -> bool:
    if mode_node is None:
        return False
    if isinstance(mode_node, ast.Constant) and isinstance(mode_node.value, str):
        return any(c in mode_node.value for c in "wax+")
    return True


def _collect_var_sources(tree: ast.AST) -> dict[str, list[ast.AST]]:
    sources: dict[str, list[ast.AST]] = {}

    def bind(tgt: ast.AST | None, val: ast.AST | None) -> None:
        if tgt is None or val is None:
            return
        if isinstance(tgt, ast.Name):
            sources.setdefault(tgt.id, []).append(val)
        elif isinstance(tgt, (ast.Tuple, ast.List)):
            if isinstance(val, (ast.Tuple, ast.List)) and len(tgt.elts) == len(val.elts):
                for t_elt, v_elt in zip(tgt.elts, val.elts):
                    bind(t_elt, v_elt)
            else:
                for t_elt in tgt.elts:
                    bind(t_elt, val)

    for node in ast.walk(tree):
        if isinstance(node, ast.Assign):
            for tgt in node.targets:
                bind(tgt, node.value)
        elif isinstance(node, (ast.AnnAssign, ast.AugAssign, ast.NamedExpr)):
            bind(node.target, node.value)
        elif isinstance(node, (ast.For, ast.AsyncFor, ast.comprehension)):
            bind(node.target, node.iter)
        elif isinstance(node, (ast.With, ast.AsyncWith)):
            for item in node.items:
                bind(item.optional_vars, item.context_expr)
    return sources


def _expr_literals(target_node: ast.AST | None, var_sources: dict[str, list[ast.AST]]) -> list[str]:
    if target_node is None:
        return []
    lits: list[str] = []
    seen_vars: set[str] = set()
    queue: list[ast.AST] = [target_node]
    while queue:
        cur = queue.pop()
        for sub in ast.walk(cur):
            if isinstance(sub, ast.Constant) and isinstance(sub.value, str):
                lits.append(sub.value)
            elif isinstance(sub, ast.Name) and sub.id not in seen_vars:
                seen_vars.add(sub.id)
                queue.extend(var_sources.get(sub.id, ()))
    return lits


def _python_writes_protected(code: str, guarded: list[str], cwd: str, root: str, policy: dict) -> bool:
    try:
        tree = ast.parse(textwrap.dedent(code).strip())
    except SyntaxError:
        return any(p in code.replace("\\", "/") for p in guarded)

    var_sources = _collect_var_sources(tree)
    env: dict[str, set[str] | None] = {}

    def check_expr(target_node: ast.AST | None, *, allow_root: bool = True) -> bool:
        paths = _eval_py_path(target_node, env)
        if paths is not None:
            return any(_hits_guarded(p, guarded, cwd, root, allow_root=allow_root) for p in paths)
        for lit in _expr_literals(target_node, var_sources):
            if _hits_guarded(lit, guarded, cwd, root, allow_root=False):
                return True
            stripped = lit.replace("\\", "/").lstrip("/")
            if stripped and stripped != lit and not WIN_DRIVE.match(lit.strip()):
                if any(stripped == g.rstrip("/") or (g.endswith("/") and stripped.startswith(g)) for g in guarded):
                    return True
        return False

    def visit(node: ast.AST) -> bool:
        if isinstance(node, ast.Assign):
            val = _eval_py_path(node.value, env)
            if visit(node.value):
                return True
            for tgt in node.targets:
                if isinstance(tgt, ast.Name):
                    env[tgt.id] = val
            return False
        if isinstance(node, ast.AnnAssign):
            val = _eval_py_path(node.value, env) if node.value else None
            if node.value and visit(node.value):
                return True
            if isinstance(node.target, ast.Name):
                env[node.target.id] = val
            return False
        if isinstance(node, ast.With):
            for item in node.items:
                val = _eval_py_path(item.context_expr, env)
                if visit(item.context_expr):
                    return True
                if isinstance(item.optional_vars, ast.Name):
                    env[item.optional_vars.id] = val
            return any(visit(stmt) for stmt in node.body)
        if isinstance(node, ast.Call):
            mod, fn = _call_qualname(node.func)
            if (mod in (None, "io", "codecs") and fn == "open"):
                mode = node.args[1] if len(node.args) >= 2 else _kw_arg(node, "mode")
                target = node.args[0] if node.args else _kw_arg(node, "file")
                if _is_write_mode(mode) and check_expr(target):
                    return True
            elif isinstance(node.func, ast.Attribute) and mod not in ("os", "shutil", "subprocess"):
                if fn == "open":
                    mode = node.args[0] if node.args else _kw_arg(node, "mode")
                    if _is_write_mode(mode) and check_expr(node.func.value):
                        return True
                elif fn in PY_WRITE_METHODS:
                    if check_expr(node.func.value, allow_root=(fn not in ("unlink", "rmdir"))):
                        return True
                elif fn in ("rename", "replace") and len(node.args) == 1 and not node.keywords:
                    # Path.replace(dst) 仅 1 个参数；str.replace(old, new) 至少 2 个参数
                    if check_expr(node.func.value) or check_expr(node.args[0]):
                        return True
            elif mod in (None, "os", "shutil"):
                if fn in PY_SINGLE_WRITE_FUNCS:
                    target = node.args[0] if node.args else _kw_arg(node, "path")
                    if check_expr(target, allow_root=(fn != "rmtree")):
                        return True
                elif fn in PY_BOTH_WRITE_FUNCS:
                    src = node.args[0] if node.args else _kw_arg(node, "src")
                    dst = node.args[1] if len(node.args) >= 2 else _kw_arg(node, "dst")
                    if check_expr(src) or check_expr(dst):
                        return True
                elif fn in PY_DST_WRITE_FUNCS:
                    dst = node.args[1] if len(node.args) >= 2 else _kw_arg(node, "dst")
                    if check_expr(dst):
                        return True
            elif (mod == "subprocess" and fn in ("run", "Popen", "call", "check_call", "check_output")) or (mod == "os" and fn == "system"):
                if node.args and isinstance(node.args[0], ast.Constant) and isinstance(node.args[0].value, str):
                    if _writes_protected(node.args[0].value, policy, _cwd=cwd):
                        return True
        for child in ast.iter_child_nodes(node):
            if visit(child):
                return True
        return False

    return visit(tree)


def _split_segments(text: str) -> list[str]:
    segs, buf = [], []
    quote: str | None = None
    paren_depth = 0
    i, n = 0, len(text)
    while i < n:
        ch = text[i]
        if quote == "'":
            buf.append(ch)
            if ch == "'":
                quote = None
            i += 1
            continue
        if quote == '"':
            buf.append(ch)
            if ch == "\\" and i + 1 < n and text[i + 1] in ('"', "\\"):
                buf.append(text[i + 1])
                i += 2
                continue
            if ch == '"':
                quote = None
            i += 1
            continue
        if ch in ("'", '"'):
            quote = ch
            buf.append(ch)
            i += 1
            continue
        if ch == "$" and i + 1 < n and text[i + 1] == "(":
            paren_depth += 1
            buf.append("$(")
            i += 2
            continue
        if ch == ")" and paren_depth > 0:
            paren_depth -= 1
            buf.append(ch)
            i += 1
            continue
        if paren_depth == 0:
            if ch in ("\n", ";"):
                segs.append("".join(buf))
                buf = []
                i += 1
                continue
            if ch in ("&", "|") and i + 1 < n and text[i + 1] == ch:
                segs.append("".join(buf))
                buf = []
                i += 2
                continue
            if ch == "|" and (i == 0 or text[i - 1] != ">"):
                segs.append("".join(buf))
                buf = []
                i += 1
                continue
        buf.append(ch)
        i += 1
    if buf:
        segs.append("".join(buf))
    return segs


def _extract_redirects(seg: str) -> tuple[str, list[str]]:
    clean, targets = [], []
    quote: str | None = None
    i, n = 0, len(seg)
    while i < n:
        ch = seg[i]
        if quote:
            clean.append(ch)
            if quote == '"' and ch == "\\" and i + 1 < n and seg[i + 1] in ('"', "\\"):
                clean.append(seg[i + 1])
                i += 2
                continue
            if ch == quote:
                quote = None
            i += 1
            continue
        if ch in ("'", '"'):
            quote = ch
            clean.append(ch)
            i += 1
            continue
        if ch == ">" and (i == 0 or seg[i - 1] != "<"):
            if clean and clean[-1] in ("1", "2", "&"):
                clean.pop()
            i += 1
            if i < n and seg[i] in (">", "|"):
                i += 1
            if i < n and seg[i] == "&":
                # 2>&1 或 >&- 等文件描述符重定向，不产生新文件写入目标
                i += 1
                while i < n and not seg[i].isspace():
                    i += 1
                continue
            while i < n and seg[i] in (" ", "\t"):
                i += 1
            tok = []
            tq: str | None = None
            while i < n:
                c = seg[i]
                if tq:
                    if tq == '"' and c == "\\" and i + 1 < n and seg[i + 1] in ('"', "\\"):
                        tok.append(seg[i + 1])
                        i += 2
                        continue
                    if c == tq:
                        tq = None
                    else:
                        tok.append(c)
                    i += 1
                    continue
                if c in ("'", '"'):
                    tq = c
                    i += 1
                    continue
                if c.isspace() or c in (";", "|", "&", "<", ">"):
                    break
                tok.append(c)
                i += 1
            if tok:
                targets.append("".join(tok))
            continue
        clean.append(ch)
        i += 1
    return "".join(clean), targets


def _tokenize_shell(seg: str) -> list[str]:
    tokens, cur = [], []
    in_tok = False
    quote: str | None = None
    i, n = 0, len(seg)
    while i < n:
        ch = seg[i]
        if quote == "'":
            cur.append(ch)
            if ch == "'":
                quote = None
            i += 1
            continue
        if quote == '"':
            if ch == "\\" and i + 1 < n and seg[i + 1] in ('"', "\\"):
                cur.append(seg[i + 1])
                i += 2
                continue
            if ch == '"':
                quote = None
            else:
                cur.append(ch)
            i += 1
            continue
        if ch in ("'", '"'):
            quote = ch
            in_tok = True
            i += 1
            continue
        if ch.isspace():
            if in_tok:
                tokens.append("".join(cur))
                cur = []
                in_tok = False
            i += 1
            continue
        if ch == "\\" and i + 1 < n and seg[i + 1] in (" ", '"', "'"):
            in_tok = True
            cur.append(seg[i + 1])
            i += 2
            continue
        in_tok = True
        cur.append(ch)
        i += 1
    if in_tok:
        tokens.append("".join(cur))
    return tokens


def _dst_hits_guarded(srcs: list[str], dst: str, guarded: list[str], cwd: str, root: str) -> bool:
    if _hits_guarded(dst, guarded, cwd, root):
        return True
    if _rel_to_root(dst, cwd, root) == ".":
        for src in srcs:
            base = posixpath.basename(src.replace("\\", "/").rstrip("/"))
            if base and _hits_guarded(base, guarded, cwd, root):
                return True
    return False


def _positional_args(args: list[str], opts_with_val: set[str] = frozenset()) -> list[str]:
    out = []
    after_dd = False
    i = 0
    while i < len(args):
        a = args[i]
        if after_dd:
            out.append(a)
        elif a == "--":
            after_dd = True
        elif a in opts_with_val:
            i += 1
        elif a.startswith("-") and a != "-":
            pass
        else:
            out.append(a)
        i += 1
    return out


def _sed_perl_targets(exe: str, args: list[str]) -> list[str]:
    in_place = any(a.startswith("--in-place") or (a.startswith("-") and not a.startswith("--") and "i" in a[1:]) for a in args)
    if not in_place:
        return []
    has_explicit_expr = False
    pos = []
    after_dd = False
    i = 0
    while i < len(args):
        a = args[i]
        if after_dd:
            pos.append(a)
        elif a == "--":
            after_dd = True
        elif a in ("-e", "-f"):
            has_explicit_expr = True
            i += 1
        elif a.startswith(("-e", "-f")) and len(a) > 2:
            has_explicit_expr = True
        elif a == "-i" and exe == "sed" and i + 1 < len(args) and args[i + 1] == "":
            i += 1
        elif a.startswith("-"):
            pass
        else:
            pos.append(a)
        i += 1
    return pos if has_explicit_expr else pos[1:]


def _ps_targets(exe: str, args: list[str]) -> list[str]:
    named_targets = []
    pos = []
    skip_val_opts = {"-value", "-itemtype", "-encoding", "-filter", "-include", "-exclude", "-credential", "-stream"}
    target_opts = {"-path", "-literalpath", "-filepath", "-destination"}
    copy_only_dst = exe in ("copy-item", "ci")
    dst_vals = []
    i = 0
    while i < len(args):
        low = args[i].lower()
        if low in target_opts and i + 1 < len(args):
            val = args[i + 1]
            if low == "-destination":
                dst_vals.append(val)
            named_targets.append(val)
            i += 2
            continue
        if low in skip_val_opts and i + 1 < len(args):
            i += 2
            continue
        if low.startswith("-"):
            i += 1
            continue
        pos.append(args[i])
        i += 1
    if copy_only_dst:
        return dst_vals if dst_vals else (pos[-1:] if len(pos) >= 2 else [])
    if named_targets:
        return named_targets
    if exe in ("move-item", "mi", "rename-item", "rni"):
        return pos[:2]
    return pos[:1]


def _writes_protected(cmd: str, policy: dict, *, _cwd: str | None = None) -> bool:
    root = _root_posix()
    cwd = _cwd or root
    guarded = list(policy["protected"] + policy["machine_state"])

    bodies: list[str] = []

    def _stash_hd(m: re.Match[str]) -> str:
        idx = len(bodies)
        bodies.append(m.group(5) or "")
        return f" __HX_HD_{idx}__ {m.group(4)}"

    stripped = HEREDOC.sub(_stash_hd, cmd)
    vars_map: dict[str, str] = {}

    for raw_seg in _split_segments(stripped):
        seg = raw_seg.strip()
        if not seg:
            continue

        m_mk = MKTEMP_ASSIGN.match(seg)
        if m_mk:
            vars_map[m_mk.group(1)] = "/tmp/_hx_mktemp"
            continue

        m_ps = PS_VAR_ASSIGN.match(seg)
        if m_ps:
            vars_map[m_ps.group(1)] = _expand_vars(m_ps.group(2).strip("'\""), vars_map)
            continue

        while True:
            m_sh = SH_LEADING_ASSIGN.match(seg)
            if not m_sh:
                break
            vars_map[m_sh.group(1)] = _expand_vars(m_sh.group(2).strip("'\""), vars_map)
            seg = seg[m_sh.end():].lstrip()
        if not seg:
            continue

        clean_seg, redirects = _extract_redirects(seg)
        for target in redirects:
            if not HD_TOKEN.match(target) and _hits_guarded(_expand_vars(target, vars_map), guarded, cwd, root):
                return True

        raw_tokens = _tokenize_shell(clean_seg)
        tokens = [_expand_vars(t, vars_map) for t in raw_tokens]
        while tokens and tokens[0] in ("env", "command", "nohup", "nice"):
            tokens.pop(0)
        if not tokens:
            continue

        exe = tokens[0].replace("\\", "/").rsplit("/", 1)[-1].lower()
        for suf in (".exe", ".cmd", ".bat"):
            if exe.endswith(suf):
                exe = exe[:-len(suf)]
                break
        args = tokens[1:]

        if exe.startswith("python") and args and HX_CALL.search(args[0]):
            continue

        hd_indices = [int(m.group(1)) for a in args if (m := HD_TOKEN.match(a))]
        args = [a for a in args if not HD_TOKEN.match(a)]

        if exe in ("cd", "set-location", "sl", "pushd"):
            pos = _positional_args(args)
            if pos and pos[0] != "-":
                next_cwd = _resolve_abs(pos[0], cwd, root)
                if next_cwd:
                    cwd = next_cwd
            continue

        if exe.startswith("python") or exe == "py":
            for idx in hd_indices:
                if _python_writes_protected(bodies[idx], guarded, cwd, root, policy):
                    return True
            for i, a in enumerate(args):
                if a == "-c" and i + 1 < len(args):
                    if _python_writes_protected(args[i + 1], guarded, cwd, root, policy):
                        return True
            continue

        if exe in ("sh", "bash", "zsh", "pwsh", "powershell"):
            for idx in hd_indices:
                if _writes_protected(bodies[idx], policy, _cwd=cwd):
                    return True
            for i, a in enumerate(args):
                if a.lower() in ("-c", "-command") and i + 1 < len(args):
                    if _writes_protected(args[i + 1], policy, _cwd=cwd):
                        return True
            continue

        if exe in ("node", "bun", "deno") and hd_indices:
            for idx in hd_indices:
                if any(p in bodies[idx].replace("\\", "/") for p in guarded):
                    return True
            continue

        if exe in ("cp", "ln", "install"):
            target_dir = None
            for i, a in enumerate(args):
                if a in ("-t", "--target-directory") and i + 1 < len(args):
                    target_dir = args[i + 1]
                elif a.startswith("--target-directory="):
                    target_dir = a.split("=", 1)[1]
            pos = _positional_args(args, {"-t", "--target-directory", "-m", "-o", "-g", "-S"})
            if target_dir is not None:
                if _dst_hits_guarded(pos, target_dir, guarded, cwd, root):
                    return True
            elif len(pos) >= 2:
                if _dst_hits_guarded(pos[:-1], pos[-1], guarded, cwd, root):
                    return True
            continue

        if exe == "mv":
            target_dir = None
            for i, a in enumerate(args):
                if a in ("-t", "--target-directory") and i + 1 < len(args):
                    target_dir = args[i + 1]
                elif a.startswith("--target-directory="):
                    target_dir = a.split("=", 1)[1]
            pos = _positional_args(args, {"-t", "--target-directory", "-S"})
            if target_dir is not None:
                if any(_hits_guarded(p, guarded, cwd, root) for p in pos) or _dst_hits_guarded(pos, target_dir, guarded, cwd, root):
                    return True
            elif len(pos) >= 2:
                if any(_hits_guarded(p, guarded, cwd, root) for p in pos[:-1]) or _dst_hits_guarded(pos[:-1], pos[-1], guarded, cwd, root):
                    return True
            continue

        if exe in ("sed", "perl"):
            if any(_hits_guarded(t, guarded, cwd, root) for t in _sed_perl_targets(exe, args)):
                return True
            continue

        if exe == "tee":
            if any(_hits_guarded(t, guarded, cwd, root) for t in _positional_args(args)):
                return True
            continue

        if exe in ("rm", "unlink", "touch", "truncate", "mkdir", "rmdir"):
            allow_root = exe not in ("rm", "rmdir")
            pos = _positional_args(args, {"-s", "-r"} if exe == "truncate" else frozenset())
            if any(_hits_guarded(t, guarded, cwd, root, allow_root=allow_root) for t in pos):
                return True
            continue

        if exe in ("chmod", "chown"):
            pos = _positional_args(args)
            if any(_hits_guarded(t, guarded, cwd, root) for t in pos[1:]):
                return True
            continue

        if exe == "git":
            git_cwd = cwd
            sub = None
            sub_args: list[str] = []
            i = 0
            while i < len(args):
                a = args[i]
                if sub is None:
                    if a == "-C" and i + 1 < len(args):
                        nc = _resolve_abs(args[i + 1], git_cwd, root)
                        if nc:
                            git_cwd = nc
                        i += 2
                        continue
                    if a in ("-c", "--git-dir", "--work-tree") and i + 1 < len(args):
                        i += 2
                        continue
                    if a.startswith("-"):
                        i += 1
                        continue
                    sub = a
                else:
                    sub_args.append(a)
                i += 1
            if sub in ("rm", "mv", "restore"):
                if any(_hits_guarded(t, guarded, git_cwd, root) for t in _positional_args(sub_args, {"-s", "--source"})):
                    return True
            elif sub == "checkout":
                candidates = sub_args[sub_args.index("--") + 1:] if "--" in sub_args else _positional_args(sub_args, {"-b", "-B"})
                if any(_hits_guarded(t, guarded, git_cwd, root) for t in candidates):
                    return True
            elif sub == "apply":
                for idx in hd_indices:
                    for m_hdr in re.finditer(r"(?m)^\+\+\+\s+[ab]/(\S+)", bodies[idx]):
                        if _hits_guarded(m_hdr.group(1), guarded, git_cwd, root):
                            return True
                for p in _positional_args(sub_args, {"--directory"}):
                    if _hits_guarded(p, guarded, git_cwd, root):
                        return True
            continue

        if exe in ("set-content", "sc", "add-content", "ac", "out-file", "new-item", "ni",
                   "remove-item", "ri", "del", "erase", "move-item", "mi", "copy-item", "ci",
                   "rename-item", "rni"):
            allow_root = exe not in ("remove-item", "ri", "del", "erase")
            if any(_hits_guarded(t, guarded, cwd, root, allow_root=allow_root) for t in _ps_targets(exe, args)):
                return True
            continue

    return False


def stop_decision(*, dirty: list[str], fingerprint: str, receipt: dict | None,
                  full_required: bool, already_blocked: bool) -> tuple[bool, str]:
    """收尾门禁。返回 (是否放行, 拦截原因)。"""
    if not dirty:
        return True, ""
    if (receipt and receipt.get("passed") and receipt.get("fingerprint") == fingerprint
            and (receipt.get("mode") == "full" or not full_required)):
        return True, ""
    if already_blocked:
        return True, ""  # 同一份改动只拦一次，防止死循环；事件会记入 events.log 供审计
    mode = "--full" if full_required else "--fast"
    if receipt and receipt.get("fingerprint") == fingerprint:
        state = "最近一次验证没有通过" if not receipt.get("passed") else "只跑了 fast 验证"
    else:
        state = "没有与当前改动匹配的验证回执"
    shown = ", ".join(dirty[:5]) + (" 等" if len(dirty) > 5 else "")
    return False, (
        f"[harness 收尾门禁] {len(dirty)} 个受管文件有改动，但{state}（{shown}）。"
        f"请运行 `python harness/bin/hx.py verify {mode}` 并修复所有失败项，"
        "再用 `hx log` 记录进度后结束。确实无法完成时，运行 `hx task block <id> --reason \"卡点\"` 说明原因。"
    )
