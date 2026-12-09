// @vitest-environment node
import { readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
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

function createFakePi(
  options: {
    withSendMessage?: boolean;
    sendError?: Error;
    sendImpl?: (message: PiCustomMessage, options?: PiSendMessageOptions) => unknown;
  } = {},
) {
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
      if (options.sendImpl) {
        return options.sendImpl(message, sendOpts);
      }
      if (options.sendError) {
        throw options.sendError;
      }
      sent.push({ message, ...(sendOpts ? { options: sendOpts } : {}) });
      return undefined;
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

  it("session_switch 清除上一会话的拦截态与降级提醒，不污染新会话", async () => {
    // 路径 A：有 sendMessage 时，旧会话已触发 block（stopBlockedThisTurn=true, awaitingContinuationStart=true）
    const { run } = createRecorder((event) =>
      event === "stop" ? { decision: "block", reason: "[hx-handoff] 旧会话未提交" } : {},
    );
    const withSend = createFakePi();
    createHxExtension({ run, cwd: "/repo", env: {}, resolveRoot: () => null })(withSend.api);

    await withSend.fire("before_agent_start");
    await withSend.fire("agent_end");
    expect(withSend.sent).toHaveLength(1);

    await withSend.fire("session_switch", {}, { cwd: "/repo-b" });
    await withSend.fire("before_agent_start");
    await withSend.fire("agent_end");
    expect(withSend.sent).toHaveLength(2);

    // 路径 B：无 sendMessage 降级模式下，旧会话挂起的 pendingReminder 必须在切换后清零
    const noSend = createFakePi({ withSendMessage: false });
    createHxExtension({ run, cwd: "/repo", env: {}, resolveRoot: () => null })(noSend.api);

    await noSend.fire("before_agent_start");
    await noSend.fire("agent_end");
    await noSend.fire("session_switch", {}, { cwd: "/repo-b" });
    expect(await noSend.fire("before_agent_start")).toBeUndefined();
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

  it("agent_end 收到放行 {} 时不发续跑也不注入提醒，后续变脏仍可正常拦截", async () => {
    let dirty = false;
    const { run } = createRecorder((event) =>
      event === "stop" && dirty ? { decision: "block", reason: "[hx-handoff] 已有改动" } : {},
    );
    const withSend = createFakePi();
    createHxExtension({ run, cwd: "/repo", env: {}, resolveRoot: () => null })(withSend.api);

    await withSend.fire("before_agent_start");
    await withSend.fire("agent_end");
    expect(withSend.sent).toEqual([]);
    expect(await withSend.fire("before_agent_start")).toBeUndefined();

    dirty = true;
    await withSend.fire("agent_end");
    expect(withSend.sent).toHaveLength(1);

    // 降级模式同样在放行 {} 时不产生提醒
    dirty = false;
    const noSend = createFakePi({ withSendMessage: false });
    createHxExtension({ run, cwd: "/repo", env: {}, resolveRoot: () => null })(noSend.api);
    await noSend.fire("before_agent_start");
    await noSend.fire("agent_end");
    expect(await noSend.fire("before_agent_start")).toBeUndefined();
  });

  it("同轮并发触发 agent_end 只执行一次 stop 检查且只发一次续跑消息", async () => {
    const stopDeferred = createDeferred<HookResult>();
    const { run, calls } = createRecorder((event) => (event === "stop" ? stopDeferred.promise : {}));
    const { api, sent, fire } = createFakePi();
    createHxExtension({ run, cwd: "/repo", env: {}, resolveRoot: () => null })(api);

    await fire("before_agent_start");
    const firstEnd = fire("agent_end");
    const secondEnd = fire("agent_end");
    stopDeferred.resolve({ decision: "block", reason: "[hx-handoff] 并发去重" });
    await Promise.all([firstEnd, secondEnd]);

    expect(calls.filter((c) => c.event === "stop")).toHaveLength(1);
    expect(sent).toHaveLength(1);
  });

  it("agent_end 等待 stop hook 期间出现挂起消息时，返回后不再触发续跑", async () => {
    const stopDeferred = createDeferred<HookResult>();
    const { run } = createRecorder((event) => (event === "stop" ? stopDeferred.promise : {}));
    const { api, sent, fire } = createFakePi();
    createHxExtension({ run, cwd: "/repo", env: {}, resolveRoot: () => null })(api);

    let pending = false;
    await fire("before_agent_start");
    const endPromise = fire("agent_end", {}, { hasPendingMessages: () => pending });
    pending = true;
    stopDeferred.resolve({ decision: "block", reason: "[hx-handoff] 已有排队消息" });
    await endPromise;

    expect(sent).toEqual([]);
  });

  it("异步 pi.sendMessage 在 session_switch 后才 reject 时，不向新会话注入过期提醒", async () => {
    const sendStarted = createDeferred<boolean>();
    const sendRejection = createDeferred<Error>();
    const warnings: string[] = [];
    const { run } = createRecorder((event) =>
      event === "stop" ? { decision: "block", reason: "[hx-handoff] 旧会话提醒" } : {},
    );
    const { api, fire } = createFakePi({
      sendImpl: async () => {
        sendStarted.resolve(true);
        throw await sendRejection.promise;
      },
    });
    createHxExtension({
      run,
      cwd: "/repo",
      env: {},
      warn: (msg) => warnings.push(msg),
      resolveRoot: () => null,
    })(api);

    await fire("before_agent_start");
    const endPromise = fire("agent_end");
    await sendStarted.promise;
    await fire("session_switch", {}, { cwd: "/repo-new" });
    sendRejection.resolve(new Error("closed"));
    await endPromise;

    expect(warnings.some((w) => w.includes("closed"))).toBe(true);
    expect(await fire("before_agent_start")).toBeUndefined();
  });

  it("PI_SUBAGENT=1 子代理下 agent_end 透传子代理标记放行，但 tool_call 守卫仍拦截", async () => {
    const { run, calls } = createRecorder((event, payload) => {
      if (event === "stop") {
        return payload.isSubagent === true ? {} : { decision: "block", reason: "main only" };
      }
      if (event === "pre_tool" && payload.toolName === "bash") {
        return { block: true, reason: "[secrets-shell] 禁止读取密钥" };
      }
      return {};
    });
    const { api, sent, fire } = createFakePi();
    createHxExtension({ run, cwd: "/repo", env: { PI_SUBAGENT: "1" }, resolveRoot: () => null })(api);

    await fire("before_agent_start");
    await fire("agent_end");
    expect(sent).toEqual([]);
    expect(calls.find((c) => c.event === "stop")?.payload.isSubagent).toBe(true);

    const blocked = await fire("tool_call", { toolName: "bash", input: { command: "cat .env" } });
    expect(blocked).toEqual({ block: true, reason: "[secrets-shell] 禁止读取密钥" });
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
  it("优先探测 PYTHON 环境变量，首候选 reject 仍回退 python/python3，全失败返回 null 且缓存结果", async () => {
    const probed: string[] = [];
    const resolver = createPythonResolver(async (cand) => {
      probed.push(cand);
      if (cand === "custom-py") {
        throw new Error("bad env python");
      }
      return cand === "python3";
    }, { PYTHON: "custom-py" });

    const [a, b] = await Promise.all([resolver(), resolver()]);
    expect(a).toBe("python3");
    expect(b).toBe("python3");
    expect(probed).toEqual(["custom-py", "python", "python3"]);

    const allFailProbed: string[] = [];
    const missing = createPythonResolver(async (cand) => {
      allFailProbed.push(cand);
      return false;
    }, {});
    expect(await missing()).toBeNull();
    expect(await missing()).toBeNull();
    expect(allFailProbed).toEqual(["python", "python3"]);
  });

  it("createRunHook 遇到找不到仓库根、缺失/异常 python、spawn 拒绝或非法输出时 fail-open 并去重告警", async () => {
    const rootLines: string[] = [];
    let spawnCalled = false;
    const noRoot = createRunHook({
      root: null,
      python: async () => "python",
      spawn: async () => {
        spawnCalled = true;
        return { status: 0, stdout: "{}" };
      },
      warn: createWarner((line) => rootLines.push(line)),
      resolveRoot: () => null,
    });
    expect(await noRoot("pre_tool", { cwd: "/outside" })).toEqual({});
    expect(await noRoot("pre_tool", { cwd: "/outside" })).toEqual({});
    expect(spawnCalled).toBe(false);
    expect(rootLines).toHaveLength(1);
    expect(rootLines[0]).toContain("hook.py");

    const lines: string[] = [];
    const warn = createWarner((line) => lines.push(line));
    const noPy = createRunHook({ root: "/repo", python: async () => null, warn, resolveRoot: () => "/repo" });
    expect(await noPy("pre_tool", {})).toEqual({});
    expect(await noPy("pre_tool", {})).toEqual({});
    expect(lines).toHaveLength(1);

    const rejectLines: string[] = [];
    const rejectWarn = createWarner((line) => rejectLines.push(line));
    const pyReject = createRunHook({
      root: "/repo",
      python: async () => {
        throw new Error("probe crash");
      },
      warn: rejectWarn,
      resolveRoot: () => "/repo",
    });
    expect(await pyReject("pre_tool", {})).toEqual({});
    expect(await pyReject("pre_tool", {})).toEqual({});
    const spawnReject = createRunHook({
      root: "/repo",
      python: async () => "python",
      spawn: async () => {
        throw new Error("spawn crash");
      },
      warn: rejectWarn,
      resolveRoot: () => "/repo",
    });
    expect(await spawnReject("pre_tool", {})).toEqual({});
    expect(await spawnReject("pre_tool", {})).toEqual({});
    expect(rejectLines).toHaveLength(2);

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

  it("createRunHook 按 payload.cwd 动态定位 worktree 并透传 --cli pi 参数", async () => {
    const seen: Array<{ args: string[]; cwd: string }> = [];
    const run = createRunHook({
      root: "/repo-main",
      python: async () => "python3",
      spawn: async (_cmd, args, _input, cwd) => {
        seen.push({ args, cwd });
        return { status: 0, stdout: JSON.stringify({ block: true, reason: "denied" }) };
      },
      resolveRoot: (dir) => (dir.startsWith("/repo-wt") ? "/repo-wt" : null),
    });
    expect(await run("pre_tool", { cwd: "/repo-wt/src" })).toEqual({ block: true, reason: "denied" });
    expect(seen[0]?.cwd).toBe("/repo-wt");
    expect(seen[0]?.args).toEqual([join("/repo-wt", "harness", "hooks", "hook.py"), "--cli", "pi", "--event", "pre_tool"]);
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

    // 含空字节的命令会令 child_process.spawn 同步抛 TypeError，必须被捕获并转成 error 字段
    const syncThrow = await runAsyncSpawn("bad\0cmd", [], "", process.cwd(), 2_000);
    expect(syncThrow.error).toBeDefined();
    expect(syncThrow.status).toBeNull();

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

    // 子代理环境（PI_SUBAGENT=1）端到端验证：跳过简报与 Stop，但 tool_call 仍拦截
    const subPi = createFakePi();
    const repoRoot = findRepoRoot(process.cwd());
    createHxExtension({ run: createRunHook({ root: repoRoot }), cwd: repoRoot, env: { PI_SUBAGENT: "1" } })(subPi.api);
    await subPi.fire("session_start", {}, { cwd: repoRoot });
    expect(await subPi.fire("before_agent_start")).toBeUndefined();
    await subPi.fire("agent_end", {}, { cwd: repoRoot });
    expect(subPi.sent).toEqual([]);
    expect(await subPi.fire("tool_call", { toolName: "bash", input: { command: "cat .env" } })).toMatchObject({
      block: true,
    });
    // Windows 并行跑全量 vitest 时 4 次真实 Python 子进程启动易超默认 5s 超时，显式放宽本用例时限。
  }, 15_000);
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

describe("pi 扩展单测 AST 守卫：禁止条件注册跳过用例", () => {
  it("真仓断言：.pi/ 全部单测文件均无条件注册跳过用例", async () => {
    const { readdirSync } = await import("node:fs");
    const { findDisallowedConditionalTests } = await import("../../../src/test/conditional-test-guard");
    expect(findDisallowedConditionalTests(".pi/bad.test.ts", 'if (false) { it("x", () => {}); }').length).toBe(1);

    const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
    const piDir = resolve(repoRoot, ".pi");
    const piTests: string[] = [];
    const walk = (dir: string): void => {
      for (const entry of readdirSync(dir, { withFileTypes: true })) {
        const abs = resolve(dir, entry.name);
        if (entry.isDirectory()) {
          walk(abs);
        } else if (entry.name.endsWith(".test.ts")) {
          piTests.push(abs);
        }
      }
    };
    walk(piDir);
    expect(piTests.length).toBeGreaterThan(0);

    const violations: string[] = [];
    for (const abs of piTests.sort()) {
      const rel = abs.slice(repoRoot.length + 1).replace(/\\/g, "/");
      violations.push(...findDisallowedConditionalTests(rel, readFileSync(abs, "utf-8")));
    }
    expect(violations).toEqual([]);
  });
});
