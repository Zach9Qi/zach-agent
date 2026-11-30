"""PreToolUse 守卫：只拦截读取密钥文件和高危命令。纯函数，钩子和测试共用。

写文件不再拦截：受保护路径的改动交给 PR 审查，不在本地自锁（见 ADR-0004）。
"""
from __future__ import annotations

import re

from . import core


def evaluate(*, command: str | None = None, read_path: str | None = None,
             policy: dict | None = None) -> tuple[str, str]:
    """返回 ("allow"|"deny", 原因)。"""
    policy = policy or core.load_policy()

    if read_path:
        r = core.rel(read_path)
        target = r if r is not None else str(read_path).strip().strip('"').strip("'").replace("\\", "/")
        if core.match_any(target, policy["secrets"]):
            return "deny", f"{r or read_path} 是密钥类文件，禁止读取。"

    if command:
        for rule in policy["command_rules"]:
            if re.search(rule["pattern"], command):
                return "deny", f"[{rule['id']}] {rule['message']}"
    return "allow", ""
