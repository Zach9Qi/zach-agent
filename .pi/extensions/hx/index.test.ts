import { describe, expect, it, vi } from "vitest";

import {
  createHxExtension,
  createPythonResolver,
  createRunHook,
  findRepoRoot,
  type HookEvent,
  type HookResult,
  type PiApi,
  type Payload,
} from "./index";

type Handler = (event: Record<string, unknown>) => unknown;

function createPi() {
  const handlers: Record<string, Handler[]> = {};
  const api: PiApi = {
    on(event: string, handler: Handler) {
      (handlers[event] ??= []).push(handler);
      return () => {};
    },
  };
  const fire = (event: string, payload: Record<string, unknown> = {}): unknown =>
    (handlers[event] ?? []).map((handler) => handler(payload))[0];
  return { api, handlers, fire };
}

function createRecorder(result: (event: HookEvent, payload: Payload) => HookResult) {
  const calls: Array<{ event: HookEvent; payload: Payload }> = [];
  const run = (event: HookEvent, payload: Payload): HookResult => {
    calls.push({ event, payload });
    return result(event, payload);
  };
  return { run, calls };
}

function injected(result: unknown): string | null {
  if (result === undefined || result === null || typeof result !== "object") {
    return null;
  }
  const message = (result as { message?: { content?: unknown } }).message;
  return typeof message?.content === "string" ? message.content : null;
}

describe("createHxExtension 结算时机", () => {
  it("首轮不结算交接，只在第二轮用上一轮起点结算", () => {
    const { run, calls } = createRecorder(() => ({}));
    const { api, fire } = createPi();
    createHxExtension({ run, cwd: "/repo" })(api);

    fire("before_agent_start");
    expect(calls.map((call) => call.event)).toEqual([]);

    const before = Date.now() / 1000;
    fire("before_agent_start");
    const stop = calls.find((call) => call.event === "stop");
    expect(stop).toBeDefined();
    expect(stop?.payload.cwd).toBe("/repo");
    expect(typeof stop?.payload.turnStartedAt).toBe("number");
    // 用的是上一轮起点，不是本轮刚更新的时间
    expect(stop?.payload.turnStartedAt as number).toBeLessThanOrEqual(before);
  });

  it("hook 返回空对象时不注入任何消息", () => {
    const { run } = createRecorder(() => ({}));
    const { api, fire } = createPi();
    createHxExtension({ run, cwd: "/repo" })(api);
    expect(fire("before_agent_start")).toBeUndefined();
  });

  it("交接提醒与简报各注入一次，之后不再重复", () => {
    let stopReturns = 0;
    const { run } = createRecorder((event) => {
      if (event === "session_start") {
        return { brief: "简报正文" };
      }
      stopReturns += 1;
      return stopReturns === 1 ? { reminder: "交接过期" } : {};
    });
    const { api, fire } = createPi();
    createHxExtension({ run, cwd: "/repo" })(api);

    fire("session_start");
    const first = injected(fire("before_agent_start"));
    expect(first).toBe("简报正文");

    const second = injected(fire("before_agent_start"));
    expect(second).toBe("交接过期");

    expect(injected(fire("before_agent_start"))).toBeNull();
  });

  it("子代理标识原样透传给 session_start", () => {
    const { run, calls } = createRecorder(() => ({}));
    const { api, fire } = createPi();
    createHxExtension({ run, cwd: "/repo" })(api);
    fire("session_start", { isSubagent: true, parentSessionId: "s1", unrelated: "x" });
    expect(calls[0]?.payload).toEqual({ cwd: "/repo", isSubagent: true, parentSessionId: "s1" });
  });
});

describe("createHxExtension 工具拦截", () => {
  it("{block: true} 转成 pi 的阻断结果，其余放行", () => {
    const { run, calls } = createRecorder((event, payload) =>
      payload.toolName === "bash" && (payload.input as Payload).command === "cat .env"
        ? { block: true, reason: "禁止读取密钥文件" }
        : {},
    );
    const { api, fire } = createPi();
    createHxExtension({ run, cwd: "/repo" })(api);

    expect(fire("tool_call", { toolName: "bash", toolCallId: "c1", input: { command: "cat .env" } }))
      .toEqual({ block: true, reason: "禁止读取密钥文件" });
    expect(fire("tool_call", { toolName: "bash", input: { command: "git status" } })).toBeUndefined();
    expect(calls[0]?.payload).toEqual({ cwd: "/repo", toolName: "bash", toolCallId: "c1", input: { command: "cat .env" } });
  });

  it("缺失 toolName 不调用 hook；args 作为 input 的回退", () => {
    const { run, calls } = createRecorder(() => ({}));
    const { api, fire } = createPi();
    createHxExtension({ run, cwd: "/repo" })(api);
    expect(fire("tool_call", {})).toBeUndefined();
    expect(calls).toHaveLength(0);
    fire("tool_call", { toolName: "read", args: { path: ".env" } });
    expect(calls[0]?.payload.input).toEqual({ path: ".env" });
  });

  it("block 不为 true 的返回值一律不阻断", () => {
    const { run } = createRecorder(() => ({ block: false, reason: "不该生效" }));
    const { api, fire } = createPi();
    createHxExtension({ run, cwd: "/repo" })(api);
    expect(fire("tool_call", { toolName: "bash", input: { command: "x" } })).toBeUndefined();
  });
});

describe("解释器解析与失败告警", () => {
  it("依次尝试 PYTHON、python、python3，并缓存命中项", () => {
    vi.stubEnv("PYTHON", "");
    const probe = vi.fn((candidate: string) => candidate === "python3");
    const python = createPythonResolver(probe);
    expect(python()).toBe("python3");
    expect(python()).toBe("python3");
    expect(probe.mock.calls.map(([name]) => name)).toEqual(["python", "python3"]);
    vi.unstubAllEnvs();
  });

  it("一个解释器都没有时返回 null", () => {
    expect(createPythonResolver(() => false)()).toBeNull();
  });

  it("找不到解释器时放行并往 stderr 告警一次", () => {
    const write = vi.spyOn(process.stderr, "write").mockImplementation(() => true);
    const run = createRunHook("/repo", () => null);
    expect(run("pre_tool", { toolName: "bash", input: { command: "cat .env" } })).toEqual({});
    expect(write).toHaveBeenCalledTimes(1);
    expect(String(write.mock.calls[0]?.[0])).toContain("python");
    write.mockRestore();
  });

  it("能从子目录向上找到仓库根，找不到时返回 null", () => {
    const root = findRepoRoot(process.cwd());
    expect(root).not.toBeNull();
    expect(findRepoRoot(String(root))).toBe(root);
    expect(findRepoRoot("/nonexistent-dir-for-hx")).toBeNull();
  });
});
