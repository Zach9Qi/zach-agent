import { describe, expect, it } from "vitest";

import type { ChatStreamEvent, TimelineStep, TraceStepDto } from "@/types/chat";

import {
  applyStepEvent,
  buildTimelineRows,
  closeRunningSteps,
  describeRunningAction,
  describeToolTarget,
  formatDuration,
  formatStepSummary,
  formatTokens,
  formatToolOutput,
  LIVE_OUTPUT_MAX_CODE_UNITS,
  liveStepId,
  stripLiveOutput,
} from "./trace-steps";

function reduce(events: ChatStreamEvent[], runId = "run-1"): TimelineStep[] {
  return events.reduce<TimelineStep[]>((steps, event) => applyStepEvent(steps, runId, event), []);
}

const TOOL_RUN: ChatStreamEvent[] = [
  { type: "run_started" },
  { type: "step_started", stepIndex: 0 },
  { type: "thinking_delta", stepIndex: 0, blockIndex: 0, delta: "先读" },
  { type: "thinking_delta", stepIndex: 0, blockIndex: 0, delta: " README" },
  { type: "redacted_thinking", stepIndex: 0, blockIndex: 1 },
  {
    type: "tool_call_started",
    stepIndex: 0,
    toolUseId: "tu-1",
    toolName: "read_file",
    arguments: { path: "README.md", api_key: "[REDACTED]" },
  },
  {
    type: "tool_call_started",
    stepIndex: 0,
    toolUseId: "tu-2",
    toolName: "run_cmd",
    arguments: { cmd: "env" },
  },
  {
    type: "tool_call_finished",
    stepIndex: 0,
    toolUseId: "tu-1",
    toolName: "read_file",
    output: { content: [{ type: "text", text: "# 标题" }], isError: false },
    durationMs: 12,
  },
];

describe("applyStepEvent 实时归并", () => {
  it("按 run_id 与 step_index 生成与落盘 Trace 同构的步骤 id，并累积推理、加密标志与多个工具", () => {
    const steps = reduce(TOOL_RUN);

    expect(steps).toHaveLength(1);
    const step = steps[0];
    expect(step?.id).toBe("run-1:step:0");
    expect(step?.id).toBe(liveStepId("run-1", 0));
    expect(step?.status).toBe("running");
    expect(step?.thinkingText).toBe("先读 README");
    expect(step?.hasRedactedThinking).toBe(true);
    expect(step?.toolCalls.map((call) => [call.toolUseId, call.status])).toEqual([
      ["tu-1", "completed"],
      ["tu-2", "running"],
    ]);
    // tool_call_finished 不携带入参，必须保留 started 时的脱敏入参。
    expect(step?.toolCalls[0]?.arguments).toEqual({ path: "README.md", api_key: "[REDACTED]" });
    expect(step?.toolCalls[0]?.durationMs).toBe(12);
    expect(describeRunningAction(steps)).toBe("正在执行 run_cmd env");
  });

  it("step_finished 写入耗时、用量、停止原因与模型并置为 completed；工具输出 isError 映射为 error", () => {
    const steps = reduce([
      ...TOOL_RUN,
      {
        type: "tool_call_finished",
        stepIndex: 0,
        toolUseId: "tu-2",
        toolName: "run_cmd",
        output: { content: [{ type: "text", text: "TOKEN=[REDACTED]" }], isError: true },
        durationMs: 30,
      },
      {
        type: "step_finished",
        stepIndex: 0,
        durationMs: 1500,
        usage: { inputTokens: 100, outputTokens: 20 },
        stopReason: { kind: "tool_use" },
        model: "claude-sonnet-4-5",
      },
      { type: "text_delta", stepIndex: 1, blockIndex: 0, delta: "完成" },
    ]);

    expect(steps.map((step) => [step.id, step.status])).toEqual([
      ["run-1:step:0", "completed"],
      ["run-1:step:1", "running"],
    ]);
    expect(steps[0]).toMatchObject({
      durationMs: 1500,
      usage: { inputTokens: 100, outputTokens: 20 },
      stopReason: { kind: "tool_use" },
      model: "claude-sonnet-4-5",
    });
    expect(steps[0]?.toolCalls[1]?.status).toBe("error");
    expect(describeRunningAction(steps)).toBeNull();
  });

  it("与步骤无关的事件不改变内容，且不原地修改入参数组", () => {
    const before = reduce(TOOL_RUN);
    const snapshot = JSON.stringify(before);
    const after = applyStepEvent(before, "run-1", {
      type: "run_finished",
      outcome: "completed",
      usage: { inputTokens: 1, outputTokens: 1 },
    });
    expect(after).toEqual(before);
    applyStepEvent(before, "run-1", { type: "step_started", stepIndex: 1 });
    expect(JSON.stringify(before)).toBe(snapshot);
  });
});

describe("closeRunningSteps 收口", () => {
  it("取消时 running 步变 cancelled、running 工具变 cancelled 且不补出参，已结束的保持不变", () => {
    const closed = closeRunningSteps(reduce(TOOL_RUN), "cancelled");
    expect(closed[0]?.status).toBe("cancelled");
    expect(closed[0]?.toolCalls.map((call) => call.status)).toEqual(["completed", "cancelled"]);
    // 未收到 tool_call_finished 的工具出参保持 undefined：状态由 status 表达，出参只承载真实返回。
    expect(closed[0]?.toolCalls[1]?.output).toBeUndefined();
    expect(closed[0]?.error).toBeUndefined();
    expect(closed.some((step) => step.status === "running")).toBe(false);
    // 已完成的工具不受影响，出参原样保留。
    expect(closed[0]?.toolCalls[0]?.output?.content).toEqual([{ type: "text", text: "# 标题" }]);
  });

  it("失败时 running 工具变 error 并写入运行错误，工具行据此显示失败原因而非中止文案", () => {
    const closed = closeRunningSteps(reduce(TOOL_RUN), "failed", "磁盘只读");
    const step = closed[0] as TraceStepDto;
    expect(step.status).toBe("failed");
    expect(step.toolCalls[1]?.status).toBe("error");
    expect(step.toolCalls[1]?.output).toEqual({
      content: [{ type: "text", text: "磁盘只读" }],
      isError: true,
    });
    expect(step.toolCalls[1]?.status).not.toBe("cancelled");
    // 已有出参的工具不被覆盖。
    expect(step.toolCalls[0]?.output?.content).toEqual([{ type: "text", text: "# 标题" }]);
  });

  it("取消收口只改 running 工具：已结束的 error 工具保持 error，不再按位置推断中止", () => {
    const step: TraceStepDto = {
      id: "s",
      stepIndex: 0,
      toolCalls: [
        { toolUseId: "a", toolName: "run_cmd", arguments: {}, status: "error" },
        { toolUseId: "b", toolName: "run_cmd", arguments: {}, status: "error" },
      ],
      status: "running",
    };
    const closed = closeRunningSteps([step], "cancelled")[0] as TraceStepDto;
    expect(closed.status).toBe("cancelled");
    expect(closed.toolCalls.map((call) => call.status)).toEqual(["error", "error"]);
    expect(closed.toolCalls[1]?.output).toBeUndefined();
  });

  it("失败时 running 步变 failed 并带上运行错误文案，不覆盖步骤已有错误", () => {
    const closed = closeRunningSteps(
      reduce([{ type: "step_started", stepIndex: 0 }]),
      "failed",
      "上游拒绝",
    );
    expect(closed[0]).toMatchObject({ status: "failed", error: "上游拒绝" });

    const kept = closeRunningSteps(
      [{ id: "s", stepIndex: 0, toolCalls: [], status: "running", error: "原始错误" }],
      "failed",
      "运行错误",
    );
    expect(kept[0]?.error).toBe("原始错误");
  });

  it("正常完成与步数上限把残留 running 闭合为 completed", () => {
    for (const outcome of ["completed", "max_steps_exceeded"] as const) {
      const closed = closeRunningSteps(reduce(TOOL_RUN), outcome);
      expect(closed[0]?.status).toBe("completed");
      expect(closed[0]?.toolCalls.every((call) => call.status === "completed")).toBe(true);
    }
  });
});

describe("胶囊文案与格式化", () => {
  it("运行态胶囊对内置工具使用注册表文案，未知工具保持“正在执行 名称 目标”", () => {
    const running = (toolName: string, args: unknown): TraceStepDto[] => [
      { id: "r", stepIndex: 0, toolCalls: [{ toolUseId: "t", toolName, arguments: args, status: "running" }], status: "running" },
    ];
    expect(describeRunningAction(running("terminal_exec", { command: "cargo test\n--all", cwd: "crates" }))).toBe(
      "正在运行 cargo test",
    );
    expect(describeRunningAction(running("file_read", { path: "src/main.tsx", offset: 5 }))).toBe(
      "正在读取 src/main.tsx",
    );
    expect(describeRunningAction(running("file_list", { path: "." }))).toBe("正在列出 工作区根目录");
    expect(describeRunningAction(running("grep", { pattern: "unwrap" }))).toBe("正在执行 grep unwrap");
  });

  const steps: TraceStepDto[] = [
    {
      id: "a",
      stepIndex: 0,
      durationMs: 1500,
      usage: { inputTokens: 900, outputTokens: 300 },
      toolCalls: [],
      status: "completed",
    },
    {
      id: "b",
      stepIndex: 1,
      durationMs: 1700,
      usage: { inputTokens: 150, outputTokens: 50 },
      toolCalls: [],
      status: "completed",
    },
  ];

  it("完成态输出“已完成 N 步 · X.Xs · Y tokens”，优先使用消息级用量", () => {
    expect(formatStepSummary(steps, "completed")).toBe("已完成 2 步 · 3.2s · 1.4k tokens");
    expect(formatStepSummary(steps, "completed", { inputTokens: 10, outputTokens: 5 })).toBe(
      "已完成 2 步 · 3.2s · 15 tokens",
    );
  });

  it("非完成终态使用对应前缀，旧会话兜底步骤缺耗时与用量时省略对应段", () => {
    expect(formatStepSummary(steps, "cancelled")).toMatch(/^已停止 2 步/);
    expect(formatStepSummary(steps, "failed")).toMatch(/^未完成 2 步/);
    expect(formatStepSummary(steps, "max_steps_exceeded")).toMatch(/^已达步数上限 2 步/);
    expect(
      formatStepSummary([{ id: "x:step", stepIndex: 0, toolCalls: [], status: "completed" }], undefined),
    ).toBe("已完成 1 步");
  });

  it("耗时、Token 与工具目标、出参格式化", () => {
    expect(formatDuration(42)).toBe("42ms");
    expect(formatDuration(1234)).toBe("1.2s");
    expect(formatTokens(999)).toBe("999 tokens");
    expect(formatTokens(1400)).toBe("1.4k tokens");
    expect(describeToolTarget({ api_key: "[REDACTED]", path: "README.md" })).toBe("README.md");
    expect(describeToolTarget(["x"])).toBe("");
    expect(describeToolTarget(null)).toBe("");
    expect(
      formatToolOutput({
        content: [
          { type: "text", text: "TOKEN=[REDACTED]" },
          { type: "image", source: { type: "url", url: "https://[REDACTED]@img.example.com/a.png" } },
          { type: "image", source: { type: "base64", mediaType: "image/png", data: "AAAA" } },
        ],
        isError: true,
      }),
    ).toBe("TOKEN=[REDACTED]\n[图片] https://[REDACTED]@img.example.com/a.png\n[图片 image/png]");
  });
});

describe("buildTimelineRows 子行投影", () => {
  it("推理行、每工具独立一行，失败或中止且无承接工具行时补状态行", () => {
    const rows = buildTimelineRows([
      {
        id: "s0",
        stepIndex: 0,
        thinkingText: "想一想",
        toolCalls: [
          { toolUseId: "t1", toolName: "read_file", arguments: {}, status: "completed" },
          { toolUseId: "t2", toolName: "grep", arguments: {}, status: "completed" },
        ],
        status: "completed",
      },
      { id: "s1", stepIndex: 1, toolCalls: [], status: "completed" },
      { id: "s2", stepIndex: 2, hasRedactedThinking: true, toolCalls: [], status: "failed", error: "x" },
      {
        id: "s3",
        stepIndex: 3,
        toolCalls: [{ toolUseId: "t3", toolName: "run_cmd", arguments: {}, status: "error" }],
        status: "cancelled",
      },
    ]);
    // 误判场景 (a)：取消步里的 error 工具是真实报错，不承接中止，另补中性中止行。
    expect(rows.map((row) => row.key)).toEqual([
      "s0:reasoning",
      "s0:tool:t1",
      "s0:tool:t2",
      "s1:model",
      "s2:reasoning",
      "s2:abnormal",
      "s3:tool:t3",
      "s3:abnormal",
    ]);
  });

  it("按步骤状态区分承接者：失败步由 error 工具承接，取消步由 cancelled 工具承接", () => {
    const rows = buildTimelineRows([
      {
        id: "f",
        stepIndex: 0,
        toolCalls: [{ toolUseId: "e", toolName: "run_cmd", arguments: {}, status: "error" }],
        status: "failed",
      },
      {
        id: "c",
        stepIndex: 1,
        toolCalls: [
          { toolUseId: "e2", toolName: "run_cmd", arguments: {}, status: "error" },
          { toolUseId: "x", toolName: "run_cmd", arguments: {}, status: "cancelled" },
        ],
        status: "cancelled",
      },
      {
        id: "f2",
        stepIndex: 2,
        toolCalls: [{ toolUseId: "x2", toolName: "run_cmd", arguments: {}, status: "cancelled" }],
        status: "failed",
      },
    ]);
    expect(rows.map((row) => [row.key, row.kind])).toEqual([
      ["f:tool:e", "tool"],
      ["c:tool:e2", "tool"],
      ["c:tool:x", "tool"],
      ["f2:tool:x2", "tool"],
      ["f2:abnormal", "abnormal"],
    ]);
    expect(rows.filter((row) => row.kind === "abnormal")).toHaveLength(1);
  });
});

describe("tool_output_delta 实时输出归并、尾部 64 KiB 截断与生命周期", () => {
  it("按到达顺序追加双通道增量，tool_call_finished 时彻底删除 liveOutput", () => {
    const runningSteps = reduce([
      {
        type: "tool_call_started",
        stepIndex: 0,
        toolUseId: "tu-exec",
        toolName: "terminal_exec",
        arguments: { command: "cargo test" },
      },
      {
        type: "tool_output_delta",
        stepIndex: 0,
        toolUseId: "tu-exec",
        channel: "stdout",
        text: "running 2 tests\n",
      },
      {
        type: "tool_output_delta",
        stepIndex: 0,
        toolUseId: "tu-exec",
        channel: "stderr",
        text: "warning: unused\n",
      },
      {
        type: "tool_output_delta",
        stepIndex: 0,
        toolUseId: "tu-exec",
        channel: "stdout",
        text: "test result: ok\n",
      },
    ]);

    expect(runningSteps[0]?.toolCalls[0]?.liveOutput).toEqual({
      text: "running 2 tests\nwarning: unused\ntest result: ok\n",
      truncated: false,
    });

    const finished = applyStepEvent(runningSteps, "run-1", {
      type: "tool_call_finished",
      stepIndex: 0,
      toolUseId: "tu-exec",
      toolName: "terminal_exec",
      output: { content: [{ type: "text", text: "exit_code: 0\nstdout:\nok\n" }], isError: false },
      durationMs: 220,
    });
    const call = finished[0]?.toolCalls[0];
    expect(call?.status).toBe("completed");
    expect("liveOutput" in (call ?? {})).toBe(false);
    expect(call?.output?.content).toEqual([{ type: "text", text: "exit_code: 0\nstdout:\nok\n" }]);
  });

  it("累计超过 64 KiB 时只保留尾部 64 KiB 并置 truncated，不在 UTF-16 代理对中间截断", () => {
    // 构造 1 个前缀 ASCII + 32768 个 2 码元增补平面字符（U+1F600，共 65536 码元）+ 1 个结尾 ASCII：
    // 总长 65538 码元，start = 65538 - 65536 = 2 恰好落在第一个增补字符的低位代理（0xDE00）上。
    const pair = String.fromCodePoint(0x1f600);
    const half = pair.repeat(LIVE_OUTPUT_MAX_CODE_UNITS / 2);
    const steps = reduce([
      {
        type: "tool_call_started",
        stepIndex: 0,
        toolUseId: "tu-big",
        toolName: "terminal_exec",
        arguments: { command: "seq 1 10000" },
      },
      {
        type: "tool_output_delta",
        stepIndex: 0,
        toolUseId: "tu-big",
        channel: "stdout",
        text: `A${half}`,
      },
      {
        type: "tool_output_delta",
        stepIndex: 0,
        toolUseId: "tu-big",
        channel: "stdout",
        text: "Z",
      },
    ]);

    const live = steps[0]?.toolCalls[0]?.liveOutput;
    expect(live?.truncated).toBe(true);
    expect(live?.text.length).toBe(LIVE_OUTPUT_MAX_CODE_UNITS - 1);
    expect(live?.text.endsWith("Z")).toBe(true);
    // 首码元不得是低位代理（0xDC00..=0xDFFF），且首尾都不能出现孤立代理。
    const firstCode = live?.text.charCodeAt(0) ?? 0;
    expect(firstCode >= 0xdc00 && firstCode <= 0xdfff).toBe(false);
    expect(live?.text.startsWith(pair)).toBe(true);

    // 后续再追加短增量时 truncated 仍保持 true。
    const next = applyStepEvent(steps, "run-1", {
      type: "tool_output_delta",
      stepIndex: 0,
      toolUseId: "tu-big",
      channel: "stdout",
      text: "",
    });
    expect(next[0]?.toolCalls[0]?.liveOutput?.truncated).toBe(true);
  });

  it("closeRunningSteps 保留已收到的 liveOutput，stripLiveOutput 为历史回退剥离实时字段", () => {
    const runningSteps = reduce([
      {
        type: "tool_call_started",
        stepIndex: 0,
        toolUseId: "tu-stop",
        toolName: "terminal_exec",
        arguments: { command: "cargo build" },
      },
      {
        type: "tool_output_delta",
        stepIndex: 0,
        toolUseId: "tu-stop",
        channel: "stdout",
        text: "Compiling crate-a\n",
      },
    ]);

    const cancelled = closeRunningSteps(runningSteps, "cancelled");
    expect(cancelled[0]?.toolCalls[0]?.status).toBe("cancelled");
    expect(cancelled[0]?.toolCalls[0]?.liveOutput).toEqual({
      text: "Compiling crate-a\n",
      truncated: false,
    });

    const failed = closeRunningSteps(runningSteps, "failed", "连接中断");
    expect(failed[0]?.toolCalls[0]?.status).toBe("error");
    expect(failed[0]?.toolCalls[0]?.liveOutput).toEqual({
      text: "Compiling crate-a\n",
      truncated: false,
    });

    const stripped = stripLiveOutput(cancelled);
    expect("liveOutput" in (stripped[0]?.toolCalls[0] ?? {})).toBe(false);
  });
});
