#!/usr/bin/env python3
"""Claude Code、Antigravity 与 pi 共用的生命周期钩子入口（只读，不写状态文件）。

  python harness/hooks/hook.py --cli claude|agy|pi --event pre_tool|session_start|stop

三个宿主的输入输出格式不同，这里只做格式适配；规则在 harness/bin/lib/guard.py 与 handoff.py。
"""
from __future__ import annotations

import argparse
import json
import math
import re
import sys
import time
import traceback
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "bin"))

from lib import core, guard, handoff  # noqa: E402

# 宿主 -> (读取类工具, 命令类工具)。按宿主分开，避免一个宿主新增工具名时静默改变另一个宿主的判定。
# pi 的 ls / find 也按读取路径检查（比 Claude 的 LS / Glob 更严）：它们直接接受 path 参数指向目录或文件。
HOST_TOOLS = {
    "claude": (frozenset({"Read", "Grep"}), frozenset({"Bash", "PowerShell"})),
    "agy": (frozenset({"read_file", "view_file", "grep_search"}), frozenset({"run_command"})),
    "pi": (frozenset({"read", "ls", "find", "grep"}), frozenset({"bash", "powershell"})),
}
# 放行时的返回值形状：Claude 侧靠“无输出”放行；pi 在 on_stop 里自带返回值，不进这张表
_ALLOW = {"claude": None, "agy": {"decision": "allow"}}


def tool_call(cli: str, p: dict) -> tuple[str | None, list[str], list[str]]:
    """返回 (命令, 待检查的读取路径列表, 待检查的搜索 glob 模式列表)。"""
    read_tools, cmd_tools = HOST_TOOLS.get(cli, (frozenset(), frozenset()))
    if cli == "claude":
        name, args = p.get("tool_name", ""), p.get("tool_input") or {}
    elif cli == "pi":
        # pi 扩展的事件载荷：{type: "tool_call", toolName, toolCallId, input}
        name, args = p.get("toolName", ""), p.get("input") or {}
    else:
        tc = p.get("toolCall") or {}
        name, args = tc.get("name", ""), tc.get("args") or {}
    # 载荷来自外部 JSON，字段类型不可信：非 dict 一律当空参数，别让 AttributeError 变成崩溃堆栈
    if not isinstance(name, str):
        name = ""
    if not isinstance(args, dict):
        args = {}
    command = (args.get("command") or args.get("CommandLine")) if name in cmd_tools else None
    if name not in read_tools:
        return command, [], []
    raw_path = (args.get("file_path") or args.get("path") or args.get("AbsolutePath") or args.get("TargetFile")
                or args.get("Path") or args.get("SearchPath"))
    paths = [raw_path] if raw_path else []
    globs: list[str] = []
    if name in ("Grep", "grep") and isinstance(args.get("glob"), str) and args["glob"].strip():
        g = args["glob"].strip()
        if not g.startswith("!"):
            globs.append(g)
    if name == "grep_search" and isinstance(args.get("Includes"), list):
        globs += [x.strip() for x in args["Includes"] if isinstance(x, str) and x.strip() and not x.strip().startswith("!")]
    return command, paths, globs


def bind_session_root(cli: str, p: dict) -> None:
    """按载荷把 core.ROOT 切到会话所在工作区（同仓库的 worktree），解析失败时保持脚本所在检出。

    策略文件仍取自运行中的钩子代码所在检出，保证代码与策略版本一致。
    """
    if cli == "claude":
        # 优先取会话日志首条记录的 cwd（会话起始工作区）：Bash 的 cd 会让载荷 cwd 漂移到别的 worktree
        cands = (_transcript_session_cwd(p.get("transcript_path")), p.get("cwd"))
    elif cli == "pi":
        # pi 扩展显式传入会话工作区（扩展本身跑在进程 cwd 之外时也能定位）
        cands = (p.get("cwd"),)
    else:
        # Antigravity 只给工作区列表；仅单一工作区时能确定会话所在检出
        ws = p.get("workspacePaths")
        cands = (ws[0],) if isinstance(ws, list) and len(ws) == 1 and isinstance(ws[0], str) else ()
    for cand in cands:
        root = core.session_root(cand)
        if root is not None:
            core.ROOT = root
            return


def _transcript_session_cwd(transcript_path: str | None) -> str | None:
    """读取 Claude 会话日志中第一条带 cwd 字段的记录（逐行读取，命中即停）。"""
    if not transcript_path:
        return None
    try:
        with open(transcript_path, encoding="utf-8", errors="replace") as fh:
            for line in fh:
                try:
                    obj = json.loads(line)
                except ValueError:
                    continue
                cwd = obj.get("cwd") if isinstance(obj, dict) else None
                if isinstance(cwd, str) and cwd.strip():
                    return cwd
    except OSError:
        return None
    return None


def claude_turn_started_at(transcript_path: str | None) -> float | None:
    """返回 Claude 会话日志中本轮用户消息的时间戳（epoch 秒）；日志缺失或时间无法解析时返回 None。"""
    entries, _ = _read_jsonl(transcript_path)
    start = _claude_turn_start_index(entries)
    if start == -1:
        return None
    # 本轮内发生过上下文压缩时不信任时间边界，回退严格判定
    for entry in entries[start + 1:]:
        if entry.get("isCompactSummary") or (entry.get("type") == "system" and entry.get("subtype") == "compact_boundary"):
            return None
    return _parse_utc(entries[start].get("timestamp"))


# 本轮起点晚于当前时间超过该秒数即视为不可信（时钟回拨、时区错判），回退严格判定
_FUTURE_TOLERANCE_SECONDS = 60


def _parse_utc(raw: object) -> float | None:
    """解析带时区的 ISO 时间；无时区（无法确定是否为 UTC）或明显在未来时返回 None，避免算偏后失效放行。"""
    if not isinstance(raw, str) or not raw.strip():
        return None
    try:
        ts = datetime.fromisoformat(raw.strip().replace("Z", "+00:00"))
    except ValueError:
        return None
    if ts.tzinfo is None:
        return None
    epoch = ts.timestamp()
    if epoch > time.time() + _FUTURE_TOLERANCE_SECONDS:
        return None
    return epoch


def agy_turn_started_at(transcript_path: str | None) -> float | None:
    """返回 Antigravity 日志中最后一条 USER_INPUT 的 created_at（epoch 秒）；无法解析时返回 None。

    实测本机 210 条 USER_INPUT 的 source 均为 USER_EXPLICIT（真人输入），自动通知走 SYSTEM_MESSAGE。
    """
    steps, _ = _read_jsonl(transcript_path)
    last = None
    for step in steps:
        if step.get("type") == "USER_INPUT":
            last = step
    return _parse_utc(last.get("created_at")) if last is not None else None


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
            # pi 的 tool_call 回调：{block: true, reason} 会被转成错误工具结果并阻止执行
            return {"block": True, "reason": reason}
        return {"decision": "deny", "reason": reason}
    if cli == "claude":
        return None
    return {} if cli == "pi" else {"decision": "allow"}


_AGY_RUNTIME_KEYS = (
    "conversationId",
    "transcriptPath",
    "hookEventName",
    "workspacePaths",
    "artifactDirectoryPath",
    "lastUserInput",
)


def _agy_transcript_has_user_input(transcript_path: str | None) -> bool:
    """只读检查 Antigravity 日志是否已记录 USER_INPUT（忽略局部损坏行，仅检查合法记录）。"""
    steps, _ = _read_jsonl(transcript_path)
    return any(step.get("type") == "USER_INPUT" for step in steps)


def _is_subagent_session_start(cli: str, p: dict) -> bool:
    """识别子代理会话启动，避免向 explorer/reviewer 等子代理注入作者交接上下文。"""
    if cli == "claude":
        agent_type = p.get("agent_type")
        return isinstance(agent_type, str) and bool(agent_type.strip())
    if p.get("isSubagent") is True or p.get("subagent") is True:
        return True
    # parentSessionId 是 pi 扩展 SUBAGENT_KEYS 里透传的字段，两侧必须同源，否则标识到了 hook 也不认
    for key in ("agentType", "parentConversationId", "parentSessionId"):
        val = p.get(key)
        if isinstance(val, str) and val.strip():
            return True
    # Antigravity 主会话先记录 step 0 USER_INPUT 再触发 SessionStart；子代理以 step 0 直接触发 SessionStart 且全程无 USER_INPUT。
    # 对真实运行时载荷（含元数据键），仅在存在非空 lastUserInput 或 transcript 含 USER_INPUT 时视为主会话。
    if any(k in p for k in _AGY_RUNTIME_KEYS):
        last_input = p.get("lastUserInput")
        if isinstance(last_input, str) and last_input.strip():
            return False
        return not _agy_transcript_has_user_input(p.get("transcriptPath"))
    return False


def on_session_start(cli: str, p: dict, policy: dict) -> dict | None:
    if _is_subagent_session_start(cli, p):
        return None if cli == "claude" else {}
    compact = cli == "claude" and p.get("source") == "compact"
    brief = handoff.build_brief(policy, compact=compact)
    if cli == "claude":
        return {"hookSpecificOutput": {"hookEventName": "SessionStart", "additionalContext": brief}}
    if cli == "pi":
        # pi 扩展把它在首个 before_agent_start 以 custom message 注入一次
        return {"brief": brief}
    return {"injectSteps": [{"systemMessage": {"systemMessage": brief}}]}


_SYS_MSG_OPEN = re.compile(r"(?:^|\n)<SYSTEM_MESSAGE>[ \t]*\r?\n")

# 纯只读工具白名单：严格排除写文件、命令执行、子代理与未知工具（fail-closed）
AGY_READONLY_TOOLS = frozenset({
    "read_file", "view_file", "view_file_outline", "view_code_item",
    "grep_search", "find_by_name", "list_dir",
    "search_web", "read_url_content",
    "update_focus", "update_steps", "ask_question",
    "list_plugin_accounts", "search_marketplace",
})
CLAUDE_READONLY_TOOLS = frozenset({
    "Read", "Grep", "Glob", "WebSearch", "WebFetch", "LS",
})
CLAUDE_CMD_TOOLS = frozenset({"Bash", "PowerShell"})
CLAUDE_NON_TOOL_BLOCKS = frozenset({"text", "thinking", "redacted_thinking"})

# 极窄保守的只读 git 命令白名单：拒绝任何 shell 组合符、重定向、反斜杠、变量替换、全局选项与写盘参数
_SHELL_META_CHARS = frozenset(";&|><`$(){}\\\n\r\0")
_READONLY_GIT_SUBCOMMANDS = frozenset({
    "status", "ls-files", "ls-tree", "log", "diff", "show",
    "rev-parse", "merge-base", "rev-list",
})
_READONLY_GIT_BRANCH_FLAGS = frozenset({
    "--show-current", "-a", "--all", "-r", "--remotes",
    "-v", "-vv", "--verbose", "--list", "--no-color", "--color",
})
_GIT_DANGEROUS_OPT_PREFIXES = ("--out", "--ext-d", "--textc", "--exec", "--config-env")


def _unwrap_agy_arg_str(val: object) -> str | None:
    """Antigravity transcript 的工具参数字符串通常多包一层 JSON 引号，仅解包一层以还原命令文本。"""
    if not isinstance(val, str):
        return None
    s = val.strip(" ")
    if len(s) >= 2 and s[0] == '"' and s[-1] == '"':
        try:
            decoded = json.loads(s)
        except ValueError:
            decoded = None
        if isinstance(decoded, str):
            s = decoded
    return s if s.strip() else None


def _split_strict_args(s: str) -> list[str] | None:
    """跨 POSIX/PowerShell 语义一致的严格词法切分：禁止裸逗号、引号与裸字混拼、嵌套引号及未闭合引号。"""
    tokens: list[str] = []
    i, n = 0, len(s)
    while i < n:
        while i < n and s[i] == " ":
            i += 1
        if i >= n:
            break
        ch = s[i]
        if ch in ("'", '"'):
            quote = ch
            i += 1
            start = i
            while i < n and s[i] != quote:
                # 禁止嵌套另一种引号，避免 Windows PowerShell 5.1 向原生命令传参时二次断词
                if s[i] in ("'", '"'):
                    return None
                i += 1
            if i >= n:
                return None
            tok = s[start:i]
            i += 1
            # 闭合引号后必须是串尾或空格，阻止 '-s'--output=... 或 '--stat','--output=...'
            if i < n and s[i] != " ":
                return None
            tokens.append(tok)
        else:
            start = i
            while i < n and s[i] != " ":
                # 裸字中禁止引号与逗号，阻止 --grep='a --ext-diff b' 与 PowerShell 数组逗号拆词
                if s[i] in ("'", '"', ","):
                    return None
                i += 1
            tokens.append(s[start:i])
    return tokens


def _is_readonly_command(command: str) -> bool:
    """极窄判定单条无副作用只读 git 查询命令；任何不确定写法一律 fail-closed。"""
    if not isinstance(command, str):
        return False
    # 先对原始字符串拒掉所有元字符、控制字符与非 ASCII 空格空白（防 strip() 静默剥离或 PowerShell Unicode 断词）
    if any(
        ch in _SHELL_META_CHARS or ord(ch) < 0x20 or ord(ch) == 0x7F or (ch.isspace() and ch != " ")
        for ch in command
    ):
        return False
    s = command.strip(" ")
    if not s:
        return False
    tokens = _split_strict_args(s)
    if not tokens or len(tokens) < 2 or tokens[0] != "git":
        return False
    # 禁止 PowerShell splatting（@args）与停解析符（--%）
    if any(tok.startswith("@") or tok.startswith("--%") for tok in tokens[1:]):
        return False
    sub = tokens[1]
    args = tokens[2:]
    if sub == "branch":
        return all(tok in _READONLY_GIT_BRANCH_FLAGS for tok in args)
    if sub not in _READONLY_GIT_SUBCOMMANDS:
        return False
    for tok in args:
        low = tok.lower()
        if any(low.startswith(prefix) for prefix in _GIT_DANGEROUS_OPT_PREFIXES):
            return False
    return True


def _is_agy_readonly_tool_call(tc: dict) -> bool:
    name = tc["name"]
    if name in AGY_READONLY_TOOLS:
        return True
    if name == "run_command":
        args = tc.get("args")
        if not isinstance(args, dict):
            return False
        cmd = _unwrap_agy_arg_str(args.get("CommandLine"))
        return cmd is not None and _is_readonly_command(cmd)
    return False


def _is_claude_readonly_tool_call(block: dict) -> bool:
    name = block["name"]
    if name in CLAUDE_READONLY_TOOLS:
        return True
    if name in CLAUDE_CMD_TOOLS:
        inp = block.get("input")
        if not isinstance(inp, dict):
            return False
        cmd = inp.get("command")
        return isinstance(cmd, str) and _is_readonly_command(cmd)
    return False


def _read_jsonl(transcript_path: str | None) -> tuple[list[dict], bool]:
    """返回 (合法 dict 记录列表, 是否遇到损坏或非 dict 行)。"""
    if not transcript_path:
        return [], False
    tp = Path(transcript_path)
    if not tp.is_file():
        return [], False
    steps: list[dict] = []
    had_corrupt = False
    try:
        for line in tp.read_text(encoding="utf-8", errors="replace").splitlines():
            line = line.strip()
            if not line:
                continue
            try:
                obj = json.loads(line)
            except ValueError:
                had_corrupt = True
                continue
            if isinstance(obj, dict):
                steps.append(obj)
            else:
                had_corrupt = True
    except OSError:
        return [], True
    return steps, had_corrupt


def _is_stop_block_message(content: str) -> bool:
    """仅匹配真正的 Stop 拦截系统消息，排除子代理/后台任务的 [Message] 载荷。"""
    m = _SYS_MSG_OPEN.search(content)
    body = (content[m.end():] if m else content).lstrip()
    return body.startswith("Stop hook blocked termination:") or body.startswith("[hx-handoff]")


def _agy_transcript_allows_stop(transcript_path: str | None) -> bool:
    """只读检查 Antigravity 会话日志：子代理、本轮已拦截、纯文字零工具回复或仅调只读工具/命令时放行。"""
    steps, had_corrupt = _read_jsonl(transcript_path)
    if not steps:
        return False
    last_user = -1
    for i, step in enumerate(steps):
        if step.get("type") == "USER_INPUT":
            last_user = i
    # 存在会话步骤但从未出现 USER_INPUT：属于子代理会话，豁免 Stop 拦截
    if last_user == -1:
        return True
    turn_calls: list[dict] = []
    saw_text_reply = False
    malformed_tools = had_corrupt
    for step in steps[last_user + 1:]:
        if step.get("type") == "SYSTEM_MESSAGE" and _is_stop_block_message(str(step.get("content") or "")):
            return True
        if step.get("type") == "PLANNER_RESPONSE":
            content = step.get("content")
            if isinstance(content, str) and content.strip():
                saw_text_reply = True
            if step.get("tool_calls") is not None:
                raw_calls = step["tool_calls"]
                if not isinstance(raw_calls, list):
                    malformed_tools = True
                    continue
                for tc in raw_calls:
                    if not isinstance(tc, dict) or not isinstance(tc.get("name"), str) or not tc["name"].strip():
                        malformed_tools = True
                        continue
                    turn_calls.append(tc)
    if malformed_tools:
        return False
    if not turn_calls:
        return saw_text_reply
    return all(_is_agy_readonly_tool_call(tc) for tc in turn_calls)


def _is_claude_user_turn(entry: dict) -> bool:
    if entry.get("type") != "user":
        return False
    msg = entry.get("message")
    if not isinstance(msg, dict):
        return False
    content = msg.get("content")
    if isinstance(content, str):
        return bool(content.strip())
    if isinstance(content, list):
        # tool_result 回传记录同样标记为 type=user，排除以免误截断当前回合
        return any(isinstance(b, dict) and b.get("type") != "tool_result" for b in content)
    return False


# 以这些前缀开头的 user 记录由 CLI 或桌面端自动注入（后台任务通知、CI 事件、本地命令输出、中断标记、Stop 反馈），
# 不是真人新消息。用户敲的 /命令记为 <command-name>… 开头，属于真人回合，不得列入；样例表见 tests/fixtures/claude_user_records.jsonl
_AUTOMATED_PREFIXES = (
    "<task-notification>", "<ci-monitor-event>", "<side-sessions-event>", "<local-command-",
    "[Request interrupted", "Stop hook feedback:", "Another Claude session sent a message",
)
_SYSTEM_REMINDER = re.compile(r"<system-reminder>.*?</system-reminder>", re.DOTALL)


def _is_human_text(text: str) -> bool:
    body = _SYSTEM_REMINDER.sub("", text).strip()
    return bool(body) and not body.startswith(_AUTOMATED_PREFIXES)


def _is_claude_human_turn(entry: dict) -> bool:
    """真人发起的新回合：排除 tool_result、isMeta、压缩摘要与自动注入的通知类记录。"""
    if not _is_claude_user_turn(entry) or entry.get("isMeta") or entry.get("isCompactSummary"):
        return False
    content = entry["message"]["content"]
    if isinstance(content, str):
        return _is_human_text(content)
    for block in content:
        if not isinstance(block, dict) or block.get("type") == "tool_result":
            continue
        if block.get("type") != "text":
            return True  # 图片等非文本附件只会来自真人输入
        if isinstance(block.get("text"), str) and _is_human_text(block["text"]):
            return True
    return False


def _claude_turn_start_index(entries: list[dict]) -> int:
    """本轮起点：最后一条真人消息的下标；找不到返回 -1。"""
    start = -1
    for i, entry in enumerate(entries):
        if _is_claude_human_turn(entry):
            start = i
    return start


def _claude_transcript_allows_stop(transcript_path: str | None) -> bool:
    """只读检查 Claude Code 会话日志：本轮日志完好、纯文字零工具回复或仅调只读工具/命令时放行。"""
    entries, had_corrupt = _read_jsonl(transcript_path)
    if not entries or had_corrupt:
        return False
    last_user = _claude_turn_start_index(entries)
    if last_user == -1:
        return False
    turn_calls: list[dict] = []
    saw_text_reply = False
    for entry in entries[last_user + 1:]:
        if entry.get("type") != "assistant":
            continue
        msg = entry.get("message")
        if not isinstance(msg, dict):
            return False
        content = msg.get("content")
        if isinstance(content, str):
            if content.strip():
                saw_text_reply = True
            continue
        if not isinstance(content, list):
            return False
        for block in content:
            if not isinstance(block, dict):
                return False
            btype = block.get("type")
            if btype in CLAUDE_NON_TOOL_BLOCKS:
                if btype == "text" and isinstance(block.get("text"), str) and block["text"].strip():
                    saw_text_reply = True
                continue
            if btype == "tool_use" and isinstance(block.get("name"), str) and block["name"].strip():
                turn_calls.append(block)
                continue
            # 遇到 server_tool_use / mcp_tool_use 等未知块或缺失工具名，一律 fail-closed
            return False
    if not turn_calls:
        return saw_text_reply
    return all(_is_claude_readonly_tool_call(block) for block in turn_calls)


def on_stop(cli: str, p: dict, policy: dict) -> dict | None:
    if cli == "pi":
        # 子代理会话不该被要求写作者分支的交接文件：扩展已把标识透传进 stop 载荷
        if _is_subagent_session_start(cli, p):
            return {}
        # pi 没有能拦截回合结束的事件：退化为提醒，由扩展在下一轮 before_agent_start 注入一次
        raw_since = p.get("turnStartedAt")
        # bool 是 int 子类；NaN / Infinity 会让 _changed_since 的阈值比较恒为 False 而永久放行
        since = (float(raw_since) if isinstance(raw_since, (int, float)) and not isinstance(raw_since, bool)
                 and math.isfinite(raw_since) else None)
        ok, reason = handoff.stop_check(policy, since=since)
        return {} if ok else {"reminder": reason}
    allow = _ALLOW.get(cli)
    # 用 CLI 原生续行标记与只读会话日志防死循环、豁免子代理与纯只读轮次，不写任何状态文件
    if cli == "claude":
        if p.get("stop_hook_active") or _claude_transcript_allows_stop(p.get("transcript_path")):
            return allow
    if cli == "agy":
        if p.get("continuationActive") or p.get("fullyIdle") is False:
            return allow
        if p.get("terminationReason") not in (None, "", "NO_TOOL_CALL"):
            return allow
        if _agy_transcript_allows_stop(p.get("transcriptPath")):
            return allow
    # 两侧都从会话日志取本轮真人消息时间；本轮开始后仓库无任何变化时 stop_check 直接放行
    if cli == "claude":
        since = claude_turn_started_at(p.get("transcript_path"))
    else:
        since = agy_turn_started_at(p.get("transcriptPath"))
    ok, reason = handoff.stop_check(policy, since=since)
    if ok:
        return allow
    if cli == "claude":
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
        payload = json.loads(raw) if raw.strip() else {}
    except ValueError:
        payload = {}
    try:
        bind_session_root(args.cli, payload)
        out = HANDLERS[args.event](args.cli, payload, core.load_policy())
    except Exception:  # 钩子崩溃不能卡死代理；Claude 侧放行，agy 侧按事件降级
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
