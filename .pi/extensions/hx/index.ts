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
 *
 * 事件契约来源（本机 app.asar 内 @earendil-works/pi-coding-agent 的 dist/）：
 *   core/extensions/runner.js  emitToolCall / emitBeforeAgentStart 的入参与返回值
 *   core/extensions/loader.js  扩展发现路径与 pi.on 注册
 * 工作区没有该包的类型声明，下面的 PiApi 是手写结构类型；升级后需对照上面两个文件复核。
 */
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { dirname, join, resolve } from "node:path";

export type HookEvent = "pre_tool" | "session_start" | "stop";

export type Payload = Record<string, unknown>;

export interface HookResult {
  block?: boolean;
  reason?: string;
  brief?: string;
  reminder?: string;
}

export type HookRunner = (event: HookEvent, payload: Payload) => HookResult;

export interface SpawnResult {
  error?: unknown;
  status?: number | null;
  stdout?: string | null;
  stderr?: string | null;
}

export type SpawnFn = (command: string, args: string[], input: string) => SpawnResult;

interface ToolCallEvent extends Payload {
  toolName?: string;
  toolCallId?: string;
  input?: Payload;
  args?: Payload;
}

export interface PiContext {
  cwd?: unknown;
}

export interface PiApi {
  on(event: string, handler: (event: ToolCallEvent, ctx?: PiContext) => unknown): () => void;
}

const HOOK_SCRIPT = join("harness", "hooks", "hook.py");
// 同步 spawn 会阻塞 pi 的终端渲染，宁可早失败也不要长时间冻结 UI
const HOOK_TIMEOUT_MS = 5000;
const PYTHON_CANDIDATES = ["python", "python3"];

// 认识但取不到关键字段的工具名：接线失配时给出一次性告警，而不是静默放行
export const CMD_TOOLS = new Set(["bash", "powershell"]);
export const PATH_TOOLS = new Set(["read", "ls", "find", "grep"]);
// 子代理标识原样透传，hook 侧据此跳过作者交接简报
const SUBAGENT_KEYS = ["isSubagent", "subagent", "agentType", "parentConversationId", "parentSessionId"];

export type Warner = (message: string) => void;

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

/**
 * 选一个可用的 python：环境变量 PYTHON 优先，其次 python、python3（macOS/Linux 常见只有后者）。
 * 探测结果缓存；一个都找不到时返回 null，由调用方告警一次。
 */
export function createPythonResolver(probe: (candidate: string) => boolean = defaultProbe): () => string | null {
  let resolved: string | null | undefined;
  return () => {
    if (resolved !== undefined) {
      return resolved;
    }
    const env = process.env.PYTHON;
    const candidates = [...(env ? [env] : []), ...PYTHON_CANDIDATES];
    resolved = candidates.find((candidate) => probe(candidate)) ?? null;
    return resolved;
  };
}

function defaultProbe(candidate: string): boolean {
  const probe = spawnSync(candidate, ["-c", "pass"], { stdio: "ignore", timeout: HOOK_TIMEOUT_MS, windowsHide: true });
  return !probe.error && probe.status === 0;
}

function defaultSpawn(root: string, command: string, args: string[], input: string): SpawnResult {
  const res = spawnSync(command, args, {
    cwd: root,
    input,
    encoding: "utf-8",
    timeout: HOOK_TIMEOUT_MS,
    windowsHide: true,
  });
  return { error: res.error, status: res.status, stdout: res.stdout, stderr: res.stderr };
}

export function createRunHook(root: string, python = createPythonResolver(),
                              spawn: SpawnFn = (cmd, args, input) => defaultSpawn(root, cmd, args, input),
                              warn: Warner = createWarner()): HookRunner {
  return (event, payload) => {
    const interpreter = python();
    if (interpreter === null) {
      warn("找不到可用的 python（PYTHON / python / python3），harness 守卫本轮未生效");
      return {};
    }
    const res = spawn(interpreter, [join(root, HOOK_SCRIPT), "--cli", "pi", "--event", event],
                      JSON.stringify(payload));
    // 失败一律放行：守卫坏了不能锁死代理；但要让人看得见，否则“守卫静默消失”无从发现
    if (res.error || res.status !== 0 || typeof res.stdout !== "string" || !res.stdout.trim()) {
      const detail = res.error ? String(res.error) : `exit ${String(res.status)} ${(res.stderr ?? "").trim()}`;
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

function subagentFlags(event: Payload): Payload {
  const out: Payload = {};
  for (const key of SUBAGENT_KEYS) {
    if (event[key] !== undefined) {
      out[key] = event[key];
    }
  }
  return out;
}

/** 扩展主体：run 可注入，行为单测见 index.test.ts。 */
export function createHxExtension(options: { run: HookRunner; cwd: string; warn?: Warner }): (pi: PiApi) => void {
  const { run, cwd } = options;
  const warn = options.warn ?? createWarner();
  return (pi) => {
    // 载荷里的 cwd 决定 hook.py 把工作区定位到哪个检出（同仓库的 worktree 会被重新绑定）
    let root = cwd;
    let brief: string | null = null;
    let reminder: string | null = null;
    let turnStartedAt = Date.now() / 1000;
    let turnSettled = false;

    pi.on("session_start", (event, ctx) => {
      // pi 从仓库外启动、或用 --cwd 指到 worktree 时，以会话自带 cwd 为准
      if (typeof ctx?.cwd === "string") {
        root = findRepoRoot(ctx.cwd) ?? root;
      }
      const out = run("session_start", { cwd: root, ...subagentFlags(event) });
      brief = typeof out.brief === "string" && out.brief.trim() !== "" ? out.brief : null;
      // 同一进程里换会话时不能沿用上一会话的结算状态
      turnSettled = false;
      turnStartedAt = Date.now() / 1000;
    });

    pi.on("before_agent_start", (event) => {
      // 先在上一轮起点上结算交接到期，再开始计新一轮：检查的是上一轮的最终状态
      if (turnSettled) {
        const out = run("stop", { cwd: root, turnStartedAt, ...subagentFlags(event) });
        reminder = typeof out.reminder === "string" && out.reminder.trim() !== "" ? out.reminder : null;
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
      const toolName = event.toolName;
      if (typeof toolName !== "string" || toolName === "") {
        return undefined;
      }
      // pi 的载荷把工具入参放在 input；保留 args 回退，避免字段改名后守卫静默失效
      const raw = event.input ?? event.args;
      const input: Payload = raw !== null && typeof raw === "object" ? (raw as Payload) : {};
      if (CMD_TOOLS.has(toolName) && typeof input.command !== "string") {
        warn(`${toolName} 调用没有 command 字段，harness 守卫无法判定，已放行`);
      } else if (PATH_TOOLS.has(toolName) && typeof input.path !== "string") {
        warn(`${toolName} 调用没有 path 字段，harness 守卫无法判定，已放行`);
      }
      const out = run("pre_tool", { cwd: root, toolName, toolCallId: event.toolCallId ?? "", input });
      if (out.block !== true) {
        return undefined;
      }
      return { block: true, reason: out.reason ?? "harness 守卫拦截了这次工具调用" };
    });
  };
}

function defaultExtension(): (pi: PiApi) => void {
  const root = findRepoRoot(process.cwd());
  if (root === null) {
    createWarner()("未在上级目录找到 harness/hooks/hook.py，harness 守卫未生效");
    return () => {};
  }
  const warn = createWarner();
  return createHxExtension({ run: createRunHook(root, createPythonResolver(), undefined, warn), cwd: root, warn });
}

export default defaultExtension();
