import { describe, expect, it, vi } from "vitest";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import {
  CMD_TOOLS,
  PATH_TOOLS,
  createHxExtension,
  createPythonResolver,
  createRunHook,
  findRepoRoot,
  type HookEvent,
  type HookResult,
  type PiApi,
  type Payload,
} from "./index";

type Handler = (event: Record<string, unknown>, ctx?: { cwd?: unknown }) => unknown;

function createPi() {
  const handlers: Record<string, Handler[]> = {};
  const api: PiApi = {
    on(event: string, handler: Handler) {
      (handlers[event] ??= []).push(handler);
      return () => {};
    },
  };
  const fire = (event: string, payload: Record<string, unknown> = {}, ctx?: { cwd?: unknown }): unknown =>
    (handlers[event] ?? []).map((handler) => handler(payload, ctx))[0];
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
  it("首轮不结算交接，第二轮用上一轮起点（而不是本轮起点）结算", () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date(1_700_000_000_000));
    const { run, calls } = createRecorder(() => ({}));
    const { api, fire } = createPi();
    createHxExtension({ run, cwd: "/repo" })(api);

    fire("before_agent_start");
    expect(calls.map((call) => call.event)).toEqual([]);

    vi.advanceTimersByTime(60_000);
    fire("before_agent_start");
    const stop = calls.find((call) => call.event === "stop");
    expect(stop).toBeDefined();
    expect(stop?.payload.cwd).toBe("/repo");
    // 锁死数值：上一轮起点是 1_700_000_000，若实现改用“本轮刚更新的时间”，这里会变成 +60
    expect(stop?.payload.turnStartedAt).toBe(1_700_000_000);
    vi.useRealTimers();
  });

  it("结算后才更新起点：连续两轮的 stop 载荷分别对应各自的上一轮起点", () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date(1_700_000_000_000));
    const { run, calls } = createRecorder(() => ({}));
    const { api, fire } = createPi();
    createHxExtension({ run, cwd: "/repo" })(api);

    fire("before_agent_start");
    vi.advanceTimersByTime(10_000);
    fire("before_agent_start");
    vi.advanceTimersByTime(10_000);
    fire("before_agent_start");
    expect(calls.filter((call) => call.event === "stop").map((call) => call.payload.turnStartedAt))
      .toEqual([1_700_000_000, 1_700_000_010]);
    vi.useRealTimers();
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

  it("新会话重置结算状态，不会结算上一会话的回合", () => {
    const { run, calls } = createRecorder(() => ({}));
    const { api, fire } = createPi();
    createHxExtension({ run, cwd: "/repo" })(api);
    fire("before_agent_start");
    fire("session_start");
    fire("before_agent_start");
    expect(calls.filter((call) => call.event === "stop")).toHaveLength(0);
  });

  it("会话自带 cwd 指向 worktree 时以它为准；找不到仓库时保留原 cwd", () => {
    const { run, calls } = createRecorder(() => ({}));
    const { api, fire } = createPi();
    createHxExtension({ run, cwd: "/repo" })(api);
    fire("session_start", {}, { cwd: process.cwd() });
    expect(calls[0]?.payload.cwd).toBe(findRepoRoot(process.cwd()));
    fire("session_start", {}, { cwd: "/nonexistent-dir-for-hx" });
    expect(calls[1]?.payload.cwd).toBe(findRepoRoot(process.cwd()));
  });

  it("stop 结算带上子代理标识，避免往子代理上下文塞作者交接提醒", () => {
    const { run, calls } = createRecorder(() => ({}));
    const { api, fire } = createPi();
    createHxExtension({ run, cwd: "/repo" })(api);
    fire("before_agent_start");
    fire("before_agent_start", { isSubagent: true });
    const stop = calls.find((call) => call.event === "stop");
    expect(stop?.payload.isSubagent).toBe(true);
  });
});

describe("createHxExtension 工具拦截", () => {
  it("{block: true} 转成 pi 的阻断结果，其余放行", () => {
    const { run, calls } = createRecorder((_event, payload) =>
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

  it("PYTHON 环境变量优先作为第一个候选", () => {
    vi.stubEnv("PYTHON", "/opt/py");
    const probe = vi.fn((candidate: string) => candidate === "/opt/py");
    expect(createPythonResolver(probe)()).toBe("/opt/py");
    expect(probe.mock.calls.map(([name]) => name)).toEqual(["/opt/py"]);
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

  it("非零退出、非 JSON、非对象 JSON 都放行并各告警一次", () => {
    const write = vi.spyOn(process.stderr, "write").mockImplementation(() => true);
    const cases = [
      { status: 1, stdout: "", stderr: "boom" },
      { status: 0, stdout: "not-json" },
      { status: 0, stdout: "[1,2]" },
    ];
    for (const [index, result] of cases.entries()) {
      const run = createRunHook(`/repo-${String(index)}`, () => "python", () => result);
      expect(run("pre_tool", {})).toEqual({});
    }
    expect(write).toHaveBeenCalledTimes(3);
    for (const call of write.mock.calls) {
      expect(String(call[0])).toContain("[hx]");
    }
    write.mockRestore();
  });

  it("同一条失败告警不重复刷屏", () => {
    const write = vi.spyOn(process.stderr, "write").mockImplementation(() => true);
    const run = createRunHook("/repo-dedupe", () => "python", () => ({ status: 1, stderr: "same" }));
    run("pre_tool", {});
    run("pre_tool", {});
    expect(write).toHaveBeenCalledTimes(1);
    write.mockRestore();
  });

  it("正常输出按对象解析，block 透传", () => {
    const run = createRunHook("/repo-ok", () => "python",
                              () => ({ status: 0, stdout: JSON.stringify({ block: true, reason: "x" }) }));
    expect(run("pre_tool", {})).toEqual({ block: true, reason: "x" });
  });

  it("能从子目录向上找到仓库根，找不到时返回 null", () => {
    const root = findRepoRoot(process.cwd());
    expect(root).not.toBeNull();
    expect(findRepoRoot(String(root))).toBe(root);
    expect(findRepoRoot("/nonexistent-dir-for-hx")).toBeNull();
  });
});

/**
 * 取出 hook.py 里 HOST_TOOLS["pi"] 的两个工具集合。
 * 锚定在 `HOST_TOOLS = {` 字典块上按括号配对解析，而不是对整份源码跑一条格式敏感的正则：
 * 换个换行或加个注释就会失效的正则等于没有守卫。
 */
export function parseHostTools(source: string): { readTools: string[]; cmdTools: string[] } {
  // 注释里可能出现同形文本，先逐行去掉 `#` 之后的内容（工具名里不含 `#`）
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
  // 取到下一个宿主条目为止：多扫一个条目就会把别人的集合也算进来
  const piBlock = block.slice(entries[piIndex]?.index ?? 0, entries[piIndex + 1]?.index ?? block.length);
  const sets = [...piBlock.matchAll(/frozenset\(\{([^}]*)\}\)/g)].map((m) => m[1] ?? "");
  expect(sets, "HOST_TOOLS['pi'] 应恰好是 (读取类, 命令类) 两个 frozenset").toHaveLength(2);
  const names = (raw: string): string[] =>
    raw.split(",").map((item) => item.trim().replace(/"/g, "")).filter((item) => item !== "").sort();
  return { readTools: names(sets[0] ?? ""), cmdTools: names(sets[1] ?? "") };
}

describe("与 hook.py 的工具名对齐", () => {
  // 相对本文件定位：vitest 从仓库根跑、从子目录跑、在 worktree 里跑都指向同一份 hook.py
  const HOOK_PY = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..", "..", "harness", "hooks", "hook.py");

  it("扩展认识的命令/路径工具名与 HOST_TOOLS['pi'] 完全一致", () => {
    const parsed = parseHostTools(readFileSync(HOOK_PY, "utf-8"));
    expect(parsed.readTools).toEqual([...PATH_TOOLS].sort());
    expect(parsed.cmdTools).toEqual([...CMD_TOOLS].sort());
  });

  it("解析器不看格式：集合换行、注释里的同形文本都不影响结果", () => {
    const source = [
      "# HOST_TOOLS = {",
      "#   \"pi\": (frozenset({\"bogus\"}), frozenset({\"bogus\"})),",
      "# }",
      "HOST_TOOLS = {",
      "    \"claude\": (frozenset({\"Read\"}), frozenset({\"Bash\"})),",
      "    \"pi\": (",
      "        frozenset({",
      "            \"read\",",
      "            \"grep\",",
      "        }),",
      "        frozenset({\"bash\"}),",
      "    ),",
      "}",
    ].join("\n");
    expect(parseHostTools(source)).toEqual({ readTools: ["grep", "read"], cmdTools: ["bash"] });
  });

  it("结构变了就报错，不静默返回空集合", () => {
    expect(() => parseHostTools("OTHER = {}\n")).toThrow(/HOST_TOOLS/);
    expect(() => parseHostTools("HOST_TOOLS = {\n  \"pi\": (frozenset({\"read\"}), frozenset({\"bash\"})),\n"))
      .toThrow(/闭合/);
    const single = "HOST_TOOLS = {\n  \"pi\": (frozenset({\"read\"}),),\n}";
    expect(() => parseHostTools(single)).toThrow(/两个 frozenset/);
  });
});
