#!/usr/bin/env python3
"""Claude Code 与 Antigravity 共用的生命周期钩子入口（只读，不写状态文件）。

  python harness/hooks/hook.py --cli claude|agy --event pre_tool|session_start|stop

两个 CLI 的输入输出格式不同，这里只做格式适配；规则在 harness/bin/lib/guard.py 与 handoff.py。
"""
from __future__ import annotations

import argparse
import json
import sys
import traceback
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "bin"))

from lib import core, guard, handoff  # noqa: E402

READ_TOOLS = {"Read", "read_file", "view_file", "grep_search"}
CMD_TOOLS = {"Bash", "PowerShell", "run_command"}


def tool_call(cli: str, p: dict) -> tuple[str | None, list[str]]:
    """返回 (命令, 待检查的读取路径列表)。"""
    if cli == "claude":
        name, args = p.get("tool_name", ""), p.get("tool_input") or {}
    else:
        tc = p.get("toolCall") or {}
        name, args = tc.get("name", ""), tc.get("args") or {}
    command = (args.get("command") or args.get("CommandLine")) if name in CMD_TOOLS else None
    if name not in READ_TOOLS:
        return command, []
    raw_path = (args.get("file_path") or args.get("AbsolutePath") or args.get("TargetFile")
                or args.get("Path") or args.get("SearchPath"))
    paths = [raw_path] if raw_path else []
    if name == "grep_search" and isinstance(args.get("Includes"), list):
        paths += [x for x in args["Includes"] if isinstance(x, str) and x and not x.startswith("!")]
    return command, paths


def decide(cli: str, p: dict, policy: dict) -> dict | None:
    command, read_paths = tool_call(cli, p)
    decision, reason = guard.evaluate(command=command, policy=policy)
    for path in read_paths:
        if decision == "deny":
            break
        decision, reason = guard.evaluate(read_path=path, policy=policy)
    if decision == "deny":
        if cli == "claude":
            return {"hookSpecificOutput": {"hookEventName": "PreToolUse",
                                           "permissionDecision": "deny", "permissionDecisionReason": reason}}
        return {"decision": "deny", "reason": reason}
    return None if cli == "claude" else {"decision": "allow"}


def on_session_start(cli: str, _p: dict, policy: dict) -> dict:
    brief = handoff.build_brief(policy)
    if cli == "claude":
        return {"hookSpecificOutput": {"hookEventName": "SessionStart", "additionalContext": brief}}
    return {"injectSteps": [{"systemMessage": {"systemMessage": brief}}]}


def on_stop(cli: str, p: dict, policy: dict) -> dict | None:
    allow = None if cli == "claude" else {"decision": "allow"}
    # 用 CLI 原生续行标记防死循环，不写任何状态文件
    if cli == "claude" and p.get("stop_hook_active"):
        return allow
    if cli == "agy":
        if p.get("continuationActive"):
            return allow
        if p.get("terminationReason") not in (None, "", "NO_TOOL_CALL"):
            return allow
    ok, reason = handoff.stop_check(policy)
    if ok:
        return allow
    if cli == "claude":
        return {"decision": "block", "reason": reason}
    return {"decision": "continue", "reason": reason}


HANDLERS = {"pre_tool": decide, "session_start": on_session_start, "stop": on_stop}


def main() -> int:
    core.setup_stdio()
    ap = argparse.ArgumentParser()
    ap.add_argument("--cli", choices=["claude", "agy"], required=True)
    ap.add_argument("--event", choices=list(HANDLERS), default="pre_tool")
    args = ap.parse_args()
    raw = sys.stdin.read()
    try:
        payload = json.loads(raw) if raw.strip() else {}
    except ValueError:
        payload = {}
    try:
        out = HANDLERS[args.event](args.cli, payload, core.load_policy())
    except Exception:  # 钩子崩溃不能卡死代理；Claude 侧放行，agy 侧按事件降级
        sys.stderr.write("harness 钩子异常：\n" + traceback.format_exc())
        if args.cli == "agy":
            out = ({"decision": "ask", "reason": "harness 钩子异常，需要人工确认"} if args.event == "pre_tool"
                   else {"decision": "allow"} if args.event == "stop" else {})
        else:
            out = None
    if out is not None:
        sys.stdout.write(json.dumps(out, ensure_ascii=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
