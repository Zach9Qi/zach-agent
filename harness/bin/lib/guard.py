"""工具调用守卫与收尾门禁。纯函数，钩子和测试共用。"""
from __future__ import annotations

import os
import re

from . import core

# 会写文件的命令特征（重定向单独处理）
WRITE_TOKENS = re.compile(
    r"\btee\b|\bsed\s+-[a-zA-Z]*i|\bperl\s+-[a-zA-Z]*i|\b(mv|cp|rm|touch|truncate|chmod|ln|install)\s"
    r"|Set-Content|Add-Content|Out-File|New-Item|Remove-Item|Move-Item|Copy-Item|Rename-Item"
    r"|\bgit\s+(checkout|restore|rm|mv|apply)\b|\bopen\([^)]*['\"][wa]|write_text|write_bytes|unlink\(|shutil\.",
    re.I,
)
REDIRECT = re.compile(r"(?<![0-9&])>{1,2}\s*([^\s|;&<>]+)")
HX_CALL = re.compile(r"harness[\\/]+bin[\\/]+hx\.py")
# heredoc 正文是数据不是命令；但喂给解释器的 heredoc（bash <<EOF）就是命令，不能剥离
HEREDOC = re.compile(r"(<<-?\s*['\"]?(\w+)['\"]?[^\n]*)\n.*?\n[ \t]*\2[ \t]*(?=\n|$)", re.S)
INTERPRETER_HEREDOC = re.compile(r"\b(sh|bash|zsh|python\d*|node|pwsh|powershell|perl|ruby)\b[^\n|;&]*<<")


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


def _writes_protected(cmd: str, policy: dict) -> bool:
    if not INTERPRETER_HEREDOC.search(cmd):
        cmd = HEREDOC.sub(lambda m: m.group(1), cmd)
    text = HX_CALL.sub(" ", cmd).replace("\\", "/")
    guarded = [p for p in policy["protected"] + policy["machine_state"]]

    def hits(s: str) -> bool:
        s = s.strip("'\"")
        if s.startswith("./"):
            s = s[2:]
        return any(s.startswith(p) or s == p.rstrip("/") for p in guarded)

    for target in REDIRECT.findall(text):
        if target.lower() not in ("/dev/null", "nul") and hits(target):
            return True
    if WRITE_TOKENS.search(text):
        return any(p in text for p in guarded)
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
