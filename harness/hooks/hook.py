#!/usr/bin/env python3
"""Claude Code 与 Antigravity 共用的生命周期钩子入口。

  python harness/hooks/hook.py --cli claude|agy --event session_start|pre_tool|post_tool|stop

两个 CLI 的输入输出格式不同，这里只做格式适配，规则全部在 harness/bin/lib/ 里。
"""
from __future__ import annotations

import argparse
import json
import sys
import traceback
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "bin"))

from lib import checks, core, guard, tasks  # noqa: E402

WRITE_TOOLS = {"Edit", "Write", "MultiEdit", "NotebookEdit",
               "write_to_file", "replace_file_content", "multi_replace_file_content",
               "write_file", "edit_file"}
READ_TOOLS = {"Read", "read_file"}
CMD_TOOLS = {"Bash", "PowerShell", "run_command"}
BLOCKS = core.STATE / ".stop-blocks.json"


def tool_call(cli: str, p: dict) -> tuple[str, str | None, str | None, str | None]:
    if cli == "claude":
        name, args = p.get("tool_name", ""), p.get("tool_input") or {}
    else:
        tc = p.get("toolCall") or {}
        name, args = tc.get("name", ""), tc.get("args") or {}
    command = (args.get("command") or args.get("CommandLine")) if name in CMD_TOOLS else None
    raw_path = args.get("file_path") or args.get("notebook_path") or args.get("TargetFile") or args.get("Path")
    path = raw_path if name in WRITE_TOOLS else None
    read_path = raw_path if name in READ_TOOLS else None
    return name, command, path, read_path


def emit(obj) -> None:
    if obj is not None:
        sys.stdout.write(json.dumps(obj, ensure_ascii=True))


def on_pre_tool(cli: str, p: dict, policy: dict):
    _, command, path, read_path = tool_call(cli, p)
    decision, reason = guard.evaluate(command=command, path=path, read_path=read_path, policy=policy)
    if decision == "deny":
        core.log_event("deny", cli=cli, reason=reason[:120], command=(command or "")[:120], path=path or read_path)
        if cli == "claude":
            return {"hookSpecificOutput": {"hookEventName": "PreToolUse",
                                           "permissionDecision": "deny", "permissionDecisionReason": reason}}
        return {"decision": "deny", "reason": reason}
    return None if cli == "claude" else {"decision": policy.get("agy_pass_decision", "allow")}


def on_post_tool(cli: str, p: dict, policy: dict):
    _, _, path, _ = tool_call(cli, p)
    if cli != "claude" or not path:
        return None if cli == "claude" else {}
    r = core.rel(path)
    if not r:
        return None
    ch = core.changes().get(r)
    if not ch:
        return None
    issues = checks.scan_lines(r, ch["added"], policy) + checks.test_issues(r, ch, policy)
    if issues:
        return {"decision": "block", "reason": "[harness 即时检查] 刚写入的内容有问题，请立即修正：\n- " + "\n- ".join(issues)}
    return None


def _blocked_before(session: str, fp: str) -> bool:
    data = core.read_json(BLOCKS, {}) or {}
    key = f"{session}:{fp}"
    if key in data:
        return True
    data[key] = core.now()
    core.write_json(BLOCKS, dict(list(data.items())[-50:]))
    return False


def on_stop(cli: str, p: dict, policy: dict):
    allow = None if cli == "claude" else {"decision": "allow"}
    if cli == "agy" and p.get("terminationReason") not in (None, "", "NO_TOOL_CALL"):
        return allow
    dirty = [x for x in core.dirty_paths() if core.is_governed(x, policy)]
    if not dirty:
        return allow
    fp = core.fingerprint()
    full_required = any(core.match_any(x, policy["full_verify"]) for x in dirty)
    session = str(p.get("session_id") or p.get("conversationId") or "")
    rc = core.read_receipt()
    ok, reason = guard.stop_decision(dirty=dirty, fingerprint=fp, receipt=rc, full_required=full_required,
                                     already_blocked=False)
    if ok:
        return allow
    if _blocked_before(session, fp):
        core.log_event("stop_without_receipt", cli=cli, session=session, dirty=len(dirty))
        return allow
    core.log_event("stop_blocked", cli=cli, session=session, dirty=len(dirty))
    return {"decision": "block", "reason": reason} if cli == "claude" else {"decision": "continue", "reason": reason}


def on_session_start(cli: str, p: dict, policy: dict):
    text = tasks.boot()
    if cli == "claude":
        return {"hookSpecificOutput": {"hookEventName": "SessionStart", "additionalContext": text}}
    return {"injectSteps": [{"systemMessage": {"systemMessage": text}}]}


HANDLERS = {"pre_tool": on_pre_tool, "post_tool": on_post_tool, "stop": on_stop, "session_start": on_session_start}


def main() -> int:
    core.setup_stdio()
    ap = argparse.ArgumentParser()
    ap.add_argument("--cli", choices=["claude", "agy"], required=True)
    ap.add_argument("--event", choices=list(HANDLERS), required=True)
    args = ap.parse_args()
    raw = sys.stdin.read()
    try:
        payload = json.loads(raw) if raw.strip() else {}
    except ValueError:
        payload = {}
    try:
        emit(HANDLERS[args.event](args.cli, payload, core.load_policy()))
    except Exception:  # 钩子崩溃不能卡死代理；记录下来，由人类排查
        sys.stderr.write("harness 钩子异常：\n" + traceback.format_exc())
        try:
            core.log_event("hook_error", cli=args.cli, event=args.event, error=traceback.format_exc()[-400:])
        except OSError:
            pass
        if args.cli == "agy":
            emit({"decision": "ask", "reason": "harness 钩子异常，需要人工确认"} if args.event == "pre_tool"
                 else {"decision": "allow"} if args.event == "stop" else {})
    return 0


if __name__ == "__main__":
    sys.exit(main())
