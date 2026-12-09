// @vitest-environment node
import { describe, expect, it } from "vitest";

import type { ChatStreamEvent, TraceStepDto } from "@/types/ipc-chat";
import type { ApprovalCardItem, TimelineStep } from "@/types/ui-chat";

import {
  aggregateStepTokens,
  aggregateTurnTokens,
  applyStepEvent,
  assignApprovalsToSteps,
  buildStepRows,
  buildTimelineRows,
  closeRunningSteps,
  computeLiveElapsedMs,
  computeTokensPerSecond,
  computeTurnLiveElapsedMs,
  computeTurnOutputRate,
  describeRunningAction,
  describeToolTarget,
  formatCompactRate,
  formatCompactTokenCount,
  formatDirectionalTokens,
  formatDuration,
  formatLiveSeconds,
  formatStepHeader,
  formatStepMetrics,
  formatStepStatusLabel,
  formatStepSummary,
  formatTokenCount,
  formatTokenPair,
  formatTokensPerSecond,
  formatToolOutput,
  formatTurnRateTitle,
  hasTimelineCarryingChatError,
  isStepWaitingForFirstToken,
  joinStepTexts,
  LIVE_OUTPUT_MAX_CODE_UNITS,
  liveStepId,
  mergeTerminalSteps,
  resolveStreamingPhase,
  resolveTurnPresentation,
  stripLiveOutput,
  sumStepUsages,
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

  it("step_started 写入初始模型，model_finished 在工具运行前即时刷新上游模型与计时，step_finished 补齐总耗时", () => {
    const afterStart = reduce([
      { type: "step_started", stepIndex: 0, model: "router-auto" },
    ]);
    expect(afterStart[0]).toMatchObject({
      id: "run-1:step:0",
      status: "running",
      model: "router-auto",
    });

    const afterModel = reduce([
      { type: "step_started", stepIndex: 0, model: "router-auto" },
      {
        type: "model_finished",
        stepIndex: 0,
        model: "claude-sonnet-4-5-20250929",
        firstTokenMs: 320,
        modelDurationMs: 1200,
        usage: { inputTokens: 800, outputTokens: 160 },
        stopReason: { kind: "tool_use" },
      },
      {
        type: "tool_call_started",
        stepIndex: 0,
        toolUseId: "tu-9",
        toolName: "file_read",
        arguments: { path: "README.md" },
      },
    ]);
    expect(afterModel[0]).toMatchObject({
      status: "running",
      model: "claude-sonnet-4-5-20250929",
      firstTokenMs: 320,
      modelDurationMs: 1200,
      usage: { inputTokens: 800, outputTokens: 160 },
      stopReason: { kind: "tool_use" },
    });

    // model_finished 若省略 model 或为空白，保留 step_started 写入的模型名；firstTokenMs 省略时保持 undefined。
    const keepModel = reduce([
      { type: "step_started", stepIndex: 0, model: "gpt-4o-mini" },
      {
        type: "model_finished",
        stepIndex: 0,
        model: "   ",
        modelDurationMs: 400,
        usage: { inputTokens: 10, outputTokens: 0 },
      },
    ]);
    expect(keepModel[0]?.model).toBe("gpt-4o-mini");
    expect(keepModel[0]?.firstTokenMs).toBeUndefined();
    expect(keepModel[0]?.modelDurationMs).toBe(400);

    const finished = reduce([
      { type: "step_started", stepIndex: 0, model: "router-auto" },
      {
        type: "step_finished",
        stepIndex: 0,
        durationMs: 1600,
        firstTokenMs: 320,
        modelDurationMs: 1200,
        usage: { inputTokens: 800, outputTokens: 160 },
        stopReason: { kind: "end_turn" },
        model: "claude-sonnet-4-5-20250929",
      },
    ]);
    expect(finished[0]).toMatchObject({
      status: "completed",
      durationMs: 1600,
      firstTokenMs: 320,
      modelDurationMs: 1200,
      model: "claude-sonnet-4-5-20250929",
    });
  });

  it("与步骤无关的事件不改变内容，且不原地修改入参数组", () => {
    const before = reduce(TOOL_RUN);
    const snapshot = JSON.stringify(before);
    const after = applyStepEvent(before, "run-1", {
      type: "run_finished",
      outcome: "completed",
      usage: { inputTokens: 1, outputTokens: 1 },
      finishedAtMs: 1_733_100_030_000,
    });
    expect(
      applyStepEvent(before, "run-1", {
        type: "user_message_committed",
        messageId: "s1:msg:0",
        turnSeq: 0,
        createdAtMs: 1_733_100_010_000,
      }),
    ).toEqual(before);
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

  it("完成态输出“已完成 N 步 · X.Xs · ↑上行 ↓下行”，优先使用消息级用量", () => {
    // T-038：原合并总 tokens 升级为固定英文千分位上下行拆分。
    expect(formatStepSummary(steps, "completed")).toBe("已完成 2 步 · 3.2s · ↑1,050 ↓350");
    expect(formatStepSummary(steps, "completed", { inputTokens: 1240, outputTokens: 340 })).toBe(
      "已完成 2 步 · 3.2s · ↑1,240 ↓340",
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

  it("指标带 Token 缩写：千以下原样显示，千级起按 k/M 缩写并在进位边界升档", () => {
    expect(formatCompactTokenCount(0)).toBe("0");
    expect(formatCompactTokenCount(999)).toBe("999");
    // 999.6 四舍五入为 1,000，进入 k 档。
    expect(formatCompactTokenCount(999.6)).toBe("1.0k");
    expect(formatCompactTokenCount(1000)).toBe("1.0k");
    expect(formatCompactTokenCount(1240)).toBe("1.2k");
    expect(formatCompactTokenCount(1500)).toBe("1.5k");
    expect(formatCompactTokenCount(9999)).toBe("10.0k");
    expect(formatCompactTokenCount(9999.6)).toBe("10.0k");
    expect(formatCompactTokenCount(10_000)).toBe("10.0k");
    expect(formatCompactTokenCount(12_345)).toBe("12.3k");
    expect(formatCompactTokenCount(99_949)).toBe("99.9k");
    // 99,950 按一位小数会进位成 100.0k，须升档为整数 k。
    expect(formatCompactTokenCount(99_950)).toBe("100k");
    expect(formatCompactTokenCount(123_456)).toBe("123k");
    // 999,500 按整数 k 会进位成 1000k，须升档为 M。
    expect(formatCompactTokenCount(999_499)).toBe("999k");
    expect(formatCompactTokenCount(999_500)).toBe("1.0M");
    expect(formatCompactTokenCount(1_234_567)).toBe("1.2M");
    expect(formatCompactTokenCount(99_950_000)).toBe("100M");
    expect(formatCompactTokenCount(123_456_789)).toBe("123M");
    expect(formatCompactTokenCount(-5)).toBe("0");
  });

  it("指标带速率缩写：百以下一位小数，百级取整，千级按 k 缩写", () => {
    expect(formatCompactRate(0.05)).toBe("<0.1");
    expect(formatCompactRate(0.1)).toBe("0.1");
    expect(formatCompactRate(64.54)).toBe("64.5");
    expect(formatCompactRate(99.96)).toBe("100");
    expect(formatCompactRate(153.4)).toBe("153");
    expect(formatCompactRate(960)).toBe("960");
    expect(formatCompactRate(999.4)).toBe("999");
    expect(formatCompactRate(999.6)).toBe("1.0k");
    expect(formatCompactRate(1234)).toBe("1.2k");
  });

  it("耗时、千分位上下行 Token、输出速率与工具目标/出参格式化", () => {
    expect(formatDuration(42)).toBe("42ms");
    expect(formatDuration(1234)).toBe("1.2s");
    expect(formatTokenCount(0)).toBe("0");
    expect(formatTokenCount(999)).toBe("999");
    expect(formatTokenCount(1240)).toBe("1,240");
    expect(formatTokenCount(1234567)).toBe("1,234,567");
    expect(formatTokenPair({ inputTokens: 1240, outputTokens: 340 })).toBe("↑1,240 ↓340");
    expect(
      computeTokensPerSecond({
        firstTokenMs: 420,
        modelDurationMs: 1420,
        usage: { inputTokens: 1000, outputTokens: 100 },
      }),
    ).toBeCloseTo(100, 5);
    // 单帧响应 firstTokenMs === modelDurationMs 回落使用 modelDurationMs，不除零。
    expect(
      computeTokensPerSecond({
        firstTokenMs: 500,
        modelDurationMs: 500,
        usage: { inputTokens: 80, outputTokens: 20 },
      }),
    ).toBeCloseTo(40, 5);
    // 缺 firstTokenMs 时按 modelDurationMs 计算；零输出或零耗时/缺失返回 null。
    expect(
      computeTokensPerSecond({
        modelDurationMs: 2000,
        usage: { inputTokens: 50, outputTokens: 50 },
      }),
    ).toBeCloseTo(25, 5);
    expect(
      computeTokensPerSecond({
        firstTokenMs: 100,
        modelDurationMs: 500,
        usage: { inputTokens: 50, outputTokens: 0 },
      }),
    ).toBeNull();
    expect(
      computeTokensPerSecond({
        modelDurationMs: 0,
        usage: { inputTokens: 50, outputTokens: 10 },
      }),
    ).toBeNull();
    expect(computeTokensPerSecond({ usage: { inputTokens: 50, outputTokens: 10 } })).toBeNull();
    expect(formatTokensPerSecond(0.04)).toBe("<0.1 tok/s");
    expect(formatTokensPerSecond(64.54)).toBe("64.5 tok/s");
    expect(formatTokensPerSecond(120)).toBe("120.0 tok/s");
  });

  it("T-056 computeTurnOutputRate / formatTurnRateTitle：加权纯生成速率与单步口径一致，未上报/零输出不稀释", () => {
    // 单步回合与单步 computeTokensPerSecond 严格一致。
    const singleStep = {
      firstTokenMs: 420,
      modelDurationMs: 1420,
      usage: { inputTokens: 900, outputTokens: 200 },
    };
    const singleRate = computeTurnOutputRate([singleStep]);
    expect(singleRate).toEqual({ rate: 200, outputTokens: 200, decodeMs: 1000, steps: 1 });
    expect(singleRate?.rate).toBeCloseTo(computeTokensPerSecond(singleStep) as number, 5);

    // 多步不均匀时长按总下行 / 总纯生成耗时加权（1000 / 9.2s ≈ 108.7 tok/s），而非各步算术平均（300 tok/s）。
    const weighted = computeTurnOutputRate([
      { modelDurationMs: 9000, usage: { inputTokens: 1000, outputTokens: 900 } },
      { modelDurationMs: 200, usage: { inputTokens: 1000, outputTokens: 100 } },
    ]);
    expect(weighted?.outputTokens).toBe(1000);
    expect(weighted?.decodeMs).toBe(9200);
    expect(weighted?.steps).toBe(2);
    expect(weighted?.rate).toBeCloseTo((1000 * 1000) / 9200, 5);
    expect(weighted && formatTurnRateTitle(weighted)).toBe(
      "本轮平均速率 108.7 tok/s：下行 1,000 / 纯生成 9.2s（统计 2 步）",
    );

    // 混入单帧回落（firstTokenMs === modelDurationMs）、缺 modelDurationMs、0 输出与失败无 usage 步骤：不可计算步不进分母。
    const mixed = computeTurnOutputRate([
      { firstTokenMs: 420, modelDurationMs: 1420, usage: { inputTokens: 900, outputTokens: 200 } },
      { firstTokenMs: 500, modelDurationMs: 500, usage: { inputTokens: 200, outputTokens: 20 } },
      { firstTokenMs: 600, modelDurationMs: 500, usage: { inputTokens: 200, outputTokens: 80 } },
      { modelDurationMs: 800, usage: { inputTokens: 50, outputTokens: 0 } },
      { usage: { inputTokens: 50, outputTokens: 50 } },
      {},
    ]);
    expect(mixed).toEqual({ rate: 150, outputTokens: 300, decodeMs: 2000, steps: 3 });
    expect(mixed && formatTurnRateTitle(mixed)).toBe(
      "本轮平均速率 150.0 tok/s：下行 300 / 纯生成 2.0s（统计 3 步）",
    );

    // 极低速率（<0.1 tok/s）与纯生成毫秒级格式。
    const slow = computeTurnOutputRate([
      { modelDurationMs: 25_000, usage: { inputTokens: 10, outputTokens: 1 } },
    ]);
    expect(slow && formatTurnRateTitle(slow)).toBe(
      "本轮平均速率 <0.1 tok/s：下行 1 / 纯生成 25.0s（统计 1 步）",
    );
    const fast = computeTurnOutputRate([
      { firstTokenMs: 100, modelDurationMs: 600, usage: { inputTokens: 10, outputTokens: 50 } },
    ]);
    expect(fast && formatTurnRateTitle(fast)).toBe(
      "本轮平均速率 100.0 tok/s：下行 50 / 纯生成 500ms（统计 1 步）",
    );

    // 空列表或全部不可计算返回 null，绝不虚构 0 tok/s。
    expect(computeTurnOutputRate([])).toBeNull();
    expect(
      computeTurnOutputRate([
        { modelDurationMs: 0, usage: { inputTokens: 10, outputTokens: 10 } },
        { modelDurationMs: 500, usage: { inputTokens: 10, outputTokens: 0 } },
        {},
      ]),
    ).toBeNull();
  });

  it("sumStepUsages、describeToolTarget 与 formatToolOutput", () => {
    expect(
      sumStepUsages([
        { usage: { inputTokens: 100, outputTokens: 50, cacheReadTokens: 20 } },
        {},
        { usage: { inputTokens: 200, outputTokens: 80, cacheReadTokens: 30, reasoningTokens: 40 } },
      ]),
    ).toEqual({
      inputTokens: 300,
      outputTokens: 130,
      cacheReadTokens: 50,
      reasoningTokens: 40,
    });
    expect(sumStepUsages([{}])).toBeUndefined();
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

describe("T-036 按步文本归并、步头格式化、收尾步判定、审批归步与终态合并", () => {
  it("text_delta 按 (stepIndex, blockIndex) 数值升序归并并以 \\n\\n 拼接，空块不产出空串，stripLiveOutput 剥离 textBlocks", () => {
    const steps = reduce([
      { type: "step_started", stepIndex: 0 },
      { type: "text_delta", stepIndex: 0, blockIndex: 0, delta: "" },
      { type: "text_delta", stepIndex: 0, blockIndex: 10, delta: "末块" },
      { type: "text_delta", stepIndex: 0, blockIndex: 2, delta: "第一" },
      { type: "text_delta", stepIndex: 0, blockIndex: 2, delta: "段" },
      { type: "step_started", stepIndex: 1 },
      { type: "text_delta", stepIndex: 1, blockIndex: 0, delta: "" },
      { type: "step_started", stepIndex: 2 },
      { type: "text_delta", stepIndex: 2, blockIndex: 0, delta: "收尾结论" },
    ]);

    expect(steps[0]?.text).toBe("第一段\n\n末块");
    expect(steps[0]?.textBlocks).toEqual({ 0: "", 2: "第一段", 10: "末块" });
    expect("text" in (steps[1] ?? {})).toBe(false);
    expect(steps[2]?.text).toBe("收尾结论");
    expect(joinStepTexts(steps)).toBe("第一段\n\n末块\n\n收尾结论");

    const stripped = stripLiveOutput(steps);
    expect("textBlocks" in (stripped[0] ?? {})).toBe(false);
    expect(stripped[0]?.text).toBe("第一段\n\n末块");
    expect("text" in (stripped[1] ?? {})).toBe(false);
  });

  it("formatStepMetrics 与 formatStepHeader 输出模型名、TTFT、tok/s 与 ↑/↓ Token，缺项省略或回落整步耗时", () => {
    // 完整指标：步头展示模型 + 首字 + tok/s + ↑/↓（不重复拼接整步耗时）。
    const fullStep: TimelineStep = {
      id: "r:step:0",
      stepIndex: 0,
      model: "claude-sonnet-4-5-20250929",
      durationMs: 1800,
      firstTokenMs: 420,
      modelDurationMs: 1420,
      usage: { inputTokens: 1240, outputTokens: 100 },
      toolCalls: [],
      status: "completed",
    };
    expect(formatStepMetrics(fullStep)).toBe("首字 420ms · 100.0 tok/s · ↑1,240 ↓100");
    expect(formatStepHeader(1, fullStep)).toBe(
      "第 1 步 · claude-sonnet-4-5-20250929 · 首字 420ms · 100.0 tok/s · ↑1,240 ↓100",
    );

    // 单侧缺失边界：仅存在 firstTokenMs（0 输出无速率）或仅存在速率（无 TTFT）时均不得回落拼接整步 durationMs。
    expect(
      formatStepMetrics({
        id: "r:step:only-ttft",
        stepIndex: 0,
        firstTokenMs: 200,
        modelDurationMs: 500,
        durationMs: 1500,
        usage: { inputTokens: 80, outputTokens: 0 },
        toolCalls: [],
        status: "cancelled",
      }),
    ).toBe("首字 200ms · ↑80 ↓0");
    expect(
      formatStepMetrics({
        id: "r:step:only-rate",
        stepIndex: 0,
        modelDurationMs: 1000,
        durationMs: 1500,
        usage: { inputTokens: 80, outputTokens: 50 },
        toolCalls: [],
        status: "completed",
      }),
    ).toBe("50.0 tok/s · ↑80 ↓50");

    // 缺少 firstTokenMs 与 tok/s 时回落展示 durationMs（兼容无新计时字段或模型阶段前中止）。
    expect(
      formatStepHeader(1, {
        id: "r:step:0",
        stepIndex: 0,
        durationMs: 1200,
        usage: { inputTokens: 600, outputTokens: 240 },
        toolCalls: [],
        status: "completed",
      }),
    ).toBe("第 1 步 · 1.2s · ↑600 ↓240");
    expect(
      formatStepHeader(2, {
        id: "r2:step:0",
        stepIndex: 0,
        model: "   ",
        durationMs: 420,
        toolCalls: [],
        status: "completed",
      }),
    ).toBe("第 2 步 · 420ms");
    expect(
      formatStepHeader(3, {
        id: "r2:step:1",
        stepIndex: 1,
        toolCalls: [],
        status: "running",
      }),
    ).toBe("第 3 步");
  });

  it("resolveTurnPresentation 严格判定纯正文收尾步：流中与异常终态绝不铺底，纯正文收尾与单步问答返回 closingText", () => {
    // 1) 无步骤旧消息直接铺 content。
    expect(resolveTurnPresentation({ content: "旧回复", status: "completed" })).toEqual({
      closingStepId: null,
      closingText: "旧回复",
    });

    // 2) 流中绝不提前猜测收尾步。
    expect(
      resolveTurnPresentation({
        content: "正在输出",
        status: "streaming",
        steps: [{ id: "r:step:0", stepIndex: 0, text: "正在输出", toolCalls: [], status: "running" }],
      }),
    ).toEqual({ closingStepId: null, closingText: null });

    // 3) 1 步简单纯文本问答完成态铺底。
    expect(
      resolveTurnPresentation({
        content: "你好",
        status: "completed",
        steps: [{ id: "r:step:0", stepIndex: 0, text: "你好", toolCalls: [], status: "completed" }],
      }),
    ).toEqual({ closingStepId: "r:step:0", closingText: "你好" });

    // 4) 多步工具后纯正文收尾铺底末步。
    expect(
      resolveTurnPresentation({
        content: "先看\n\n最终结论",
        status: "completed",
        steps: [
          {
            id: "r:step:0",
            stepIndex: 0,
            text: "先看",
            toolCalls: [{ toolUseId: "t1", toolName: "file_read", arguments: {}, status: "completed" }],
            status: "completed",
          },
          { id: "r:step:1", stepIndex: 1, text: "最终结论", toolCalls: [], status: "completed" },
        ],
      }),
    ).toEqual({ closingStepId: "r:step:1", closingText: "最终结论" });

    // 5) 末步含工具调用时不铺底。
    expect(
      resolveTurnPresentation({
        content: "只调工具",
        status: "completed",
        steps: [
          {
            id: "r:step:0",
            stepIndex: 0,
            text: "只调工具",
            toolCalls: [{ toolUseId: "t1", toolName: "file_read", arguments: {}, status: "completed" }],
            status: "completed",
          },
        ],
      }),
    ).toEqual({ closingStepId: null, closingText: null });

    // 6) failed / cancelled / max_steps_exceeded 绝不伪装成底部最终正文。
    for (const status of ["failed", "cancelled", "max_steps_exceeded"] as const) {
      expect(
        resolveTurnPresentation({
          content: "中断前内容",
          status,
          steps: [{ id: "r:step:0", stepIndex: 0, text: "中断前内容", toolCalls: [], status: "completed" }],
        }),
      ).toEqual({ closingStepId: null, closingText: null });
    }

    // 7) 末步正文为空串/缺失，或回合 completed 但末步状态非 completed，均不得铺底。
    expect(
      resolveTurnPresentation({
        content: "",
        status: "completed",
        steps: [{ id: "r:step:0", stepIndex: 0, text: "", toolCalls: [], status: "completed" }],
      }),
    ).toEqual({ closingStepId: null, closingText: null });
    expect(
      resolveTurnPresentation({
        content: "旧文案",
        status: "completed",
        steps: [{ id: "r:step:0", stepIndex: 0, toolCalls: [], status: "completed" }],
      }),
    ).toEqual({ closingStepId: null, closingText: null });
    for (const stepStatus of ["failed", "cancelled", "running"] as const) {
      expect(
        resolveTurnPresentation({
          content: "异常末步正文",
          status: "completed",
          steps: [{ id: "r:step:0", stepIndex: 0, text: "异常末步正文", toolCalls: [], status: stepStatus }],
        }),
      ).toEqual({ closingStepId: null, closingText: null });
    }
  });

  it("buildStepRows 在步内存在可见正文时不为无推理无工具步多生 model 占位，隐藏收尾正文时保留 model 行", () => {
    const pureTextStep: TimelineStep = {
      id: "r:step:1",
      stepIndex: 1,
      model: "claude-sonnet-4-5",
      text: "最终结论",
      toolCalls: [],
      status: "completed",
    };
    expect(buildStepRows(pureTextStep, { hideText: false })).toEqual([]);
    expect(buildStepRows(pureTextStep, { hideText: true }).map((row) => row.kind)).toEqual(["model"]);
  });

  it("assignApprovalsToSteps 精确按 runId:step:stepIndex 归步，仅允许回退到非规范兜底步且绝不跨 runId 错绑", () => {
    const makeCard = (runId: string, stepIndex: number, toolUseId: string): ApprovalCardItem => ({
      sessionId: "s1",
      runId,
      stepIndex,
      toolUseId,
      toolName: "terminal_exec",
      arguments: { command: "cargo test" },
      reason: "需审批",
      riskLevel: "medium",
      status: "pending",
    });

    const multiRunSteps: TimelineStep[] = [
      { id: "run-1:step:0", stepIndex: 0, toolCalls: [], status: "failed" },
      { id: "m-fallback:step", stepIndex: 1, toolCalls: [], status: "completed" },
    ];
    // run-2 的 step 0 尚未建步：不得错绑到 run-1:step:0，进入 unmatched 同轮兜底；
    // run-2 的 step 1 命中无规范前缀的 m-fallback:step。
    const result = assignApprovalsToSteps(multiRunSteps, [
      makeCard("run-1", 0, "tu-r1"),
      makeCard("run-2", 0, "tu-r2-unmatched"),
      makeCard("run-2", 1, "tu-r2-fallback"),
    ]);
    expect(result.byStepId.get("run-1:step:0")?.map((c) => c.toolUseId)).toEqual(["tu-r1"]);
    expect(result.byStepId.get("m-fallback:step")?.map((c) => c.toolUseId)).toEqual(["tu-r2-fallback"]);
    expect(result.unmatched.map((c) => c.toolUseId)).toEqual(["tu-r2-unmatched"]);
  });

  it("mergeTerminalSteps 按 id 对齐、对 :step 兜底步按 stepIndex 去重，并补齐未落盘正文/思考/错误", () => {
    // 场景 1：append_messages 落盘但 append_traces 失败 -> 磁盘产出 m-a1:step，按 stepIndex 去重保留磁盘脱敏工具。
    const diskFallback: TraceStepDto[] = [
      {
        id: "m-a1:step",
        stepIndex: 0,
        thinkingText: "磁盘脱敏思考 [REDACTED]",
        text: "磁盘正文",
        toolCalls: [
          {
            toolUseId: "tu-1",
            toolName: "read_file",
            arguments: { api_key: "[REDACTED]" },
            status: "completed",
          },
        ],
        status: "completed",
      },
    ];
    const snapForFallback: TraceStepDto[] = [
      {
        id: "run-1:step:0",
        stepIndex: 0,
        thinkingText: "内存思考",
        text: "内存正文",
        error: "Trace 写盘失败",
        toolCalls: [{ toolUseId: "tu-1", toolName: "read_file", arguments: { api_key: "raw" }, status: "completed" }],
        status: "failed",
      },
    ];
    const mergedFallback = mergeTerminalSteps(diskFallback, snapForFallback);
    expect(mergedFallback).toHaveLength(1);
    expect(mergedFallback[0]).toMatchObject({
      id: "m-a1:step",
      thinkingText: "磁盘脱敏思考 [REDACTED]",
      text: "磁盘正文",
      error: "Trace 写盘失败",
      status: "failed",
    });
    expect(mergedFallback[0]?.toolCalls[0]?.arguments).toEqual({ api_key: "[REDACTED]" });

    // 场景 1b：append_messages 落盘但运行中取消跳过写 Trace -> 恢复 fallback_step 为 cancelled 且无出参工具恢复为 cancelled。
    const diskCancelFallback: TraceStepDto[] = [
      {
        id: "m-cancel:step",
        stepIndex: 0,
        toolCalls: [
          {
            toolUseId: "tu-done",
            toolName: "file_read",
            arguments: { path: "a.rs" },
            output: { content: [{ type: "text", text: "1| ok" }], isError: false },
            status: "completed",
          },
          {
            toolUseId: "tu-cut",
            toolName: "terminal_exec",
            arguments: { command: "sleep 60", api_key: "[REDACTED]" },
            status: "completed",
          },
        ],
        status: "completed",
      },
    ];
    const snapCancelFallback: TraceStepDto[] = [
      {
        id: "run-c:step:0",
        stepIndex: 0,
        toolCalls: [
          { toolUseId: "tu-done", toolName: "file_read", arguments: { path: "a.rs" }, status: "completed" },
          { toolUseId: "tu-cut", toolName: "terminal_exec", arguments: { command: "sleep 60" }, status: "cancelled" },
        ],
        status: "cancelled",
      },
    ];
    const mergedCancel = mergeTerminalSteps(diskCancelFallback, snapCancelFallback);
    expect(mergedCancel).toHaveLength(1);
    expect(mergedCancel[0]?.status).toBe("cancelled");
    expect(mergedCancel[0]?.toolCalls.map((call) => [call.toolUseId, call.status])).toEqual([
      ["tu-done", "completed"],
      ["tu-cut", "cancelled"],
    ]);
    expect(mergedCancel[0]?.toolCalls[1]?.arguments).toEqual({ command: "sleep 60", api_key: "[REDACTED]" });

    // 场景 2：MessageStop 前断流/取消 -> 磁盘有残缺 TraceEntry，快照补齐 text/thinkingText/hasRedactedThinking 与尾部未落盘步。
    const diskPartial: TraceStepDto[] = [
      {
        id: "run-2:step:0",
        stepIndex: 0,
        durationMs: 320,
        toolCalls: [],
        status: "cancelled",
      },
    ];
    const snapPartial: TraceStepDto[] = [
      {
        id: "run-2:step:0",
        stepIndex: 0,
        thinkingText: "思考到一半",
        hasRedactedThinking: true,
        text: "部分生成内容",
        toolCalls: [],
        status: "cancelled",
      },
      {
        id: "run-2:step:1",
        stepIndex: 1,
        text: "未落盘尾步",
        error: "断流",
        toolCalls: [],
        status: "failed",
      },
    ];
    const mergedPartial = mergeTerminalSteps(diskPartial, snapPartial);
    expect(mergedPartial).toHaveLength(2);
    expect(mergedPartial[0]).toMatchObject({
      id: "run-2:step:0",
      durationMs: 320,
      thinkingText: "思考到一半",
      hasRedactedThinking: true,
      text: "部分生成内容",
      status: "cancelled",
    });
    expect(mergedPartial[1]).toMatchObject({
      id: "run-2:step:1",
      text: "未落盘尾步",
      error: "断流",
      status: "failed",
    });

    // T-038 场景 3：磁盘 fallback_step 缺失 model/durationMs/firstTokenMs/modelDurationMs/usage/stopReason 时从快照补齐；
    // 已有规范 Trace 的步骤保持磁盘权威字段不被快照覆盖。
    const diskMixed: TraceStepDto[] = [
      {
        id: "run-m:step:0",
        stepIndex: 0,
        model: "claude-sonnet-4-5",
        durationMs: 900,
        firstTokenMs: 200,
        modelDurationMs: 800,
        usage: { inputTokens: 100, outputTokens: 50 },
        toolCalls: [],
        status: "completed",
      },
      {
        id: "m-a2:step",
        stepIndex: 1,
        text: "第 2 步部分正文",
        toolCalls: [],
        status: "completed",
      },
    ];
    const snapMixed: TraceStepDto[] = [
      {
        id: "run-m:step:0",
        stepIndex: 0,
        model: "should-not-overwrite",
        durationMs: 1,
        usage: { inputTokens: 999, outputTokens: 999 },
        toolCalls: [],
        status: "completed",
      },
      {
        id: "run-m:step:1",
        stepIndex: 1,
        model: "claude-sonnet-4-5-20250929",
        durationMs: 1200,
        firstTokenMs: 310,
        modelDurationMs: 1100,
        usage: { inputTokens: 200, outputTokens: 80 },
        stopReason: { kind: "end_turn" },
        text: "第 2 步部分正文",
        toolCalls: [],
        status: "cancelled",
      },
    ];
    const mergedMixed = mergeTerminalSteps(diskMixed, snapMixed);
    expect(mergedMixed).toHaveLength(2);
    expect(mergedMixed[0]).toMatchObject({
      id: "run-m:step:0",
      model: "claude-sonnet-4-5",
      durationMs: 900,
      usage: { inputTokens: 100, outputTokens: 50 },
    });
    expect(mergedMixed[1]).toMatchObject({
      id: "m-a2:step",
      model: "claude-sonnet-4-5-20250929",
      durationMs: 1200,
      firstTokenMs: 310,
      modelDurationMs: 1100,
      usage: { inputTokens: 200, outputTokens: 80 },
      stopReason: { kind: "end_turn" },
      status: "cancelled",
    });
  });

  it("T-039 model_progress 非破坏性合并 liveUsage、首次锁定 firstTokenMs，model_finished 权威覆盖并清空 liveUsage", () => {
    let steps = applyStepEvent([], "run-p", { type: "step_started", stepIndex: 0, model: "router-auto" }, 1000);
    expect(steps[0]?.startedAtMs).toBe(1000);

    // 1. Anthropic 流首仅带上行与缓存。
    steps = applyStepEvent(
      steps,
      "run-p",
      {
        type: "model_progress",
        stepIndex: 0,
        model: "claude-sonnet-4-5-20250929",
        usage: { inputTokens: 1500, cacheReadTokens: 1000 },
      },
      1100,
    );
    expect(steps[0]).toMatchObject({
      model: "claude-sonnet-4-5-20250929",
      liveUsage: { inputTokens: 1500, cacheReadTokens: 1000 },
    });
    expect("outputTokens" in (steps[0]?.liveUsage ?? {})).toBe(false);

    // 2. 首个有效内容锁定 firstTokenMs，空白模型名与空 usage 不覆盖已有值。
    steps = applyStepEvent(
      steps,
      "run-p",
      { type: "model_progress", stepIndex: 0, model: "  ", firstTokenMs: 320, usage: {} },
      1320,
    );
    expect(steps[0]?.model).toBe("claude-sonnet-4-5-20250929");
    expect(steps[0]?.firstTokenMs).toBe(320);

    // 3. 后续 model_progress 非破坏性合入 outputTokens、reasoningTokens（含 0 值）与 totalTokens，且不覆写已锁定的 firstTokenMs。
    steps = applyStepEvent(
      steps,
      "run-p",
      {
        type: "model_progress",
        stepIndex: 0,
        firstTokenMs: 999,
        usage: { outputTokens: 80, reasoningTokens: 0, totalTokens: 1580 },
      },
      1800,
    );
    expect(steps[0]?.firstTokenMs).toBe(320);
    expect(steps[0]?.liveUsage).toEqual({
      inputTokens: 1500,
      cacheReadTokens: 1000,
      outputTokens: 80,
      reasoningTokens: 0,
      totalTokens: 1580,
    });
    steps = applyStepEvent(
      steps,
      "run-p",
      {
        type: "model_progress",
        stepIndex: 0,
        usage: { reasoningTokens: 16, totalTokens: 1600 },
      },
      1900,
    );
    expect(steps[0]?.liveUsage).toEqual({
      inputTokens: 1500,
      cacheReadTokens: 1000,
      outputTokens: 80,
      reasoningTokens: 16,
      totalTokens: 1600,
    });

    // 4. model_finished 覆盖权威 firstTokenMs 与 usage，并彻底清空 liveUsage；滞后的 model_progress 也不重建 liveUsage。
    steps = applyStepEvent(
      steps,
      "run-p",
      {
        type: "model_finished",
        stepIndex: 0,
        model: "claude-sonnet-4-5-20250929",
        firstTokenMs: 318,
        modelDurationMs: 1120,
        usage: { inputTokens: 1500, outputTokens: 84, cacheReadTokens: 1000 },
        stopReason: { kind: "tool_use" },
      },
      2120,
    );
    expect(steps[0]?.firstTokenMs).toBe(318);
    expect("liveUsage" in (steps[0] ?? {})).toBe(false);

    steps = applyStepEvent(
      steps,
      "run-p",
      { type: "model_progress", stepIndex: 0, usage: { inputTokens: 1 } },
      2130,
    );
    expect("liveUsage" in (steps[0] ?? {})).toBe(false);
  });

  it("T-039 tool_output_delta 保留工具计时、审批暂停/恢复累计等待，closeRunningSteps 与 stripLiveOutput 完整清理瞬态字段", () => {
    let steps = applyStepEvent([], "run-t", { type: "step_started", stepIndex: 0, model: "claude-sonnet-4-5" }, 1000);
    steps = applyStepEvent(
      steps,
      "run-t",
      { type: "model_progress", stepIndex: 0, usage: { inputTokens: 640 } },
      1050,
    );
    steps = applyStepEvent(
      steps,
      "run-t",
      {
        type: "tool_call_started",
        stepIndex: 0,
        toolUseId: "tu-exec",
        toolName: "terminal_exec",
        arguments: { command: "cargo test" },
      },
      1200,
    );
    // tool_output_delta 必须保留工具 startedAtMs，不得在重建对象时丢失。
    steps = applyStepEvent(
      steps,
      "run-t",
      {
        type: "tool_output_delta",
        stepIndex: 0,
        toolUseId: "tu-exec",
        channel: "stdout",
        text: "running 1 test\n",
      },
      1300,
    );
    expect(steps[0]?.toolCalls[0]?.startedAtMs).toBe(1200);
    expect(steps[0]?.toolCalls[0]?.liveOutput?.text).toBe("running 1 test\n");

    // 审批暂停（重复收到不覆写已有的 pausedAtMs）。
    steps = applyStepEvent(
      steps,
      "run-t",
      {
        type: "approval_requested",
        stepIndex: 0,
        toolUseId: "tu-exec",
        toolName: "terminal_exec",
        arguments: { command: "cargo test" },
        reason: "需要确认",
        riskLevel: "medium",
      },
      1500,
    );
    steps = applyStepEvent(
      steps,
      "run-t",
      {
        type: "approval_requested",
        stepIndex: 0,
        toolUseId: "tu-exec",
        toolName: "terminal_exec",
        arguments: { command: "cargo test" },
        reason: "重复通知",
        riskLevel: "medium",
      },
      2000,
    );
    expect(steps[0]?.pausedAtMs).toBe(1500);
    expect(steps[0]?.toolCalls[0]?.pausedAtMs).toBe(1500);

    // 再次收到 tool_output_delta 时同样必须保留 pausedAtMs 与 startedAtMs。
    steps = applyStepEvent(
      steps,
      "run-t",
      {
        type: "tool_output_delta",
        stepIndex: 0,
        toolUseId: "tu-exec",
        channel: "stdout",
        text: "still waiting\n",
      },
      2100,
    );
    expect(steps[0]?.toolCalls[0]?.startedAtMs).toBe(1200);
    expect(steps[0]?.toolCalls[0]?.pausedAtMs).toBe(1500);

    // 审批恢复：累加 5000ms 至 excludedWaitMs 并清除 pausedAtMs。
    steps = applyStepEvent(
      steps,
      "run-t",
      {
        type: "approval_resolved",
        stepIndex: 0,
        toolUseId: "tu-exec",
        approved: true,
      },
      6500,
    );
    expect("pausedAtMs" in (steps[0] ?? {})).toBe(false);
    expect(steps[0]?.excludedWaitMs).toBe(5000);
    expect("pausedAtMs" in (steps[0]?.toolCalls[0] ?? {})).toBe(false);
    expect(steps[0]?.toolCalls[0]?.excludedWaitMs).toBe(5000);

    // stripLiveOutput 剥离全部视图层字段。
    const stripped = stripLiveOutput(steps);
    for (const key of ["liveUsage", "textBlocks", "startedAtMs", "pausedAtMs", "excludedWaitMs"]) {
      expect(key in (stripped[0] ?? {})).toBe(false);
    }
    for (const key of ["liveOutput", "startedAtMs", "pausedAtMs", "excludedWaitMs"]) {
      expect(key in (stripped[0]?.toolCalls[0] ?? {})).toBe(false);
    }

    // step_finished 必须彻底清除步上的 liveUsage 与全部瞬态计时（含 excludedWaitMs / pausedAtMs / startedAtMs）。
    const finishedAfterApproval = applyStepEvent(
      steps,
      "run-t",
      {
        type: "step_finished",
        stepIndex: 0,
        durationMs: 2200,
        usage: { inputTokens: 640, outputTokens: 90 },
        stopReason: { kind: "end_turn" },
        model: "claude-sonnet-4-5",
      },
      7000,
    );
    expect(finishedAfterApproval[0]?.status).toBe("completed");
    for (const key of ["liveUsage", "startedAtMs", "pausedAtMs", "excludedWaitMs"]) {
      expect(key in (finishedAfterApproval[0] ?? {})).toBe(false);
    }

    // 流中途取消调用 closeRunningSteps：同步清空 liveUsage 与步/工具瞬态计时，但保留当屏 liveOutput。
    const closed = closeRunningSteps(steps, "cancelled");
    expect(closed[0]?.status).toBe("cancelled");
    for (const key of ["liveUsage", "startedAtMs", "pausedAtMs", "excludedWaitMs"]) {
      expect(key in (closed[0] ?? {})).toBe(false);
    }
    for (const key of ["startedAtMs", "pausedAtMs", "excludedWaitMs"]) {
      expect(key in (closed[0]?.toolCalls[0] ?? {})).toBe(false);
    }
    expect(closed[0]?.toolCalls[0]?.liveOutput?.text).toBe("running 1 test\nstill waiting\n");
  });
});

describe("T-040 实时计时纯函数、真实 Token 聚合与 5 阶段流式文案", () => {
  it("formatLiveSeconds、computeLiveElapsedMs 与 computeTurnLiveElapsedMs 扣除审批等待且缺 startedAtMs 不虚构 0.0s", () => {
    expect(formatLiveSeconds(0)).toBe("0.0s");
    expect(formatLiveSeconds(-120)).toBe("0.0s");
    expect(formatLiveSeconds(420)).toBe("0.4s");
    expect(formatLiveSeconds(12_340)).toBe("12.3s");

    // 缺失 startedAtMs 返回 undefined，绝不虚构 0.0s。
    expect(computeLiveElapsedMs({}, 5000)).toBeUndefined();
    // 正常运行、审批暂停与审批恢复后扣除 excludedWaitMs。
    expect(computeLiveElapsedMs({ startedAtMs: 1000 }, 1400)).toBe(400);
    expect(computeLiveElapsedMs({ startedAtMs: 1000, pausedAtMs: 1400 }, 6400)).toBe(400);
    expect(computeLiveElapsedMs({ startedAtMs: 1000, excludedWaitMs: 5000 }, 6400)).toBe(400);
    expect(computeLiveElapsedMs({ startedAtMs: 1000, excludedWaitMs: 9000 }, 2000)).toBe(0);

    // 回合总耗时：已完成步权威 durationMs + 运行步实时耗时；全部无计时基准时返回 undefined。
    const untimed: TimelineStep[] = [{ id: "r:step:0", stepIndex: 0, toolCalls: [], status: "running" }];
    expect(computeTurnLiveElapsedMs(untimed, 5000)).toBeUndefined();

    const mixed: TimelineStep[] = [
      { id: "r:step:0", stepIndex: 0, durationMs: 1200, toolCalls: [], status: "completed" },
      {
        id: "r:step:1",
        stepIndex: 1,
        startedAtMs: 2200,
        excludedWaitMs: 5000,
        toolCalls: [],
        status: "running",
      },
    ];
    expect(computeTurnLiveElapsedMs(mixed, 7600)).toBe(1600);
  });

  it("aggregateStepTokens、aggregateTurnTokens 与 formatDirectionalTokens 严禁仅知上行时虚构 ↓0 且忽略未收敛全零终态", () => {
    // 1. Anthropic message_start 仅含 inputTokens：绝不虚构 ↓0。
    const anthropicStart: TimelineStep = {
      id: "r:step:0",
      stepIndex: 0,
      liveUsage: { inputTokens: 1500, cacheReadTokens: 1000 },
      toolCalls: [],
      status: "running",
    };
    expect(aggregateStepTokens(anthropicStart)).toEqual({ inputTokens: 1500 });
    expect(formatDirectionalTokens({ inputTokens: 1500 })).toBe("↑1,500");
    expect(formatDirectionalTokens({ outputTokens: 80 })).toBe("↓80");
    expect(formatDirectionalTokens({ inputTokens: 1500, outputTokens: 80 })).toBe("↑1,500 ↓80");
    expect(formatStepMetrics(anthropicStart)).toBe("↑1,500");

    // 2. 流式多步：第 1 步已收敛权威 usage，第 2 步仅知 liveUsage.inputTokens -> 累计两步上行 + 仅第 1 步下行。
    const step0Done: TimelineStep = {
      id: "r:step:0",
      stepIndex: 0,
      durationMs: 1000,
      usage: { inputTokens: 800, outputTokens: 120 },
      toolCalls: [],
      status: "completed",
    };
    const step1Live: TimelineStep = {
      id: "r:step:1",
      stepIndex: 1,
      liveUsage: { inputTokens: 1500 },
      toolCalls: [],
      status: "running",
    };
    expect(aggregateTurnTokens([step0Done, step1Live], undefined, "streaming")).toEqual({
      inputTokens: 2300,
      outputTokens: 120,
    });
    expect(aggregateTurnTokens([anthropicStart], undefined, "streaming")).toEqual({
      inputTokens: 1500,
    });

    // 3. 流中途取消/失败：所有步均无权威 usage 且 RunFinished 传回全零 0/0 -> 返回 undefined，formatStepSummary 省略 Token 段。
    const cancelledNoUsage: TimelineStep[] = [
      { id: "r:step:0", stepIndex: 0, toolCalls: [], status: "cancelled" },
    ];
    expect(
      aggregateTurnTokens(cancelledNoUsage, { inputTokens: 0, outputTokens: 0 }, "cancelled"),
    ).toBeUndefined();
    expect(
      formatStepSummary(cancelledNoUsage, "cancelled", { inputTokens: 0, outputTokens: 0 }),
    ).toBe("已停止 1 步");

    // 4. 终态存在权威 step.usage 或非零 messageUsage 时正常输出。
    expect(
      aggregateTurnTokens([step0Done], { inputTokens: 800, outputTokens: 120 }, "completed"),
    ).toEqual({ inputTokens: 800, outputTokens: 120 });
    expect(
      aggregateTurnTokens(cancelledNoUsage, { inputTokens: 9, outputTokens: 1 }, "cancelled"),
    ).toEqual({ inputTokens: 9, outputTokens: 1 });
    expect(formatStepStatusLabel([step0Done], "completed")).toBe("已完成 1 步");
    expect(formatStepStatusLabel([step0Done], "cancelled")).toBe("已停止 1 步");
    expect(formatStepStatusLabel([step0Done], "failed")).toBe("未完成 1 步");
    expect(formatStepStatusLabel([step0Done], "max_steps_exceeded")).toBe("已达步数上限 1 步");
  });

  it("isStepWaitingForFirstToken 严守全部负向守卫（缺 startedAtMs/已锁首字/模型已结束/已有正文思考加密思考或工具）", () => {
    const base: TimelineStep = {
      id: "r:step:0",
      stepIndex: 0,
      startedAtMs: 1000,
      toolCalls: [],
      status: "running",
    };
    expect(isStepWaitingForFirstToken(base)).toBe(true);
    expect(isStepWaitingForFirstToken({ ...base, status: "completed" })).toBe(false);
    expect(
      isStepWaitingForFirstToken({ id: "r:step:0", stepIndex: 0, toolCalls: [], status: "running" }),
    ).toBe(false);
    expect(isStepWaitingForFirstToken({ ...base, firstTokenMs: 250 })).toBe(false);
    expect(isStepWaitingForFirstToken({ ...base, modelDurationMs: 600 })).toBe(false);
    expect(isStepWaitingForFirstToken({ ...base, thinkingText: "想" })).toBe(false);
    expect(isStepWaitingForFirstToken({ ...base, hasRedactedThinking: true })).toBe(false);
    expect(isStepWaitingForFirstToken({ ...base, text: "答" })).toBe(false);
    expect(
      isStepWaitingForFirstToken({
        ...base,
        toolCalls: [{ toolUseId: "t1", toolName: "file_read", arguments: { path: "a.rs" }, status: "running" }],
      }),
    ).toBe(false);
  });

  it("resolveStreamingPhase 严格按 5 阶段优先级推导（审批 > 工具 > 等待模型响应 > 思考 > 生成）", () => {
    const runningToolStep: TimelineStep = {
      id: "r:step:0",
      stepIndex: 0,
      startedAtMs: 1000,
      toolCalls: [
        { toolUseId: "t1", toolName: "terminal_exec", arguments: { command: "cargo test" }, status: "running" },
      ],
      status: "running",
    };

    // 1. 待审批最高优先级，即使同时存在运行工具/正文。
    expect(
      resolveStreamingPhase({ content: "已有正文", isThinking: true, steps: [runningToolStep] }, true),
    ).toBe("等待审批");

    // 2. 运行中工具动作。
    expect(
      resolveStreamingPhase({ content: "", isThinking: false, steps: [runningToolStep] }, false),
    ).toBe("正在运行 cargo test");

    // 3. 等待模型响应（无步骤空内容，或最新步处于 running 且尚未产生任何内容/工具/首字）。
    expect(resolveStreamingPhase({ content: "", isThinking: false, steps: [] }, false)).toBe("等待模型响应");
    expect(
      resolveStreamingPhase(
        {
          content: "",
          isThinking: false,
          steps: [{ id: "r:step:0", stepIndex: 0, startedAtMs: 1000, toolCalls: [], status: "running" }],
        },
        false,
      ),
    ).toBe("等待模型响应");

    // 4. 正在思考（无步骤 isThinking，或最新步含 thinkingText / hasRedactedThinking 且无正文）。
    expect(resolveStreamingPhase({ content: "", isThinking: true, steps: [] }, false)).toBe("正在思考");
    expect(
      resolveStreamingPhase(
        {
          content: "",
          isThinking: false,
          steps: [
            {
              id: "r:step:0",
              stepIndex: 0,
              startedAtMs: 1000,
              hasRedactedThinking: true,
              toolCalls: [],
              status: "running",
            },
          ],
        },
        false,
      ),
    ).toBe("正在思考");

    // 5. 正在生成（已锁首字或已出正文）。
    expect(resolveStreamingPhase({ content: "你好", isThinking: false, steps: [] }, false)).toBe("正在生成");
    expect(
      resolveStreamingPhase(
        {
          content: "",
          isThinking: false,
          steps: [
            {
              id: "r:step:0",
              stepIndex: 0,
              startedAtMs: 1000,
              firstTokenMs: 320,
              text: "你好",
              toolCalls: [],
              status: "running",
            },
          ],
        },
        false,
      ),
    ).toBe("正在生成");
  });

  it("T-040 多步含中间正文后进入后续步思考（thinkingText / redacted_thinking）仍判定为正在思考", () => {
    const step0WithText: TimelineStep = {
      id: "r:step:0",
      stepIndex: 0,
      text: "先查看配置文件",
      toolCalls: [
        { toolUseId: "t0", toolName: "file_read", arguments: { path: "Cargo.toml" }, status: "completed" },
      ],
      status: "completed",
    };

    // 第 1 步已产出中间正文使 message.content 非空，第 2 步运行中仅收到 thinking_delta：必须判定为“正在思考”。
    expect(
      resolveStreamingPhase(
        {
          content: "先查看配置文件",
          isThinking: true,
          steps: [
            step0WithText,
            {
              id: "r:step:1",
              stepIndex: 1,
              startedAtMs: 2000,
              thinkingText: "分析依赖版本",
              toolCalls: [],
              status: "running",
            },
          ],
        },
        false,
      ),
    ).toBe("正在思考");

    // 第 2 步仅收到 redacted_thinking 且尚未产出正文：同样必须判定为“正在思考”。
    expect(
      resolveStreamingPhase(
        {
          content: "先查看配置文件",
          isThinking: false,
          steps: [
            step0WithText,
            {
              id: "r:step:1",
              stepIndex: 1,
              startedAtMs: 2000,
              hasRedactedThinking: true,
              toolCalls: [],
              status: "running",
            },
          ],
        },
        false,
      ),
    ).toBe("正在思考");

    // 第 2 步开始产出正文后立即切回“正在生成”（即使随后继续收到 thinking_delta）。
    expect(
      resolveStreamingPhase(
        {
          content: "先查看配置文件\n\n核对完毕",
          isThinking: true,
          steps: [
            step0WithText,
            {
              id: "r:step:1",
              stepIndex: 1,
              startedAtMs: 2000,
              thinkingText: "补充核验",
              text: "核对完毕",
              toolCalls: [],
              status: "running",
            },
          ],
        },
        false,
      ),
    ).toBe("正在生成");
  });

  it("T-052 applyStepEvent 记录思考瞬态起止耗时，stripLiveOutput 与 closeRunningSteps 完整剥离", () => {
    let steps = applyStepEvent([], "run-think", { type: "step_started", stepIndex: 0 }, 1000);
    steps = applyStepEvent(
      steps,
      "run-think",
      { type: "thinking_delta", stepIndex: 0, blockIndex: 0, delta: "先分析" },
      1200,
    );
    expect(steps[0]?.thinkingStartedAtMs).toBe(1200);
    expect(steps[0]?.thinkingDurationMs).toBeUndefined();

    // 后续思考增量不覆写起点。
    steps = applyStepEvent(
      steps,
      "run-think",
      { type: "thinking_delta", stepIndex: 0, blockIndex: 0, delta: "再定位" },
      1900,
    );
    expect(steps[0]?.thinkingStartedAtMs).toBe(1200);

    // 收到正文增量时冻结思考耗时（2500 - 1200 = 1300ms），step_finished 保留 thinkingDurationMs 供同轮过程流展示。
    steps = applyStepEvent(
      steps,
      "run-think",
      { type: "text_delta", stepIndex: 0, blockIndex: 1, delta: "开始执行" },
      2500,
    );
    expect(steps[0]?.thinkingDurationMs).toBe(1300);

    steps = applyStepEvent(
      steps,
      "run-think",
      {
        type: "step_finished",
        stepIndex: 0,
        durationMs: 1800,
        usage: { inputTokens: 100, outputTokens: 40 },
      },
      2800,
    );
    expect(steps[0]?.thinkingDurationMs).toBe(1300);
    expect("thinkingStartedAtMs" in (steps[0] ?? {})).toBe(false);

    // stripLiveOutput 与 closeRunningSteps 必须彻底清理思考瞬态计时字段。
    const stripped = stripLiveOutput(steps);
    expect("thinkingStartedAtMs" in (stripped[0] ?? {})).toBe(false);
    expect("thinkingDurationMs" in (stripped[0] ?? {})).toBe(false);

    const closed = closeRunningSteps(steps, "completed");
    expect("thinkingStartedAtMs" in (closed[0] ?? {})).toBe(false);
    expect("thinkingDurationMs" in (closed[0] ?? {})).toBe(false);

    // 思考后直接发起 tool_call_started（无前置 text_delta）：同样冻结 thinkingDurationMs。
    let toolThink = applyStepEvent([], "run-th-tool", { type: "step_started", stepIndex: 0 }, 2000);
    toolThink = applyStepEvent(
      toolThink,
      "run-th-tool",
      { type: "thinking_delta", stepIndex: 0, blockIndex: 0, delta: "直接调工具" },
      2100,
    );
    toolThink = applyStepEvent(
      toolThink,
      "run-th-tool",
      {
        type: "tool_call_started",
        stepIndex: 0,
        toolUseId: "tu-th",
        toolName: "file_read",
        arguments: { path: "README.md" },
      },
      2950,
    );
    expect(toolThink[0]?.thinkingDurationMs).toBe(850);

    // 思考后仅收到 model_finished（无 text_delta 与工具）：同样冻结 thinkingDurationMs。
    let modelThink = applyStepEvent([], "run-th-model", { type: "step_started", stepIndex: 0 }, 3000);
    modelThink = applyStepEvent(
      modelThink,
      "run-th-model",
      { type: "thinking_delta", stepIndex: 0, blockIndex: 0, delta: "仅思考完结" },
      3200,
    );
    modelThink = applyStepEvent(
      modelThink,
      "run-th-model",
      {
        type: "model_finished",
        stepIndex: 0,
        modelDurationMs: 600,
        usage: { inputTokens: 10, outputTokens: 5 },
      },
      3800,
    );
    expect(modelThink[0]?.thinkingDurationMs).toBe(600);

    // 仅 redacted_thinking：初始化 thinkingStartedAtMs，且在 stripLiveOutput 与 closeRunningSteps 中完整剥离。
    let redactedThink = applyStepEvent([], "run-th-red", { type: "step_started", stepIndex: 0 }, 4000);
    redactedThink = applyStepEvent(
      redactedThink,
      "run-th-red",
      { type: "redacted_thinking", stepIndex: 0, blockIndex: 0 },
      4150,
    );
    expect(redactedThink[0]?.thinkingStartedAtMs).toBe(4150);
    expect("thinkingStartedAtMs" in (stripLiveOutput(redactedThink)[0] ?? {})).toBe(false);
    expect("thinkingStartedAtMs" in (closeRunningSteps(redactedThink, "cancelled")[0] ?? {})).toBe(false);
  });

  it("hasTimelineCarryingChatError 仅在最新失败步已展示同一错误且无需输入舱快捷修复按钮时收口", () => {
    const providerErr = { code: "PROVIDER_ERROR" as const, message: "上游返回 503", retryable: true };
    const missingKeyErr = { code: "MISSING_API_KEY" as const, message: "尚未配置密钥", retryable: false };

    // 无步骤或无错误不收口。
    expect(hasTimelineCarryingChatError([], providerErr)).toBe(false);
    expect(
      hasTimelineCarryingChatError(
        [{ id: "a1", role: "assistant", content: "", status: "failed" }],
        providerErr,
      ),
    ).toBe(false);

    // 异常行已承接相同错误 -> 收口输入舱重复横幅。
    expect(
      hasTimelineCarryingChatError(
        [
          {
            id: "a2",
            role: "assistant",
            content: "",
            status: "failed",
            steps: [
              { id: "r:step:0", stepIndex: 0, toolCalls: [], status: "failed", error: "上游返回 503" },
            ],
          },
        ],
        providerErr,
      ),
    ).toBe(true);

    // 需要“前往设置”等修复按钮的错误仍保留输入舱横幅。
    expect(
      hasTimelineCarryingChatError(
        [
          {
            id: "a3",
            role: "assistant",
            content: "",
            status: "failed",
            steps: [
              { id: "r:step:0", stepIndex: 0, toolCalls: [], status: "failed", error: "尚未配置密钥" },
            ],
          },
        ],
        missingKeyErr,
      ),
    ).toBe(false);

    // 运行中工具被失败收口带入同文错误 -> 收口输入舱重复横幅；工具出参为不同错误时不误吞。
    expect(
      hasTimelineCarryingChatError(
        [
          {
            id: "a4",
            role: "assistant",
            content: "",
            status: "failed",
            steps: [
              {
                id: "r:step:0",
                stepIndex: 0,
                status: "failed",
                error: "磁盘只读",
                toolCalls: [
                  {
                    toolUseId: "tu-1",
                    toolName: "file_write",
                    arguments: {},
                    status: "error",
                    output: { content: [{ type: "text", text: "磁盘只读" }], isError: true },
                  },
                ],
              },
            ],
          },
        ],
        { code: "INTERNAL_ERROR", message: "磁盘只读", retryable: false },
      ),
    ).toBe(true);

    expect(
      hasTimelineCarryingChatError(
        [
          {
            id: "a5",
            role: "assistant",
            content: "",
            status: "failed",
            steps: [
              {
                id: "r:step:0",
                stepIndex: 0,
                status: "failed",
                error: "Trace 写入失败",
                toolCalls: [
                  {
                    toolUseId: "tu-2",
                    toolName: "file_write",
                    arguments: {},
                    status: "error",
                    output: { content: [{ type: "text", text: "磁盘只读" }], isError: true },
                  },
                ],
              },
            ],
          },
        ],
        { code: "STORAGE_ERROR", message: "Trace 写入失败", retryable: false },
      ),
    ).toBe(false);

    // terminal_exec 规范出参只渲染“退出码 1”，即使 stderr 含相同串也不得抑制输入舱横幅。
    expect(
      hasTimelineCarryingChatError(
        [
          {
            id: "a6",
            role: "assistant",
            content: "",
            status: "failed",
            steps: [
              {
                id: "r:step:0",
                stepIndex: 0,
                status: "failed",
                error: "上游返回 503",
                toolCalls: [
                  {
                    toolUseId: "tu-term",
                    toolName: "terminal_exec",
                    arguments: { command: "curl x" },
                    status: "error",
                    output: {
                      content: [{ type: "text", text: "exit_code: 1\nstderr:\n上游返回 503" }],
                      isError: true,
                    },
                  },
                ],
              },
            ],
          },
        ],
        providerErr,
      ),
    ).toBe(false);

    // 工具多行出参仅在次行包含错误串时（工具行只显示首行），不得抑制输入舱横幅。
    expect(
      hasTimelineCarryingChatError(
        [
          {
            id: "a7",
            role: "assistant",
            content: "",
            status: "failed",
            steps: [
              {
                id: "r:step:0",
                stepIndex: 0,
                status: "failed",
                error: "上游返回 503",
                toolCalls: [
                  {
                    toolUseId: "tu-multi",
                    toolName: "file_read",
                    arguments: { path: "a.txt" },
                    status: "error",
                    output: {
                      content: [{ type: "text", text: "第一行工具说明\n上游返回 503" }],
                      isError: true,
                    },
                  },
                ],
              },
            ],
          },
        ],
        providerErr,
      ),
    ).toBe(false);

    // 无出参报错工具附带 denied 审批卡时优先显示拒绝原因，不得吞掉步级错误。
    expect(
      hasTimelineCarryingChatError(
        [
          {
            id: "a8",
            role: "assistant",
            content: "",
            status: "failed",
            runId: "run-denied",
            steps: [
              {
                id: "run-denied:step:0",
                stepIndex: 0,
                status: "failed",
                error: "上游返回 503",
                toolCalls: [
                  {
                    toolUseId: "tu-denied",
                    toolName: "file_write",
                    arguments: { path: "a.txt" },
                    status: "error",
                  },
                ],
              },
            ],
          },
        ],
        providerErr,
        [
          {
            sessionId: "sess-1",
            runId: "run-denied",
            stepIndex: 0,
            toolUseId: "tu-denied",
            toolName: "file_write",
            arguments: { path: "a.txt" },
            reason: "路径受限",
            riskLevel: "medium",
            status: "denied",
            resolvedReason: "用户拒绝",
          },
        ],
      ),
    ).toBe(false);

    // 多行 chatError 完整写入工具出参时：ToolRow 完整承接不截断并抑制输入舱横幅。
    const multiLineErr = {
      code: "PROVIDER_ERROR" as const,
      message: "第一行错误\n第二行详细原因",
      retryable: false,
    };
    expect(
      hasTimelineCarryingChatError(
        [
          {
            id: "a9",
            role: "assistant",
            content: "",
            status: "failed",
            steps: [
              {
                id: "r:step:0",
                stepIndex: 0,
                status: "failed",
                error: multiLineErr.message,
                toolCalls: [
                  {
                    toolUseId: "tu-full-multi",
                    toolName: "file_write",
                    arguments: { path: "a.txt" },
                    status: "error",
                    output: {
                      content: [{ type: "text", text: multiLineErr.message }],
                      isError: true,
                    },
                  },
                ],
              },
            ],
          },
        ],
        multiLineErr,
      ),
    ).toBe(true);
  });
});
