/**
 * 标准 pi CLI（@mariozechner/pi-coding-agent / earendil-works/pi）生命周期扩展。
 *
 * 规则只在 harness/ 维护，本文件只做事件映射、异步调用 harness/hooks/hook.py 与状态防死循环：
 *   session_start / session_switch -> --event session_start  拉取只读分支简报，缓存到下一次回合开头注入
 *   before_agent_start             ->                        消费简报或降级提醒，注入隐藏 custom message
 *   tool_call                      -> --event pre_tool       {block: true} 直接拦截高危命令与密钥读取
 *   agent_end                      -> --event stop           有未提交已跟踪改动时用 pi.sendMessage 触发一次续跑；
 *                                                            宿主无 sendMessage 时自动降级为下轮 before_agent_start 提醒
 *
 * 零第三方运行时依赖：工作区不安装 pi 包，下面使用与 ExtensionAPI 对齐的最小结构类型。
 */
import { spawn, type ChildProcessByStdio } from "node:child_process";
import { existsSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import type { Readable, Writable } from "node:stream";

export type HookEvent = "pre_tool" | "session_start" | "stop";
export type Payload = Record<string, unknown>;

export interface HookResult {
  block?: boolean;
  decision?: string;
  reason?: string;
  brief?: string;
}

export type HookRunner = (event: HookEvent, payload: Payload) => Promise<HookResult>;

export interface SpawnResult {
  error?: unknown;
  status?: number | null;
  stdout?: string | null;
  stderr?: string | null;
}

export type SpawnFn = (command: string, args: string[], input: string, cwd: string) => Promise<SpawnResult>;
export type PythonResolver = () => Promise<string | null>;
export type Warner = (message: string) => void;

export interface PiContext {
  cwd?: unknown;
  isIdle?: () => boolean;
  hasPendingMessages?: () => boolean;
}

export interface PiCustomMessage {
  customType: string;
  content: string;
  display: boolean;
}

export interface PiSendMessageOptions {
  triggerTurn?: boolean;
  deliverAs?: "steer" | "followUp" | "nextTurn";
}

export interface PiEvent extends Payload {
  toolName?: unknown;
  toolCallId?: unknown;
  input?: unknown;
  args?: unknown;
  source?: unknown;
  stopReason?: unknown;
  messages?: unknown;
}

export interface PiApi {
  on(event: string, handler: (event: PiEvent, ctx?: PiContext) => unknown): unknown;
  sendMessage?: (message: PiCustomMessage, options?: PiSendMessageOptions) => unknown;
}

const HOOK_SCRIPT = join("harness", "hooks", "hook.py");
const HOOK_TIMEOUT_MS = 15_000;
const PROBE_TIMEOUT_MS = 5_000;
const PYTHON_CANDIDATES = ["python", "python3"];

// 与 harness/hooks/hook.py 的 HOST_TOOLS["pi"] 对齐（由 index.test.ts 机械锁住）
export const CMD_TOOLS = new Set(["bash", "powershell"]);
export const PATH_TOOLS = new Set(["read", "grep", "find", "ls"]);

const SUBAGENT_EVENT_KEYS = ["isSubagent", "subagent", "agentType", "parentConversationId", "parentSessionId"] as const;
const ABNORMAL_STOP_REASONS = new Set(["aborted", "error"]);
const POSITIVE_INT = /^[1-9]\d*$/;

/** 同一条告警只打一次：守卫失效要看得见，但不能刷屏污染会话。 */
export function createWarner(write: (line: string) => void = (line) => process.stderr.write(line)): Warner {
  const seen = new Set<string>();
  return (message) => {
    if (seen.has(message)) {
      return;
    }
    seen.add(message);
    write(`[hx] ${message}\n`);
  };
}

export function findRepoRoot(start: string): string | null {
  if (!start || !start.trim()) {
    return null;
  }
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

export function runAsyncSpawn(
  command: string,
  args: string[],
  input: string,
  cwd: string,
  timeoutMs = HOOK_TIMEOUT_MS,
): Promise<SpawnResult> {
  return new Promise((resolvePromise) => {
    let settled = false;
    let stdout = "";
    let stderr = "";

    let child: ChildProcessByStdio<Writable, Readable, Readable>;
    try {
      child = spawn(command, args, {
        cwd,
        stdio: ["pipe", "pipe", "pipe"],
        windowsHide: true,
      });
    } catch (error) {
      resolvePromise({ error, status: null, stdout, stderr });
      return;
    }

    const finish = (result: SpawnResult): void => {
      if (settled) {
        return;
      }
      settled = true;
      clearTimeout(timer);
      resolvePromise(result);
    };

    const timer = setTimeout(() => {
      try {
        child.kill();
      } catch {
        // 进程已退出时忽略 kill 异常
      }
      child.stdin.destroy();
      child.stdout.destroy();
      child.stderr.destroy();
      finish({ error: new Error(`timeout after ${String(timeoutMs)}ms`), status: null, stdout, stderr });
    }, timeoutMs);

    child.stdout.setEncoding("utf-8");
    child.stdout.on("data", (chunk: string) => {
      stdout += chunk;
    });

    child.stderr.setEncoding("utf-8");
    child.stderr.on("data", (chunk: string) => {
      stderr += chunk;
    });

    child.on("error", (error) => {
      finish({ error, status: null, stdout, stderr });
    });

    child.on("close", (code) => {
      finish({ status: code, stdout, stderr });
    });

    // 子进程若提前退出，写入 stdin 可能触发 EPIPE；吞掉管道错误交给 close/error 收口
    child.stdin.on("error", () => {});
    child.stdin.end(input, "utf-8");
  });
}

async function defaultProbe(candidate: string): Promise<boolean> {
  const res = await runAsyncSpawn(candidate, ["-c", "pass"], "", process.cwd(), PROBE_TIMEOUT_MS);
  return !res.error && res.status === 0;
}

/**
 * 选一个可用的 Python 解释器：PYTHON 环境变量优先，其次 python、python3。
 * 并发调用共享同一个探测 Promise，结果缓存；全部不可用返回 null。
 */
export function createPythonResolver(
  probe: (candidate: string) => Promise<boolean> = defaultProbe,
  env: Record<string, string | undefined> = process.env,
): PythonResolver {
  let pending: Promise<string | null> | null = null;
  return () => {
    if (pending !== null) {
      return pending;
    }
    const envPython = env.PYTHON?.trim();
    const candidates = [...new Set([...(envPython ? [envPython] : []), ...PYTHON_CANDIDATES])];
    pending = (async () => {
      for (const candidate of candidates) {
        try {
          if (await probe(candidate)) {
            return candidate;
          }
        } catch {
          // 单个候选探测异常时继续尝试下一个候选，不把异常缓存成永久失败
          continue;
        }
      }
      return null;
    })();
    return pending;
  };
}

export interface RunHookOptions {
  root?: string | null;
  python?: PythonResolver;
  spawn?: SpawnFn;
  warn?: Warner;
  resolveRoot?: (start: string) => string | null;
}

export function createRunHook(options: RunHookOptions = {}): HookRunner {
  const defaultRoot = options.root ?? null;
  const python = options.python ?? createPythonResolver();
  const spawnFn = options.spawn ?? runAsyncSpawn;
  const warn = options.warn ?? createWarner();
  const resolveRoot = options.resolveRoot ?? findRepoRoot;

  return async (event, payload) => {
    const targetRoot = (typeof payload.cwd === "string" ? resolveRoot(payload.cwd) : null) ?? defaultRoot;
    if (targetRoot === null) {
      warn("未在上级目录找到 harness/hooks/hook.py，harness 守卫未生效");
      return {};
    }
    let interpreter: string | null;
    try {
      interpreter = await python();
    } catch (error) {
      warn(`python 探测异常，已放行：${String(error)}`);
      return {};
    }
    if (interpreter === null) {
      warn("找不到可用的 python（PYTHON / python / python3），harness 守卫本轮未生效");
      return {};
    }
    let res: SpawnResult;
    try {
      res = await spawnFn(
        interpreter,
        [join(targetRoot, HOOK_SCRIPT), "--cli", "pi", "--event", event],
        JSON.stringify(payload),
        targetRoot,
      );
    } catch (error) {
      warn(`hook.py ${event} 调用异常，已放行：${String(error)}`);
      return {};
    }
    // fail-open：守卫异常不能卡死会话，但必须打一条可见告警，避免静默失效
    if (res.error || res.status !== 0 || typeof res.stdout !== "string" || !res.stdout.trim()) {
      const detail = res.error ? String(res.error) : `exit ${String(res.status)} ${(res.stderr ?? "").trim()}`.trim();
      warn(`hook.py ${event} 调用失败，已放行：${detail}`);
      return {};
    }
    try {
      const parsed: unknown = JSON.parse(res.stdout);
      if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) {
        warn(`hook.py ${event} 输出不是对象，已放行`);
        return {};
      }
      return parsed as HookResult;
    } catch {
      warn(`hook.py ${event} 输出不是合法 JSON，已放行`);
      return {};
    }
  };
}

/** 从事件载荷与 pi-subagents 约定环境变量采集子代理标识，供 session_start / stop 豁免使用。 */
export function detectSubagent(event: Payload, env: Record<string, string | undefined> = process.env): Payload {
  const out: Payload = {};
  for (const key of SUBAGENT_EVENT_KEYS) {
    if (event[key] !== undefined) {
      out[key] = event[key];
    }
  }
  const flag = env.PI_SUBAGENT?.trim().toLowerCase();
  if (flag && flag !== "0" && flag !== "false") {
    out.isSubagent = true;
  }
  const depth = env.PI_SUBAGENT_DEPTH?.trim();
  if (depth && POSITIVE_INT.test(depth)) {
    out.isSubagent = true;
  }
  const agentName = env.PI_CURRENT_AGENT_NAME?.trim();
  if (agentName) {
    out.isSubagent = true;
    if (typeof out.agentType !== "string" || !out.agentType.trim()) {
      out.agentType = agentName;
    }
  }
  return out;
}

/** 提取 agent_end 的终止原因：优先读 event.stopReason，否则取最后一条 assistant 消息的 stopReason。 */
export function extractStopReason(event: PiEvent): string | null {
  if (typeof event.stopReason === "string" && event.stopReason.trim() !== "") {
    return event.stopReason.trim();
  }
  if (!Array.isArray(event.messages)) {
    return null;
  }
  for (let i = event.messages.length - 1; i >= 0; i -= 1) {
    const msg = event.messages[i];
    if (msg === null || typeof msg !== "object") {
      continue;
    }
    const record = msg as Record<string, unknown>;
    if (record.role === "assistant") {
      return typeof record.stopReason === "string" && record.stopReason.trim() !== "" ? record.stopReason.trim() : null;
    }
  }
  return null;
}

export interface HxExtensionOptions {
  run: HookRunner;
  cwd?: string | null;
  warn?: Warner;
  env?: Record<string, string | undefined>;
  resolveRoot?: (start: string) => string | null;
}

/** 扩展核心工厂：依赖全部可注入，行为测试见 index.test.ts。 */
export function createHxExtension(options: HxExtensionOptions): (pi: PiApi) => void {
  const { run } = options;
  const warn = options.warn ?? createWarner();
  const env = options.env ?? process.env;
  const resolveRoot = options.resolveRoot ?? findRepoRoot;

  return (pi) => {
    let root: string | null = options.cwd ?? null;
    let pendingBrief: string | null = null;
    let pendingReminder: string | null = null;
    let stopBlockedThisTurn = false;
    let awaitingContinuationStart = false;
    let inFlightStopKey: string | null = null;
    let sessionEpoch = 0;
    let turnEpoch = 0;

    const effectiveCwd = (ctx?: PiContext): string | null => {
      if (typeof ctx?.cwd === "string" && ctx.cwd.trim() !== "") {
        return resolveRoot(ctx.cwd) ?? root ?? ctx.cwd;
      }
      return root;
    };

    const handleSessionReset = async (event: PiEvent, ctx?: PiContext): Promise<void> => {
      sessionEpoch += 1;
      turnEpoch += 1;
      const mySession = sessionEpoch;

      pendingBrief = null;
      pendingReminder = null;
      stopBlockedThisTurn = false;
      awaitingContinuationStart = false;

      if (typeof ctx?.cwd === "string" && ctx.cwd.trim() !== "") {
        root = resolveRoot(ctx.cwd) ?? root;
      }
      const cwdPayload = root !== null ? { cwd: root } : {};
      const out = await run("session_start", { ...cwdPayload, ...detectSubagent(event, env) });
      // 等待期间又发生了会话切换：丢弃旧会话的过期简报
      if (mySession !== sessionEpoch) {
        return;
      }
      pendingBrief = typeof out.brief === "string" && out.brief.trim() !== "" ? out.brief : null;
    };

    pi.on("session_start", (event, ctx) => handleSessionReset(event, ctx));
    pi.on("session_switch", (event, ctx) => handleSessionReset(event, ctx));

    pi.on("input", (event) => {
      // 只有真人或外部 RPC 发来的新输入才重置本轮拦截态；扩展自己注入的消息不重置
      if (event.source === "extension") {
        return undefined;
      }
      turnEpoch += 1;
      stopBlockedThisTurn = false;
      awaitingContinuationStart = false;
      return undefined;
    });

    pi.on("before_agent_start", () => {
      if (awaitingContinuationStart) {
        // 刚刚由 agent_end 通过 sendMessage(triggerTurn) 拉起的续跑：保持 stopBlockedThisTurn 防止死循环
        awaitingContinuationStart = false;
      } else {
        turnEpoch += 1;
        stopBlockedThisTurn = false;
      }

      const text = [pendingReminder, pendingBrief].filter((item): item is string => item !== null).join("\n\n");
      pendingReminder = null;
      pendingBrief = null;
      if (text === "") {
        return undefined;
      }
      return {
        message: {
          customType: "hx-handoff",
          content: text,
          display: false,
        },
      };
    });

    pi.on("tool_call", async (event, ctx) => {
      const toolName = event.toolName;
      if (typeof toolName !== "string" || toolName === "") {
        return undefined;
      }
      const raw = event.input ?? event.args;
      const input: Payload = raw !== null && typeof raw === "object" && !Array.isArray(raw) ? (raw as Payload) : {};
      // 只对必填参数缺失告警；grep/find/ls 的 path 均可选，避免日常调用刷屏误报
      if (CMD_TOOLS.has(toolName) && typeof input.command !== "string") {
        warn(`${toolName} 调用缺少 command 字段，harness 守卫无法判定，已放行`);
      } else if (toolName === "read" && typeof input.path !== "string") {
        warn("read 调用缺少 path 字段，harness 守卫无法判定，已放行");
      }

      const cwd = effectiveCwd(ctx);
      const cwdPayload = cwd !== null ? { cwd } : {};
      const toolCallId = typeof event.toolCallId === "string" ? event.toolCallId : "";
      const out = await run("pre_tool", { ...cwdPayload, toolName, toolCallId, input });
      if (out.block !== true) {
        return undefined;
      }
      const reason = typeof out.reason === "string" && out.reason.trim() !== ""
        ? out.reason
        : "harness 守卫拦截了这次工具调用";
      return { block: true, reason };
    });

    pi.on("agent_end", async (event, ctx) => {
      if (ctx?.hasPendingMessages?.() === true) {
        return;
      }
      if (stopBlockedThisTurn) {
        // 续跑已结束（即使宿主未触发 before_agent_start），清除续跑等待标记；保留 stopBlockedThisTurn 直到下一轮开始
        awaitingContinuationStart = false;
        return;
      }
      const stopReason = extractStopReason(event);
      if (stopReason !== null && ABNORMAL_STOP_REASONS.has(stopReason)) {
        return;
      }

      const mySession = sessionEpoch;
      const myTurn = turnEpoch;
      const stopKey = `${String(mySession)}:${String(myTurn)}`;
      if (inFlightStopKey === stopKey) {
        return;
      }
      inFlightStopKey = stopKey;

      const cwd = effectiveCwd(ctx);
      const cwdPayload = cwd !== null ? { cwd } : {};
      const reasonPayload = stopReason !== null ? { stopReason } : {};

      let out: HookResult;
      try {
        out = await run("stop", {
          ...cwdPayload,
          ...reasonPayload,
          continuationActive: false,
          ...detectSubagent(event, env),
        });
      } finally {
        if (inFlightStopKey === stopKey) {
          inFlightStopKey = null;
        }
      }
      if (mySession !== sessionEpoch || myTurn !== turnEpoch || stopBlockedThisTurn || ctx?.hasPendingMessages?.() === true) {
        return;
      }
      if (out.decision !== "block") {
        return;
      }
      const reason = typeof out.reason === "string" && out.reason.trim() !== ""
        ? out.reason
        : "[hx-handoff] 工作区有未提交的已跟踪文件改动，请提交或写入交接文件。";

      stopBlockedThisTurn = true;
      if (typeof pi.sendMessage === "function") {
        awaitingContinuationStart = true;
        try {
          await pi.sendMessage(
            { customType: "hx-handoff-stop", content: reason, display: false },
            { triggerTurn: true, deliverAs: "followUp" },
          );
          return;
        } catch (err) {
          if (mySession === sessionEpoch && myTurn === turnEpoch) {
            awaitingContinuationStart = false;
            pendingReminder = reason;
          }
          warn(`pi.sendMessage 触发续跑失败，已降级为下轮提醒：${String(err)}`);
          return;
        }
      }
      // 宿主不提供 sendMessage 时自动降级：下一轮 before_agent_start 注入一次提醒
      pendingReminder = reason;
    });
  };
}

export default function hxExtension(pi: PiApi): void {
  const warn = createWarner();
  const root = findRepoRoot(process.cwd());
  const run = createRunHook({ root, warn });
  createHxExtension({ run, cwd: root, warn })(pi);
}
