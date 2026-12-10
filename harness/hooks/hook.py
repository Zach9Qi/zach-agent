#!/usr/bin/env python3
"""Claude Code、Antigravity 与 pi CLI 共用的生命周期钩子入口（只读，不写状态文件）。

  python harness/hooks/hook.py --cli claude|agy|pi --event pre_tool|session_start|stop

三个宿主的输入输出格式不同，这里只做格式适配；规则在 harness/bin/lib/guard.py 与 handoff.py。
"""
from __future__ import annotations

import argparse
import json
import re
import sys
import traceback
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "bin"))

from lib import core, guard, handoff  # noqa: E402

# 宿主 -> (读取类工具, 命令类工具)；按宿主隔离，避免一个宿主新增工具名影响另一个宿主
HOST_TOOLS = {
    "claude": (frozenset({"Read", "Grep", "Glob"}), frozenset({"Bash", "PowerShell"})),
    "agy": (frozenset({"read_file", "view_file", "grep_search", "find_by_name", "list_dir"}), frozenset({"run_command"})),
    "pi": (frozenset({"read", "grep", "find", "ls"}), frozenset({"bash", "powershell"})),
}
# Antigravity 运行时载荷的元数据键：出现任一个就说明是真实事件，而不是最小冒烟载荷
_AGY_RUNTIME_KEYS = ("conversationId", "transcriptPath", "hookEventName", "workspacePaths",
                     "artifactDirectoryPath", "lastUserInput")
_SYS_MSG_OPEN = re.compile(r"(?:^|\n)<SYSTEM_MESSAGE>[ \t]*\r?\n")


def tool_call(cli: str, p: dict) -> tuple[str | None, list[str], list[str]]:
    """返回 (命令, 待检查的读取路径列表, 待检查的搜索 glob 模式列表)。"""
    read_tools, cmd_tools = HOST_TOOLS.get(cli, (frozenset(), frozenset()))
    if cli == "claude":
        name, args = p.get("tool_name", ""), p.get("tool_input") or {}
    elif cli == "pi":
        name, args = p.get("toolName", ""), p.get("input") or {}
    else:
        tc = p.get("toolCall") or {}
        name, args = tc.get("name", ""), tc.get("args") or {}
    if not isinstance(name, str):
        name = ""
    if not isinstance(args, dict):
        args = {}
    command = (next((v for k in ("command", "CommandLine") if isinstance(v := args.get(k), str) and v), None)
               if name in cmd_tools else None)
    if name not in read_tools:
        return command, [], []
    raw_path = next(
        (
            v
            for k in ("file_path", "path", "AbsolutePath", "TargetFile", "Path", "SearchPath", "SearchDirectory", "DirectoryPath")
            if isinstance(v := args.get(k), str) and v
        ),
        None,
    )
    paths = [raw_path] if raw_path else []
    globs: list[str] = []
    if name in ("Grep", "grep") and isinstance(args.get("glob"), str) and args["glob"].strip():
        g = args["glob"].strip()
        if not g.startswith("!"):
            globs.append(g)
    if name in ("find", "Glob") and isinstance(args.get("pattern"), str) and args["pattern"].strip():
        pat = args["pattern"].strip()
        if not pat.startswith("!"):
            globs.append(pat)
    if name == "find_by_name" and isinstance(args.get("Pattern"), str) and args["Pattern"].strip():
        pat = args["Pattern"].strip()
        if not pat.startswith("!"):
            globs.append(pat)
    if name == "find_by_name" and isinstance(args.get("Extensions"), list):
        globs += [
            f"*.{ext.strip().lstrip('.')}"
            for ext in args["Extensions"]
            if isinstance(ext, str) and ext.strip().lstrip(".")
        ]
    if name == "grep_search" and isinstance(args.get("Includes"), list):
        globs += [x.strip() for x in args["Includes"] if isinstance(x, str) and x.strip() and not x.strip().startswith("!")]
    return command, paths, globs


def bind_session_root(cli: str, p: dict) -> None:
    """把 core.ROOT 切到载荷所在工作区（同仓库的 worktree）；解析不了就保持脚本所在检出。"""
    if cli in ("claude", "pi"):
        cand = p.get("cwd")
    else:
        ws = p.get("workspacePaths")  # 只有单一工作区时才能确定会话所在检出
        cand = ws[0] if isinstance(ws, list) and len(ws) == 1 and isinstance(ws[0], str) else None
    root = core.session_root(cand)
    if root is not None:
        core.ROOT = root


def decide(cli: str, p: dict, policy: dict) -> dict | None:
    command, read_paths, read_globs = tool_call(cli, p)
    decision, reason = guard.evaluate(command=command, policy=policy)
    for path in read_paths:
        if decision == "deny":
            break
        decision, reason = guard.evaluate(read_path=path, policy=policy)
    for glob_pat in read_globs:
        if decision == "deny":
            break
        decision, reason = guard.evaluate(read_glob=glob_pat, policy=policy)
    if decision == "deny":
        if cli == "claude":
            return {"hookSpecificOutput": {"hookEventName": "PreToolUse",
                                           "permissionDecision": "deny", "permissionDecisionReason": reason}}
        if cli == "pi":
            return {"block": True, "reason": reason}
        return {"decision": "deny", "reason": reason}
    if cli == "claude":
        return None
    return {} if cli == "pi" else {"decision": "allow"}


def _agy_steps(transcript_path: object) -> list[dict]:
    """读取 Antigravity 会话日志的合法记录，损坏行跳过。"""
    if not isinstance(transcript_path, str) or not Path(transcript_path).is_file():
        return []
    steps = []
    for line in Path(transcript_path).read_text(encoding="utf-8", errors="replace").splitlines():
        try:
            obj = json.loads(line)
        except ValueError:
            continue
        if isinstance(obj, dict):
            steps.append(obj)
    return steps


def is_subagent(cli: str, p: dict) -> bool:
    """子代理不注入作者简报、不被 Stop 拦。Antigravity 子代理的日志里没有 USER_INPUT（真人输入）。"""
    if cli == "claude":
        return bool(str(p.get("agent_type") or "").strip())
    if p.get("isSubagent") is True or p.get("subagent") is True:
        return True
    if any(str(p.get(k) or "").strip() for k in ("agentType", "parentConversationId", "parentSessionId")):
        return True
    if cli == "pi":
        return False
    if not any(k in p for k in _AGY_RUNTIME_KEYS):
        return False
    if str(p.get("lastUserInput") or "").strip():
        return False
    return not any(s.get("type") == "USER_INPUT" for s in _agy_steps(p.get("transcriptPath")))


def _is_stop_block_message(content: object) -> bool:
    """只认正文以拦截原因开头的系统消息；子代理 `[Message] ...` 回执里引用到同样文字不算。"""
    body = str(content or "")
    m = _SYS_MSG_OPEN.search(body)
    body = (body[m.end():] if m else body).lstrip()
    return body.startswith(("[hx-handoff]", "Stop hook blocked termination:"))


def _agy_blocked_this_turn(transcript_path: object) -> bool:
    """本轮（最后一条 USER_INPUT 之后）已经拦过一次就不再拦，防止续跑死循环。"""
    steps = _agy_steps(transcript_path)
    last = max((i for i, s in enumerate(steps) if s.get("type") == "USER_INPUT"), default=-1)
    return any(s.get("type") == "SYSTEM_MESSAGE" and _is_stop_block_message(s.get("content")) for s in steps[last + 1:])


def on_session_start(cli: str, p: dict, policy: dict) -> dict | None:
    if is_subagent(cli, p):
        return None if cli == "claude" else {}
    brief = handoff.build_brief(policy)
    if cli == "claude":
        return {"hookSpecificOutput": {"hookEventName": "SessionStart", "additionalContext": brief}}
    if cli == "pi":
        return {"brief": brief}
    return {"injectSteps": [{"systemMessage": {"systemMessage": brief}}]}


def on_stop(cli: str, p: dict, policy: dict) -> dict | None:
    allow = None if cli == "claude" else ({} if cli == "pi" else {"decision": "allow"})
    if cli == "claude" and p.get("stop_hook_active"):
        return allow
    if cli == "pi" and (p.get("continuationActive") or p.get("stopReason") in ("aborted", "error")):
        return allow
    if cli == "agy":
        if p.get("continuationActive") or p.get("fullyIdle") is False:
            return allow
        if p.get("terminationReason") not in (None, "", "NO_TOOL_CALL") or _agy_blocked_this_turn(p.get("transcriptPath")):
            return allow
    if is_subagent(cli, p):
        return allow
    ok, reason = handoff.stop_check(policy)
    if ok:
        return allow
    if cli in ("claude", "pi"):
        return {"decision": "block", "reason": reason}
    return {"decision": "continue", "reason": reason}


HANDLERS = {"pre_tool": decide, "session_start": on_session_start, "stop": on_stop}


def main() -> int:
    core.setup_stdio()
    ap = argparse.ArgumentParser()
    ap.add_argument("--cli", choices=["claude", "agy", "pi"], required=True)
    ap.add_argument("--event", choices=list(HANDLERS), default="pre_tool")
    args = ap.parse_args()
    raw = sys.stdin.read()
    try:
        parsed = json.loads(raw) if raw.strip() else {}
        payload = parsed if isinstance(parsed, dict) else {}
    except ValueError:
        payload = {}
    try:
        bind_session_root(args.cli, payload)
        out = HANDLERS[args.event](args.cli, payload, core.load_policy())
    except Exception:  # 钩子崩溃不能卡死代理；Claude 与 pi 放行，agy 按事件降级
        sys.stderr.write("harness 钩子异常：\n" + traceback.format_exc())
        if args.cli == "agy":
            out = ({"decision": "ask", "reason": "harness 钩子异常，需要人工确认"} if args.event == "pre_tool"
                   else {"decision": "allow"} if args.event == "stop" else {})
        elif args.cli == "pi":
            out = {}
        else:
            out = None
    if out is not None:
        sys.stdout.write(json.dumps(out, ensure_ascii=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
