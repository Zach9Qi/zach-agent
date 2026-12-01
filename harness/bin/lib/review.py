"""审查触发与 PR 正文门禁（ADR-0008）。

“要不要审查”不再由代理自行判断：改到 policy.review.required_paths，或任务 risk 属于 required_risks，
就必须由 reviewer 审到 approve。三处共用同一套判定，只读，不写状态文件：
  - hx review-needed：代理在门禁全绿后自查，决定是否调用 reviewer；
  - PreToolUse 钩子：拦截 gh pr create / gh pr edit，正文必须经 --body-file 传入并通过检查；
  - hx check pr：CI 的 pr-body 工作流按 PR 正文与标签复核，人类加的 review-waived 标签可豁免审查结论。
"""
from __future__ import annotations

import os
import re
import shlex
from pathlib import Path

from . import checks, core

TASK_ID = re.compile(r"\bT-\d{3,}\b")
SECTION = re.compile(r"^##[ \t]+(.+?)[ \t]*$", re.M)
VERDICT = re.compile(r"(?<![A-Za-z_])(approve|request_changes)(?![A-Za-z_])")
REVIEW_LINE = re.compile(r"^[ \t]*[-*][ \t]*审查[^\n]*$", re.M)
SEGMENT_SPLIT = re.compile(r"&&|\|\||;|\n")
GH = {"gh", "gh.exe"}
ENV_ASSIGN = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*=")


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


def final_verdict(line: str) -> str | None:
    found = VERDICT.findall(line)
    return found[-1] if found else None


def check_pr_body(body: str, paths: list[str], policy: dict, rows: list[dict], *,
                  labels: list[str] | None, branch: str = "") -> list[str]:
    """labels 为 None 表示开 PR 前（钩子，标签未知）；列表表示 CI 上的实际标签。"""
    cfg = policy["review"]
    secs = sections(body or "")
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
    lines = REVIEW_LINE.findall(secs.get("证据", ""))
    if not lines:
        return errors + [f"{need}，但“## 证据”里没有“- 审查：”一行。"]
    line = lines[-1]
    if "reviewer" not in line:
        return errors + [f"{need}，审查行没有写明 reviewer：{line.strip()}"]
    if cfg["human_marker"] in line:
        if labels is None:
            return errors
        return errors + [f"审查行写了“{cfg['human_marker']}”，需要人类给 PR 加 `{cfg['waiver_label']}` 标签。"]
    if final_verdict(line) != "approve":
        errors.append(f"{need}，审查行的最后结论不是 approve：{line.strip()}。"
                      "有 blocker/major 先修，再让 reviewer 复审到 approve；"
                      f"三轮仍未通过就写“{cfg['human_marker']}”。")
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


# ---------- git 与仓库上下文 ----------

def repo_root(cwd: Path | None) -> Path:
    r = core.git("rev-parse", "--show-toplevel", cwd=cwd) if cwd else None
    if r is not None and r.returncode == 0 and r.stdout.strip():
        return Path(r.stdout.strip())
    return core.ROOT


def _untracked(cwd: Path | None) -> list[str]:
    return [p for p in core.git("ls-files", "--others", "--exclude-standard", cwd=cwd).stdout.splitlines() if p]


def changed_paths(cwd: Path | None = None) -> list[str]:
    """相对基线的改动，含未提交与未跟踪文件：review-needed 常在提交前运行。"""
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

def _gh_pr_calls(command: str):
    """逐段找出 gh pr create|edit 调用，返回 (子命令, 其后参数)。"""
    for seg in SEGMENT_SPLIT.split(command):
        try:
            # 关掉反斜杠转义：Windows 路径（C:\...\body.md）要原样保留
            lex = shlex.shlex(seg, posix=True)
            lex.whitespace_split = True
            lex.escape = ""
            toks = list(lex)
        except ValueError:
            toks = seg.split()
        i = 0
        while i < len(toks) and ENV_ASSIGN.match(toks[i]):
            i += 1
        # 只认处在命令位置的 gh，`echo gh pr create` 之类的字面文本不算
        if len(toks) >= i + 3 and Path(toks[i]).name in GH and toks[i + 1] == "pr" \
                and toks[i + 2] in ("create", "edit"):
            yield toks[i + 2], toks[i + 3:]


def _flag(args: list[str], names: tuple[str, ...]) -> tuple[bool, str | None]:
    for j, a in enumerate(args):
        for n in names:
            if a == n:
                return True, args[j + 1] if j + 1 < len(args) else None
            if n.startswith("--") and a.startswith(n + "="):
                return True, a.split("=", 1)[1]
    return False, None


def pr_command_gate(command: str, cwd: Path | None, policy: dict, *, changed: list[str] | None = None,
                    branch: str | None = None, rows: list[dict] | None = None) -> tuple[str, str]:
    for sub, args in _gh_pr_calls(command):
        has_file, path = _flag(args, ("--body-file", "-F"))
        inline, _ = _flag(args, ("--body", "-b"))
        shortcut = sub == "create" and _flag(args, ("--fill", "--fill-first", "--fill-verbose", "-f", "--web", "-w"))[0]
        if inline or shortcut or (sub == "create" and not has_file):
            return "deny", ("[pr-body] gh pr create/edit 的正文必须用 --body-file <文件> 传入（先按 "
                            ".github/pull_request_template.md 写好文件），审查门禁要读取并核对它。")
        if not has_file:
            continue
        if not path or path == "-":
            return "deny", "[pr-body] --body-file 需要一个实际文件路径，不支持从 stdin 读取。"
        f = Path(path)
        if not f.is_absolute():
            f = Path(cwd or core.ROOT) / f
        try:
            body = f.read_text(encoding="utf-8")
        except OSError:
            return "deny", f"[pr-body] 读不到正文文件 {path}。"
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
