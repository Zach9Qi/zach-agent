"""审查触发与 PR 正文门禁（ADR-0008）。

“要不要审查”不再由代理自行判断：改到 policy.review.required_paths，或任务 risk 属于 required_risks，
就必须由 reviewer 审到 approve。三处共用同一套判定，只读，不写状态文件：
  - hx review-needed：代理在门禁全绿后自查，决定是否调用 reviewer；
  - PreToolUse 钩子：拦截 gh pr create / gh pr edit，正文必须经 --body-file 传入并通过检查（尽力而为）；
  - hx check pr：CI 的 pr-body 工作流用基线分支的检查程序复核 PR 正文与标签，这一层才是强制的。
"""
from __future__ import annotations

import os
import re
import shlex
from pathlib import Path

from . import checks, core

TASK_ID = re.compile(r"\bT-\d{3,}\b")
SECTION = re.compile(r"^##[ \t]+(.+?)[ \t]*$", re.M)
REVIEW_LINE = re.compile(r"^[ \t]*[-*][ \t]*审查[^\n]*$", re.M)
# 结论只认行尾的固定写法：自由行文里的“尚未 approve”“等待 approve”不能算通过
FINAL = re.compile(r"最终结论[:：][ \t]*(approve|交人类决定)[ \t]*[。.]?[ \t]*$")
PLACEHOLDER = re.compile(r"<[^<>\n]+>")
CONTINUATION = re.compile(r"[\\`][ \t]*\r?\n")
SEGMENT_SPLIT = re.compile(r"&&|\|\||;|\||&|\n")
GH = {"gh", "gh.exe"}
SHELLS = {"bash", "sh", "zsh", "pwsh", "powershell", "bash.exe", "pwsh.exe", "powershell.exe"}
ENV_ASSIGN = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*=")
CD = {"cd", "pushd", "Set-Location", "sl", "chdir"}
WRITE_HINT = re.compile(r">|\btee\b|Out-File|Set-Content|Add-Content")
API_WRITE_FLAGS = ("-f", "-F", "--field", "--raw-field", "--input", "-X", "--method")


# ---------- 判定 ----------

def sections(body: str) -> dict[str, str]:
    """二级标题 -> 该节正文（去首尾空白）。"""
    heads = list(SECTION.finditer(body))
    out: dict[str, str] = {}
    for i, m in enumerate(heads):
        end = heads[i + 1].start() if i + 1 < len(heads) else len(body)
        out[m.group(1).strip()] = body[m.end():end].strip()
    return out


def task_ids(task_section: str, branch: str) -> list[str]:
    """任务号取自正文“任务”一节；正文没写时回退分支名（task/T-xxx-短名）。"""
    found = TASK_ID.findall(task_section or "")
    if not found:
        found = TASK_ID.findall(branch or "")
    return list(dict.fromkeys(found))


def review_reasons(paths: list[str], tasks: list[str], policy: dict, rows: list[dict]) -> list[str]:
    """返回必须审查的原因；空列表表示不强制。"""
    cfg = policy["review"]
    reasons = []
    risk = {r["id"]: r["risk"] for r in rows}
    for tid in tasks:
        if risk.get(tid) in cfg["required_risks"]:
            reasons.append(f"任务 {tid} 的 risk 为 {risk[tid]}")
    hits = [p for p in paths if core.match_any(p, cfg["required_paths"])]
    if hits:
        shown = "、".join(hits[:8]) + ("等" if len(hits) > 8 else "")
        reasons.append(f"改动了需审查的路径：{shown}")
    return reasons


def check_pr_body(body: str, paths: list[str], policy: dict, rows: list[dict], *,
                  labels: list[str] | None, branch: str = "") -> list[str]:
    """labels 为 None 表示开 PR 前（钩子，标签未知）；列表表示 CI 上的实际标签。"""
    cfg = policy["review"]
    body = (body or "").lstrip("\ufeff")
    secs = sections(body)
    errors = []
    for name in cfg["pr_sections"]:
        if name not in secs:
            errors.append(f"PR 正文缺少“## {name}”一节（模板见 .github/pull_request_template.md）。")
        elif not secs[name]:
            errors.append(f"PR 正文“## {name}”一节为空；没有内容就写“无”。")

    reasons = review_reasons(paths, task_ids(secs.get("任务", ""), branch), policy, rows)
    if not reasons or (labels is not None and cfg["waiver_label"] in labels):
        return errors
    need = "本次改动必须经 reviewer 审查（" + "；".join(reasons) + "）"
    fmt = f"审查行须写明 reviewer 各轮结论，并以“最终结论：approve”结尾（三轮仍未通过写“最终结论：{cfg['human_marker']}”）"
    lines = REVIEW_LINE.findall(secs.get("证据", ""))
    if not lines:
        return errors + [f"{need}，但“## 证据”里没有“- 审查：”一行；{fmt}。"]
    line = lines[-1].strip()
    if PLACEHOLDER.search(line):
        return errors + [f"{need}，审查行还是模板占位：{line}"]
    if "reviewer" not in line:
        return errors + [f"{need}，审查行没有写明 reviewer：{line}"]
    m = FINAL.search(line)
    if not m:
        return errors + [f"{need}，{fmt}。当前：{line}"]
    if m.group(1) == cfg["human_marker"] and labels is not None:
        errors.append(f"审查最终结论为“{cfg['human_marker']}”，需要人类给 PR 加 `{cfg['waiver_label']}` 标签。")
    return errors


def non_test_added(numstat: list[str], policy: dict) -> int:
    """planner 的约 400 行规则只计非测试代码：测试、文档、锁文件与生成的子代理定义不计。"""
    exclude = policy["tests"]["globs"] + policy["review"]["size_exclude"]
    total = 0
    for line in numstat:
        parts = line.split("\t")
        if len(parts) < 3 or not parts[0].isdigit():
            continue
        if not core.match_any(parts[-1], exclude):
            total += int(parts[0])
    return total


RISK_ORDER = {"low": 0, "medium": 1, "high": 2}


def merge_rows(base_rows: list[dict], pr_rows: list[dict]) -> list[dict]:
    """CI 上同一任务取基线与 PR 两表中更高的 risk：PR 调低不生效，调高生效；PR 新增的任务取 PR 表。"""
    pr = {r["id"]: r for r in pr_rows}
    out = []
    for r in base_rows:
        other = pr.get(r["id"])
        if other and RISK_ORDER.get(other["risk"], -1) > RISK_ORDER.get(r["risk"], -1):
            r = {**r, "risk": other["risk"]}
        out.append(r)
    known = {r["id"] for r in base_rows}
    return out + [r for r in pr_rows if r["id"] not in known]


# ---------- git 与仓库上下文 ----------

def repo_root(cwd: Path | None) -> Path:
    r = core.git("rev-parse", "--show-toplevel", cwd=cwd) if cwd else None
    if r is not None and r.returncode == 0 and r.stdout.strip():
        return Path(r.stdout.strip())
    return core.ROOT


def _untracked(cwd: Path | None) -> list[str]:
    return [p for p in core.git("ls-files", "--others", "--exclude-standard", cwd=cwd).stdout.splitlines() if p]


def changed_paths(cwd: Path | None = None) -> list[str]:
    """相对基线的改动，含未提交与未跟踪文件：review-needed 常在提交前运行。
    --no-renames 让移出敏感目录的文件同时列出旧路径。"""
    base = core.base_ref(cwd)
    out = core.git("diff", "--name-only", "--no-renames", base, cwd=cwd).stdout
    return list(dict.fromkeys([p for p in out.splitlines() if p.strip()] + _untracked(cwd)))


def numstat(cwd: Path | None = None) -> list[str]:
    base = core.base_ref(cwd)
    lines = core.git("diff", "--numstat", "--no-renames", base, cwd=cwd).stdout.splitlines()
    for p in _untracked(cwd):
        try:
            n = len((Path(cwd or core.ROOT) / p).read_text(encoding="utf-8").splitlines())
        except (OSError, UnicodeDecodeError):
            continue
        lines.append(f"{n}\t0\t{p}")
    return lines


def current_branch(cwd: Path | None = None) -> str:
    # CI 检出的是 PR 合并提交（游离 HEAD），分支名只能取 GITHUB_HEAD_REF
    return os.environ.get("GITHUB_HEAD_REF") or core.git("branch", "--show-current", cwd=cwd).stdout.strip()


def spec_rows(root: Path) -> list[dict]:
    f = root / "docs" / "specs" / "README.md"
    return checks.parse_spec_table(f.read_text(encoding="utf-8")) if f.is_file() else []


# ---------- 钩子：gh pr create / edit ----------

def _lexer(text: str, punctuation: str = "") -> shlex.shlex:
    lex = shlex.shlex(text, posix=True, punctuation_chars=punctuation)
    lex.whitespace_split = True
    lex.escape = ""  # 关掉反斜杠转义：Windows 路径（C:\...\body.md）要原样保留
    lex.commenters = ""  # 默认的 # 注释会连同换行一起吞掉，下一行的命令就并进了注释；注释在分词前由 _strip_shell_comments 处理
    return lex


def _strip_shell_comments(text: str) -> str:
    """按 bash 规则在分词前去掉注释：引号外、词首的 # 到行尾（保留换行）。
    引号里的 "#16 修复" 是参数，pr#16.md 词中的 # 也不算；注释里的撇号不参与引号配对。"""
    out, quote, i = [], None, 0
    while i < len(text):
        c = text[i]
        if quote:
            if c == quote:
                quote = None
        elif c in "'\"":
            quote = c
        elif c == "#" and (i == 0 or text[i - 1] in " \t\n;|&("):
            nl = text.find("\n", i)
            if nl == -1:
                break
            i = nl
            continue
        out.append(c)
        i += 1
    return "".join(out)


def _segments(command: str) -> list[list[str]]:
    """按引号外的 && || ; | & 与换行切成若干段，每段是分词结果；引号里的分隔符不切。"""
    text = _strip_shell_comments(CONTINUATION.sub(" ", command))
    try:
        lex = _lexer(text, ";&|\n")
        lex.whitespace = " \t\r"
        segs, cur = [], []
        for tok in lex:
            if tok and set(tok) <= set(";&|\n"):
                segs.append(cur)
                cur = []
            else:
                cur.append(tok)
        return segs + [cur]
    except ValueError:  # 引号不配对（如未加引号的 heredoc 正文）：退回按字符切段
        out = []
        for seg in SEGMENT_SPLIT.split(text):
            try:
                out.append(list(_lexer(seg)))
            except ValueError:
                out.append(seg.split())
        return out


def _gh_calls(toks: list[str]):
    """找出段内处在命令位置的 gh pr create|edit 与写 pulls 的 gh api，返回 (子命令, 参数)。"""
    i = 0
    while i < len(toks) and ENV_ASSIGN.match(toks[i]):
        i += 1
    if i >= len(toks):
        return
    name = Path(toks[i]).name
    if name in SHELLS:
        for j in range(i + 1, len(toks) - 1):
            if toks[j] in ("-c", "-Command", "-command"):
                for sub in _segments(toks[j + 1]):
                    yield from _gh_calls(sub)
                return
        return
    if name not in GH:
        return
    rest = toks[i + 1:]
    if rest[:1] == ["api"]:
        if any("pulls" in t for t in rest) and any(t.split("=", 1)[0] in API_WRITE_FLAGS for t in rest):
            yield "api", rest[1:]
        return
    if rest[:1] != ["pr"]:
        return
    k = 1
    while k < len(rest) and rest[k] in ("-R", "--repo"):
        k += 2
    if k < len(rest) and rest[k] in ("create", "edit"):
        yield rest[k], rest[k + 1:]


def _flag(args: list[str], names: tuple[str, ...]) -> tuple[bool, str | None]:
    for j, a in enumerate(args):
        for n in names:
            if a == n:
                return True, args[j + 1] if j + 1 < len(args) else None
            if n.startswith("--") and a.startswith(n + "="):
                return True, a.split("=", 1)[1]
            if not n.startswith("--") and not a.startswith("--") and a.startswith(n) and len(a) > len(n):
                return True, a[len(n):]  # 短参数与值连写：-Fb.md、-b正文
    return False, None


def _read_body(f: Path) -> tuple[str | None, str]:
    try:
        return f.read_text(encoding="utf-8-sig"), ""
    except UnicodeDecodeError:
        return None, f"[pr-body] 正文文件 {f} 不是 UTF-8 编码（PowerShell 5.1 的 > 与 Out-File 默认写 UTF-16），请改用 UTF-8 写入。"
    except OSError:
        return None, f"[pr-body] 读不到正文文件 {f}。"


def pr_command_gate(command: str, cwd: Path | None, policy: dict, *, changed: list[str] | None = None,
                    branch: str | None = None, rows: list[dict] | None = None) -> tuple[str, str]:
    segs = _segments(command)
    for idx, seg in enumerate(segs):
        for sub, args in _gh_calls(seg):
            if sub == "api":
                return "deny", "[pr-body] 不要用 gh api 创建或修改 PR，改用 gh pr create/edit --body-file <文件>。"
            has_file, path = _flag(args, ("--body-file", "-F"))
            inline, _ = _flag(args, ("--body", "-b"))
            shortcut = sub == "create" and _flag(
                args, ("--fill", "--fill-first", "--fill-verbose", "-f", "--web", "-w"))[0]
            if inline or shortcut or (sub == "create" and not has_file):
                return "deny", ("[pr-body] gh pr create/edit 的正文必须用 --body-file <文件> 传入（先按 "
                                ".github/pull_request_template.md 写好文件），审查门禁要读取并核对它。")
            if not has_file:
                continue
            if not path or path == "-":
                return "deny", "[pr-body] --body-file 需要一个实际文件路径，不支持从 stdin 读取。"
            earlier = segs[:idx]
            # 钩子在命令执行前读文件：同一条命令里先写正文或先切目录，读到的是旧文件或别的文件
            if any(path in " ".join(s) and WRITE_HINT.search(" ".join(s)) for s in earlier):
                return "deny", "[pr-body] 先单独一步写好正文文件，再执行 gh pr create/edit。"
            f = Path(path)
            if not f.is_absolute() and any(s[:1] and s[0] in CD for s in earlier):
                return "deny", "[pr-body] 同一条命令里切换了目录，--body-file 请用绝对路径。"
            if not f.is_absolute():
                f = Path(cwd or core.ROOT) / f
            body, err = _read_body(f)
            if body is None:
                return "deny", err
            root = repo_root(cwd)
            errs = check_pr_body(
                body,
                changed if changed is not None else changed_paths(root),
                policy,
                rows if rows is not None else spec_rows(root),
                labels=None,
                branch=branch if branch is not None else current_branch(root),
            )
            if errs:
                return "deny", ("[pr-body] " + " ".join(errs)
                                + " 运行 `python harness/bin/hx.py review-needed` 查看判定依据。")
    return "allow", ""


def env_labels() -> list[str]:
    return [x.strip() for x in os.environ.get("PR_LABELS", "").split(",") if x.strip()]
