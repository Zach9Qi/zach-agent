// @vitest-environment node
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

import hxExtension, {
  CMD_TOOLS,
  PATH_TOOLS,
  createHxExtension,
  createPythonResolver,
  createRunHook,
  createWarner,
  detectSubagent,
  extractStopReason,
  findRepoRoot,
  runAsyncSpawn,
  type HookEvent,
  type HookResult,
  type Payload,
  type PiApi,
  type PiContext,
  type PiCustomMessage,
  type PiEvent,
  type PiSendMessageOptions,
  type SpawnResult,
} from "./index";

function createDeferred<T>() {
  let resolvePromise: (value: T) => void = () => {};
  const promise = new Promise<T>((res) => {
    resolvePromise = res;
  });
  return { promise, resolve: resolvePromise };
}

type Handler = (event: PiEvent, ctx?: PiContext) => unknown;

function createFakePi(options: { withSendMessage?: boolean; sendError?: Error } = {}) {
  const handlers: Record<string, Handler[]> = {};
  const sent: Array<{ message: PiCustomMessage; options?: PiSendMessageOptions }> = [];
  const api: PiApi = {
    on(event, handler) {
      (handlers[event] ??= []).push(handler);
      return () => {};
    },
  };
  if (options.withSendMessage !== false) {
    api.sendMessage = (message, sendOpts) => {
      if (options.sendError) {
        throw options.sendError;
      }
      sent.push({ message, ...(sendOpts ? { options: sendOpts } : {}) });
    };
  }
  const fire = async (event: string, payload: PiEvent = {}, ctx?: PiContext): Promise<unknown> => {
    let last: unknown;
    for (const handler of handlers[event] ?? []) {
      last = await handler(payload, ctx);
    }
    return last;
  };
  return { api, handlers, sent, fire };
}

function createRecorder(result: (event: HookEvent, payload: Payload) => HookResult | Promise<HookResult>) {
  const calls: Array<{ event: HookEvent; payload: Payload }> = [];
  const run = async (event: HookEvent, payload: Payload): Promise<HookResult> => {
    calls.push({ event, payload });
    return await result(event, payload);
  };
  return { run, calls };
}

function injectedContent(result: unknown): string | null {
  if (result === null || result === undefined || typeof result !== "object") {
    return null;
  }
  const msg = (result as { message?: { content?: unknown; customType?: unknown; display?: unknown } }).message;
  if (!msg || typeof msg.content !== "string") {
    return null;
  }
  return msg.content;
}

describe("createHxExtension 简报与会话切换", () => {
  it("session_start 拉取简报并在首轮 before_agent_start 注入一次后清空", async () => {
    const { run, calls } = createRecorder((event) =>
      event === "session_start" ? { brief: "[会话启动简报] 分支：main" } : {},
    );
    const { api, fire } = createFakePi();
    createHxExtension({ run, cwd: "/repo", env: {}, resolveRoot: () => null })(api);

    await fire("session_start", {}, { cwd: "/repo" });
    expect(calls).toEqual([{ event: "session_start", payload: { cwd: "/repo" } }]);

    const first = await fire("before_agent_start");
    expect(first).toEqual({
      message: {
        customType: "hx-handoff",
        content: "[会话启动简报] 分支：main",
        display: false,
      },
    });
    expect(await fire("before_agent_start")).toBeUndefined();
  });

  it("session_switch 重置拦截态并拉取新会话简报，旧会话晚返回的异步响应不得覆盖新会话", async () => {
    const firstDeferred = createDeferred<HookResult>();
    let callIndex = 0;
    const { run } = createRecorder((event) => {
      if (event !== "session_start") {
        return {};
      }
      callIndex += 1;
      return callIndex === 1 ? firstDeferred.promise : { brief: "新会话简报" };
    });

    const { api, fire } = createFakePi();
    createHxExtension({ run, cwd: "/repo", env: {}, resolveRoot: () => null })(api);

    const firstStart = fire("session_start", {}, { cwd: "/repo" });
    await fire("session_switch", {}, { cwd: "/repo-wt" });
    firstDeferred.resolve({ brief: "过期的旧会话简报" });
    await firstStart;

    expect(injectedContent(await fire("before_agent_start"))).toBe("新会话简报");
  });

  it("ctx.cwd 指向仓库外目录时保留已绑定的仓库根，不使守卫失效", async () => {
    const { run, calls } = createRecorder(() => ({}));
    const { api, fire } = createFakePi();
    createHxExtension({
      run,
      cwd: null,
      env: {},
      resolveRoot: (dir) => (dir.startsWith("/repo") ? "/repo" : null),
    })(api);

    await fire("session_start", {}, { cwd: "/repo/src" });
    await fire("tool_call", { toolName: "bash", input: { command: "git status" } }, { cwd: "/tmp/outside" });
    expect(calls[0]?.payload.cwd).toBe("/repo");
    expect(calls[1]?.payload.cwd).toBe("/repo");
  });

  it("透传事件与 pi-subagents 环境变量中的子代理标识", async () => {
    const { run, calls } = createRecorder(() => ({}));
    const { api, fire } = createFakePi();
    createHxExtension({
      run,
      cwd: "/repo",
      env: { PI_SUBAGENT: "1", PI_CURRENT_AGENT_NAME: "reviewer" },
      resolveRoot: () => null,
    })(api);

    await fire("session_start", { parentSessionId: "p-1" });
    expect(calls[0]).toEqual({
      event: "session_start",
      payload: { cwd: "/repo", parentSessionId: "p-1", isSubagent: true, agentType: "reviewer" },
    });
  });
});

describe("createHxExtension Stop 续跑与防死循环", () => {
  it("agent_end 命中 block 时通过 pi.sendMessage 触发一次续跑，续跑触发 before_agent_start 后不再二次拦截", async () => {
    const { run, calls } = createRecorder((event) =>
      event === "stop" ? { decision: "block", reason: "[hx-handoff] 请提交或写交接" } : {},
    );
    const { api, sent, fire } = createFakePi();
    createHxExtension({ run, cwd: "/repo", env: {}, resolveRoot: () => null })(api);

    // 第 1 轮：用户输入 -> before_agent_start -> agent_end 触发一次续跑
    await fire("input", { source: "interactive", text: "改代码" });
    await fire("before_agent_start");
    await fire("agent_end", { messages: [{ role: "assistant", stopReason: "stop" }] });

    expect(sent).toEqual([
      {
        message: {
          customType: "hx-handoff-stop",
          content: "[hx-handoff] 请提交或写交接",
          display: false,
        },
        options: { triggerTurn: true, deliverAs: "followUp" },
      },
    ]);
    expect(calls.filter((c) => c.event === "stop")).toHaveLength(1);

    // 续跑启动（即使宿主触发了 extension input 与 before_agent_start），结束时不得再次拦截
    await fire("input", { source: "extension" });
    await fire("before_agent_start");
    await fire("agent_end", { messages: [{ role: "assistant", stopReason: "stop" }] });
    expect(sent).toHaveLength(1);
    expect(calls.filter((c) => c.event === "stop")).toHaveLength(1);

    // 同轮续跑若因 auto-retry 再次触发 agent_end，依然放行
    await fire("agent_end", { messages: [{ role: "assistant", stopReason: "stop" }] });
    expect(sent).toHaveLength(1);

    // 第 2 轮真人新输入：拦截态重置，若仍未提交会再次兜底一次
    await fire("input", { source: "interactive", text: "继续" });
    await fire("before_agent_start");
    await fire("agent_end", { messages: [{ role: "assistant", stopReason: "stop" }] });
    expect(sent).toHaveLength(2);
  });

  it("续跑不触发 before_agent_start 时也能防止死循环，并在下轮新对话恢复兜底", async () => {
    const { run } = createRecorder((event) =>
      event === "stop" ? { decision: "block", reason: "[hx-handoff] 缺交接" } : {},
    );
    const { api, sent, fire } = createFakePi();
    createHxExtension({ run, cwd: "/repo", env: {}, resolveRoot: () => null })(api);

    await fire("before_agent_start");
    await fire("agent_end");
    expect(sent).toHaveLength(1);

    // 续跑直接触发第 2 次 agent_end（跳过 before_agent_start）
    await fire("agent_end");
    expect(sent).toHaveLength(1);

    // 无 input 事件时，下一轮 before_agent_start 也能正常复位并重新兜底
    await fire("before_agent_start");
    await fire("agent_end");
    expect(sent).toHaveLength(2);
  });

  it("aborted / error / hasPendingMessages 时放行，不触发续跑", async () => {
    const { run, calls } = createRecorder(() => ({ decision: "block", reason: "should not fire" }));
    const { api, sent, fire } = createFakePi();
    createHxExtension({ run, cwd: "/repo", env: {}, resolveRoot: () => null })(api);

    await fire("agent_end", { messages: [{ role: "assistant", stopReason: "aborted" }] });
    await fire("agent_end", { messages: [{ role: "assistant", stopReason: "error" }] });
    await fire("agent_end", { stopReason: "aborted" });
    await fire("agent_end", {}, { hasPendingMessages: () => true });

    expect(sent).toEqual([]);
    expect(calls).toEqual([]);
  });

  it("宿主缺少 sendMessage 或调用抛错时自动降级为下轮 before_agent_start 提醒（只注入一次）", async () => {
    const { run } = createRecorder((event) =>
      event === "stop" ? { decision: "block", reason: "[hx-handoff] 降级提醒" } : {},
    );
    const noSend = createFakePi({ withSendMessage: false });
    createHxExtension({ run, cwd: "/repo", env: {}, resolveRoot: () => null })(noSend.api);

    await noSend.fire("before_agent_start");
    await noSend.fire("agent_end");
    expect(injectedContent(await noSend.fire("before_agent_start"))).toBe("[hx-handoff] 降级提醒");
    expect(injectedContent(await noSend.fire("before_agent_start"))).toBeNull();

    const warnings: string[] = [];
    const failingSend = createFakePi({ sendError: new Error("busy") });
    createHxExtension({
      run,
      cwd: "/repo",
      env: {},
      warn: (msg) => warnings.push(msg),
      resolveRoot: () => null,
    })(failingSend.api);

    await failingSend.fire("before_agent_start");
    await failingSend.fire("agent_end");
    expect(warnings.some((w) => w.includes("sendMessage") && w.includes("busy"))).toBe(true);
    expect(injectedContent(await failingSend.fire("before_agent_start"))).toBe("[hx-handoff] 降级提醒");
  });

  it("agent_end 等待 hook.py 期间若用户发起新一轮，过期的 block 结果必须丢弃", async () => {
    const stopDeferred = createDeferred<HookResult>();
    const { run } = createRecorder((event) => (event === "stop" ? stopDeferred.promise : {}));
    const { api, sent, fire } = createFakePi();
    createHxExtension({ run, cwd: "/repo", env: {}, resolveRoot: () => null })(api);

    await fire("before_agent_start");
    const pendingEnd = fire("agent_end");
    await fire("input", { source: "interactive", text: "下一条" });
    stopDeferred.resolve({ decision: "block", reason: "过期拦截" });
    await pendingEnd;

    expect(sent).toEqual([]);
  });
});

describe("createHxExtension tool_call 守卫与字段告警", () => {
  it("hook 返回 block 时透传拦截；正常调用放行；args 字段可作回退", async () => {
    const { run, calls } = createRecorder((_event, payload) => {
      const inp = payload.input as Record<string, unknown>;
      if (payload.toolName === "bash" && inp.command === "rm -rf /") {
        return { block: true, reason: "[rm-root] 禁止删除" };
      }
      if (payload.toolName === "read" && inp.path === ".env") {
        return { block: true };
      }
      return {};
    });
    const { api, fire } = createFakePi();
    createHxExtension({ run, cwd: "/repo", env: {}, resolveRoot: () => null })(api);

    expect(await fire("tool_call", { toolName: "bash", toolCallId: "1", input: { command: "rm -rf /" } }))
      .toEqual({ block: true, reason: "[rm-root] 禁止删除" });
    // args 回退且 hook 未给 reason 时补兜底文案
    expect(await fire("tool_call", { toolName: "read", args: { path: ".env" } }))
      .toEqual({ block: true, reason: "harness 守卫拦截了这次工具调用" });
    expect(await fire("tool_call", { toolName: "bash", input: { command: "git status" } })).toBeUndefined();
    expect(await fire("tool_call", { toolName: "" })).toBeUndefined();
    expect(calls).toHaveLength(3);
  });

  it("只对必填字段缺失打一次告警，grep/find/ls 省略可选 path 不误报", async () => {
    const warnings: string[] = [];
    const { run } = createRecorder(() => ({}));
    const { api, fire } = createFakePi();
    createHxExtension({ run, cwd: "/repo", env: {}, warn: createWarner((line) => warnings.push(line)), resolveRoot: () => null })(api);

    await fire("tool_call", { toolName: "grep", input: { pattern: "foo" } });
    await fire("tool_call", { toolName: "find", input: { pattern: "*.ts" } });
    await fire("tool_call", { toolName: "ls", input: {} });
    expect(warnings).toEqual([]);

    await fire("tool_call", { toolName: "bash", input: {} });
    await fire("tool_call", { toolName: "bash", input: {} });
    await fire("tool_call", { toolName: "read", input: {} });
    expect(warnings).toHaveLength(2);
    expect(warnings[0]).toContain("bash");
    expect(warnings[1]).toContain("read");
  });
});

describe("createPythonResolver、createRunHook 与辅助函数", () => {
  it("优先探测 PYTHON 环境变量，再回退 python/python3，且并发调用共享探测结果", async () => {
    const probed: string[] = [];
    const resolver = createPythonResolver(async (cand) => {
      probed.push(cand);
      return cand === "python3";
    }, { PYTHON: "custom-py" });

    const [a, b] = await Promise.all([resolver(), resolver()]);
    expect(a).toBe("python3");
    expect(b).toBe("python3");
    expect(probed).toEqual(["custom-py", "python", "python3"]);
  });

  it("createRunHook 遇到缺失 python、退出码非 0、非法 JSON 或非对象输出时 fail-open 并去重告警", async () => {
    const lines: string[] = [];
    const warn = createWarner((line) => lines.push(line));
    const noPy = createRunHook({ root: "/repo", python: async () => null, warn, resolveRoot: () => "/repo" });
    expect(await noPy("pre_tool", {})).toEqual({});
    expect(await noPy("pre_tool", {})).toEqual({});
    expect(lines).toHaveLength(1);

    const badCases: SpawnResult[] = [
      { error: new Error("spawn ENOENT"), status: null, stdout: "" },
      { status: 1, stdout: "", stderr: "traceback" },
      { status: 0, stdout: "{not-json" },
      { status: 0, stdout: "[1,2]" },
    ];
    const failLines: string[] = [];
    const failWarn = createWarner((line) => failLines.push(line));
    for (const res of badCases) {
      const run = createRunHook({
        root: "/repo",
        python: async () => "python",
        spawn: async () => res,
        warn: failWarn,
        resolveRoot: () => "/repo",
      });
      expect(await run("pre_tool", {})).toEqual({});
    }
    expect(failLines).toHaveLength(badCases.length);
    for (const line of failLines) {
      expect(line).toContain("[hx]");
    }
  });

  it("createRunHook 正常解析对象结果并透传 --cli pi 参数", async () => {
    const seenArgs: string[][] = [];
    const run = createRunHook({
      root: "/repo",
      python: async () => "python3",
      spawn: async (_cmd, args) => {
        seenArgs.push(args);
        return { status: 0, stdout: JSON.stringify({ block: true, reason: "denied" }) };
      },
      resolveRoot: () => "/repo",
    });
    expect(await run("pre_tool", { cwd: "/repo" })).toEqual({ block: true, reason: "denied" });
    expect(seenArgs[0]?.slice(1)).toEqual(["--cli", "pi", "--event", "pre_tool"]);
  });

  it("detectSubagent 正确区分真假环境变量值，extractStopReason 取最后一条 assistant 的 stopReason", () => {
    expect(detectSubagent({}, { PI_SUBAGENT: "0", PI_SUBAGENT_DEPTH: "0" })).toEqual({});
    expect(detectSubagent({}, { PI_SUBAGENT: "false" })).toEqual({});
    expect(detectSubagent({}, { PI_SUBAGENT_DEPTH: "2" })).toEqual({ isSubagent: true });
    expect(detectSubagent({}, { PI_CURRENT_AGENT_NAME: "explorer" })).toEqual({
      isSubagent: true,
      agentType: "explorer",
    });

    expect(extractStopReason({
      messages: [
        { role: "assistant", stopReason: "aborted" },
        { role: "user", content: "重试" },
        { role: "assistant", stopReason: "stop" },
      ],
    })).toBe("stop");
    expect(extractStopReason({ messages: [{ role: "user" }] })).toBeNull();
  });

  it("findRepoRoot 能从子目录向上定位仓库根，找不到返回 null", () => {
    const root = findRepoRoot(process.cwd());
    expect(root).not.toBeNull();
    expect(findRepoRoot(String(root))).toBe(root);
    expect(findRepoRoot("")).toBeNull();
    expect(findRepoRoot("/nonexistent-dir-for-hx-test")).toBeNull();
  });

  it("runAsyncSpawn 正确透传 stdin/stdout、捕获非零退出与超杀超时进程", async () => {
    const echo = await runAsyncSpawn(
      process.execPath,
      ["-e", "let s=''; process.stdin.on('data', c => s += c); process.stdin.on('end', () => process.stdout.write(s.toUpperCase()));"],
      "hello",
      process.cwd(),
      5_000,
    );
    expect(echo.error).toBeUndefined();
    expect(echo.status).toBe(0);
    expect(echo.stdout).toBe("HELLO");

    const missing = await runAsyncSpawn("nonexistent-hx-binary-xyz", [], "", process.cwd(), 2_000);
    expect(missing.error).toBeDefined();

    const timedOut = await runAsyncSpawn(
      process.execPath,
      ["-e", "setTimeout(() => {}, 10000);"],
      "",
      process.cwd(),
      80,
    );
    expect(String(timedOut.error)).toContain("timeout");
  });

  it("默认导出扩展端到端接入真实 hook.py：拦截密钥读取并放行安全命令", async () => {
    const { api, fire } = createFakePi();
    hxExtension(api);

    const blocked = await fire("tool_call", { toolName: "bash", toolCallId: "e2e-1", input: { command: "cat .env" } });
    expect(blocked).toMatchObject({ block: true });

    const blockedFind = await fire("tool_call", { toolName: "find", toolCallId: "e2e-2", input: { pattern: "*.pem" } });
    expect(blockedFind).toMatchObject({ block: true });

    const allowed = await fire("tool_call", { toolName: "bash", toolCallId: "e2e-3", input: { command: "git status" } });
    expect(allowed).toBeUndefined();
  });
});

/**
 * 锚定 harness/hooks/hook.py 里的 HOST_TOOLS["pi"]，按括号配对解析两个 frozenset，
 * 确保扩展侧 CMD_TOOLS / PATH_TOOLS 与 hook.py 不会漂移。
 */
export function parseHostTools(source: string): { readTools: string[]; cmdTools: string[] } {
  const code = source
    .split("\n")
    .map((line) => line.replace(/#.*$/, ""))
    .join("\n");
  const anchor = /^HOST_TOOLS\s*=\s*\{/m.exec(code);
  expect(anchor, "hook.py 里找不到 HOST_TOOLS 字典").not.toBeNull();
  const open = (anchor?.index ?? 0) + (anchor?.[0].length ?? 0) - 1;
  let depth = 0;
  let close = -1;
  for (let i = open; i < code.length; i += 1) {
    if (code[i] === "{") {
      depth += 1;
    } else if (code[i] === "}") {
      depth -= 1;
      if (depth === 0) {
        close = i;
        break;
      }
    }
  }
  expect(close, "HOST_TOOLS 字典没有闭合").toBeGreaterThan(open);
  const block = code.slice(open + 1, close);

  const entries = [...block.matchAll(/^[ \t]*"([a-z]+)"[ \t]*:/gm)];
  expect(entries.filter((m) => m[1] === "pi")).toHaveLength(1);
  const piIndex = entries.findIndex((m) => m[1] === "pi");
  const piBlock = block.slice(entries[piIndex]?.index ?? 0, entries[piIndex + 1]?.index ?? block.length);
  const sets = [...piBlock.matchAll(/frozenset\(\{([^}]*)\}\)/g)].map((m) => m[1] ?? "");
  expect(sets, "HOST_TOOLS['pi'] 应恰好是 (读取类, 命令类) 两个 frozenset").toHaveLength(2);
  const names = (raw: string): string[] =>
    raw.split(",").map((item) => item.trim().replace(/"/g, "")).filter((item) => item !== "").sort();
  return { readTools: names(sets[0] ?? ""), cmdTools: names(sets[1] ?? "") };
}

describe("与 hook.py 的工具名机械对齐", () => {
  const HOOK_PY = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..", "..", "harness", "hooks", "hook.py");

  it("扩展认识的命令/路径工具名与 HOST_TOOLS['pi'] 完全一致", () => {
    const parsed = parseHostTools(readFileSync(HOOK_PY, "utf-8"));
    expect(parsed.readTools).toEqual([...PATH_TOOLS].sort());
    expect(parsed.cmdTools).toEqual([...CMD_TOOLS].sort());
  });
});
