/**
 * harness 钩子适配（pi 宿主）。
 *
 * 规则不在这里复制：所有判定仍由 harness/hooks/hook.py 提供，本文件只做事件映射与输出翻译。
 *
 *   session_start      -> --event session_start  取交接简报，缓存到本轮开头注入
 *   before_agent_start -> --event stop           结算上一轮：交接过期就带一条提醒进来
 *   tool_call          -> --event pre_tool       {block: true} 直接阻断工具执行
 *
 * 已知局限：pi 没有能拦截回合结束的事件，所以交接只提醒不硬拦；阻断发生在下一次工具调用前。
 */
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { dirname, join, resolve } from "node:path";

type HookEvent = "pre_tool" | "session_start" | "stop";

type Payload = Record<string, unknown>;

interface HookResult {
  block?: boolean;
  reason?: string;
  brief?: string;
  reminder?: string;
}

interface ToolCallEvent extends Payload {
  toolName?: string;
  toolCallId?: string;
  input?: Payload;
}

interface PiApi {
  on(event: string, handler: (event: ToolCallEvent, ctx?: unknown) => unknown): () => void;
}

const HOOK_SCRIPT = join("harness", "hooks", "hook.py");
const HOOK_TIMEOUT_MS = 15000;

function findRepoRoot(start: string): string | null {
  let dir = resolve(start);
  for (;;) {
    if (existsSync(join(dir, HOOK_SCRIPT))) {
      return dir;
    }
    const parent = dirname(dir);
    if (parent === dir) {
      return null;
    }
    dir = parent;
  }
}

function runHook(root: string, event: HookEvent, payload: Payload): HookResult {
  const python = process.env.PYTHON ?? "python";
  const res = spawnSync(python, [join(root, HOOK_SCRIPT), "--cli", "pi", "--event", event], {
    cwd: root,
    input: JSON.stringify(payload),
    encoding: "utf-8",
    timeout: HOOK_TIMEOUT_MS,
    windowsHide: true,
  });
  // 钩子崩溃或输出不可解析时一律放行：守卫坏了不能锁死代理（与 hook.py 的 Claude 侧取舍一致）
  if (res.error || res.status !== 0 || typeof res.stdout !== "string" || !res.stdout.trim()) {
    return {};
  }
  try {
    const parsed: unknown = JSON.parse(res.stdout);
    return parsed !== null && typeof parsed === "object" ? (parsed as HookResult) : {};
  } catch {
    return {};
  }
}

export default function hxExtension(pi: PiApi): void {
  const root = findRepoRoot(process.cwd());
  if (root === null) {
    return;
  }

  let brief: string | null = null;
  let reminder: string | null = null;
  let turnStartedAt = Date.now() / 1000;
  let turnSettled = false;

  pi.on("session_start", () => {
    const out = runHook(root, "session_start", { cwd: root });
    brief = typeof out.brief === "string" && out.brief.trim() ? out.brief : null;
  });

  pi.on("before_agent_start", () => {
    // 先在上一轮的起点上结算交接到期，再开始计新一轮：这样检查的是上一轮的最终状态
    if (turnSettled) {
      const out = runHook(root, "stop", { cwd: root, turnStartedAt });
      reminder = typeof out.reminder === "string" && out.reminder.trim() ? out.reminder : null;
    }
    turnSettled = true;
    turnStartedAt = Date.now() / 1000;

    const text = [reminder, brief].filter((item): item is string => item !== null).join("\n\n");
    reminder = null;
    brief = null;
    if (text === "") {
      return undefined;
    }
    return {
      message: {
        role: "custom",
        customType: "hx-handoff",
        content: text,
        display: false,
        timestamp: Date.now(),
      },
    };
  });

  pi.on("tool_call", (event) => {
    if (typeof event.toolName !== "string") {
      return undefined;
    }
    const out = runHook(root, "pre_tool", {
      cwd: root,
      toolName: event.toolName,
      toolCallId: event.toolCallId ?? "",
      input: event.input ?? {},
    });
    if (out.block !== true) {
      return undefined;
    }
    return { block: true, reason: out.reason ?? "harness 守卫拦截了这次工具调用" };
  });
}
