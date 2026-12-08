"""PreToolUse 守卫：只拦截读取密钥文件、高危命令和未锁定 SHA 的合并。纯函数，钩子和测试共用。

Claude 侧先由 .claude/settings.json 的原生 deny 拦截（Read 规则同时作用于 Grep/Glob），
这里是两种 CLI 共用的兜底，规则只求可读，不追求覆盖所有写法（见 ADR-0016）。
"""
from __future__ import annotations

import re
from fnmatch import fnmatchcase

from . import core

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
MERGE_LOCK_MESSAGE = ("[merge-lock] 代理自行合并须锁定已通过 CI 与审查的提交：gh pr merge <号> --squash --delete-branch "
                      "--match-head-commit <40 位完整字面 SHA>（取 reviewer approve 时的 HEAD，不用 $(...) 现取），"
                      "写在一行里；禁止 --admin 绕过分支保护。")

# 成对引号中性化为 ""（支持 bash \"、PowerShell `" / "" 与单引号 ''，分支首字符互不相交防回溯），
# 用于 git 语句级绕过钩子判定，避免提交信息或脚本文案里的 "commit -n" / "core.hooksPath foo" 误拦。
_QUOTED = re.compile(r'"(?:\\[^\n]|`[^\n]|""|[^"\\`\n])*"|\'(?:\'\'|[^\'\n])*\'')
_GIT_NO_VERIFY = re.compile(
    r"\b(?i:git(?:\.exe)?)\b[^\n;&|]*(?:"
    r"--unset(?:-all)?\s+(?i:core\.hooksPath)\b"
    r"|\b(?i:core\.hooksPath)(?:\s*=|[ \t]+(?![|;&])\S)"
    r"|\bcommit\b[^\n;&|]*\s-(?:(?![umcCFtS])[a-zA-Z])*n"
    r")"
)
NO_VERIFY_MESSAGE = "[no-verify] 禁止绕过 git 钩子。门禁失败就修复问题本身。"


def no_verify_violation(command: str) -> bool:
    neutralized = _QUOTED.sub('""', command)
    return bool(_GIT_NO_VERIFY.search(neutralized))


def merge_lock_violation(command: str) -> bool:
    for m in _MERGE.finditer(command):
        rest = _STMT_REST.match(command, m.end()).group()
        if "--admin" in rest or not _PIN.search(rest):
            return True
    return False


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
        for rule in policy["command_rules"]:
            if re.search(rule["pattern"], command):
                return "deny", f"[{rule['id']}] {rule['message']}"
        if no_verify_violation(command):
            return "deny", NO_VERIFY_MESSAGE
        if merge_lock_violation(command):
            return "deny", MERGE_LOCK_MESSAGE
    return "allow", ""
