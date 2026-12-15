// @vitest-environment node
import { describe, expect, it } from "vitest";

import type { ChatStreamEvent } from "@/types/ipc-chat";
import type { TimelineStep } from "@/types/ui-chat";

import { describeRunningAction } from "./timeline/step-projection";
import {
  applyStepEvent,
  closeRunningSteps,
  LIVE_OUTPUT_MAX_CODE_UNITS,
  liveStepId,
  stripLiveOutput,
} from "./timeline/step-reducer";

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
        toolName: "read",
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
    const ignoredEvents: ChatStreamEvent[] = [
      {
        type: "user_message_committed",
        messageId: "s1:msg:0",
        turnSeq: 0,
        createdAtMs: 1_733_100_010_000,
      },
      {
        type: "run_finished",
        outcome: "completed",
        usage: { inputTokens: 1, outputTokens: 1 },
        finishedAtMs: 1_733_100_030_000,
      },
      {
        type: "context_status_updated",
        stepIndex: 0,
        status: {
          usedTokens: 100,
          breakdown: {
            systemTokens: 10,
            toolsTokens: 10,
            summaryTokens: 0,
            conversationTokens: 80,
            toolIoTokens: 0,
            mediaTokens: 0,
          },
          windowTokens: 1000,
          windowTokensKnown: true,
          inputBudgetTokens: 900,
          autoCompactThresholdTokens: 800,
          usageSource: "exact",
          compactionRecommended: false,
          appliedMicroPrune: false,
          appliedHardTruncate: false,
        },
      },
      { type: "context_compaction_started", triggerKind: "auto" },
      {
        type: "context_compacted",
        compaction: {
          id: "cmp-1",
          sessionId: "s1",
          anchorTurnSeq: 0,
          sourceMaxSeq: 1,
          firstKeptSeq: 2,
          summaryText: "摘要",
          triggerKind: "auto",
          tokensBefore: 100,
          tokensAfter: 20,
          readFiles: [],
          modifiedFiles: [],
          createdAtMs: 1_733_100_020_000,
        },
      },
      { type: "context_compaction_failed", triggerKind: "auto", error: "失败" },
    ];
    for (const event of ignoredEvents) {
      expect(applyStepEvent(before, "run-1", event), event.type).toEqual(before);
    }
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
    const step = closed[0] as TimelineStep;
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
    const step: TimelineStep = {
      id: "s",
      stepIndex: 0,
      toolCalls: [
        { toolUseId: "a", toolName: "run_cmd", arguments: {}, status: "error" },
        { toolUseId: "b", toolName: "run_cmd", arguments: {}, status: "error" },
      ],
      status: "running",
    };
    const closed = closeRunningSteps([step], "cancelled")[0] as TimelineStep;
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

describe("tool_output_delta 实时输出归并、尾部 64 KiB 截断与生命周期", () => {
  it("按到达顺序追加双通道增量，tool_call_finished 时彻底删除 liveOutput", () => {
    const runningSteps = reduce([
      {
        type: "tool_call_started",
        stepIndex: 0,
        toolUseId: "tu-exec",
        toolName: "exec",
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
      toolName: "exec",
      output: { content: [{ type: "text", text: "exit 0\nok\n" }], isError: false },
      durationMs: 220,
    });
    const call = finished[0]?.toolCalls[0];
    expect(call?.status).toBe("completed");
    expect("liveOutput" in (call ?? {})).toBe(false);
    expect(call?.output?.content).toEqual([{ type: "text", text: "exit 0\nok\n" }]);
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
        toolName: "exec",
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
        toolName: "exec",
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

describe("T-039/T-052 实时进度、审批等待计时与思考瞬态生命周期", () => {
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
        toolName: "exec",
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
        toolName: "exec",
        arguments: { command: "cargo test" },
        reason: "需要确认",
        rememberOptions: [],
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
        toolName: "exec",
        arguments: { command: "cargo test" },
        reason: "重复通知",
        rememberOptions: [],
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
        toolName: "read",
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

  it("tool_call_finished 保留 displayText 且 stripLiveOutput 仅剥离实时流视图字段（T-093）", () => {
    const steps = reduce([
      { type: "step_started", stepIndex: 0 },
      {
        type: "tool_call_started",
        stepIndex: 0,
        toolUseId: "tu-term",
        toolName: "exec",
        arguments: { command: "echo ok" },
      },
      {
        type: "tool_output_delta",
        stepIndex: 0,
        toolUseId: "tu-term",
        channel: "stdout",
        text: "\u001b[32mok\u001b[0m\n",
      },
    ]);
    expect(steps[0]?.toolCalls[0]?.liveOutput?.text).toBe("\u001b[32mok\u001b[0m\n");

    const finished = applyStepEvent(steps, "run-1", {
      type: "tool_call_finished",
      stepIndex: 0,
      toolUseId: "tu-term",
      toolName: "exec",
      output: {
        content: [{ type: "text", text: "exit 0\nok" }],
        isError: false,
        displayText: "\u001b[32mok\u001b[0m",
      },
      durationMs: 320,
    });
    expect(finished[0]?.toolCalls[0]?.output?.displayText).toBe("\u001b[32mok\u001b[0m");
    expect(finished[0]?.toolCalls[0]?.status).toBe("completed");

    const stripped = stripLiveOutput(finished);
    expect("liveOutput" in (stripped[0]?.toolCalls[0] ?? {})).toBe(false);
    expect(stripped[0]?.toolCalls[0]?.output?.displayText).toBe("\u001b[32mok\u001b[0m");
  });

  it("step_finished 保留费用 costMicroUsd（含 $0 免费步），stripLiveOutput 原样保留", () => {
    const usage = { inputTokens: 1, outputTokens: 1 };
    const billed = reduce([
      { type: "step_started", stepIndex: 0 },
      { type: "step_finished", stepIndex: 0, durationMs: 500, usage, costMicroUsd: 700 },
      { type: "step_started", stepIndex: 1 },
      { type: "step_finished", stepIndex: 1, durationMs: 300, usage, costMicroUsd: 0 },
    ]);
    expect(billed.map((s) => s.costMicroUsd)).toEqual([700, 0]);
    expect(stripLiveOutput(billed).map((s) => s.costMicroUsd)).toEqual([700, 0]);
  });

  it("step_attempt_failed 记录失败尝试，step_retry_scheduled(resetDraft) 清空残字，收口与剥离清除 retryWait（T-168）", () => {
    let steps = applyStepEvent([], "run-r", { type: "step_started", stepIndex: 0, model: "gpt-5" }, 1000);
    steps = applyStepEvent(steps, "run-r", { type: "thinking_delta", stepIndex: 0, blockIndex: 0, delta: "半截思考" }, 1050);
    steps = applyStepEvent(steps, "run-r", { type: "text_delta", stepIndex: 0, blockIndex: 0, delta: "半截正文" }, 1100);
    steps = applyStepEvent(
      steps,
      "run-r",
      {
        type: "step_attempt_failed",
        stepIndex: 0,
        attemptIndex: 0,
        model: "gpt-5",
        recovery: "transient_transport",
        errorCode: "stream_idle_timeout",
        errorMessage: "流超时",
        hadPartialOutput: true,
        durationMs: 200,
        firstTokenMs: 50,
      },
      1200,
    );
    steps = applyStepEvent(
      steps,
      "run-r",
      {
        type: "step_retry_scheduled",
        stepIndex: 0,
        attemptIndex: 1,
        maxAttempts: 5,
        delayMs: 1500,
        reason: "连接超时",
        recovery: "transient_transport",
        resetDraft: true,
      },
      1210,
    );

    expect(steps[0]?.attempts).toHaveLength(1);
    expect(steps[0]?.attempts?.[0]).toMatchObject({ attemptIndex: 0, status: "failed", errorCode: "stream_idle_timeout" });
    expect(steps[0]?.text).toBeUndefined();
    expect(steps[0]?.textBlocks).toBeUndefined();
    expect(steps[0]?.thinkingText).toBeUndefined();
    expect(steps[0]?.retryWait).toMatchObject({
      attemptIndex: 1,
      maxAttempts: 5,
      delayMs: 1500,
      scheduledAtMs: 1210,
      reason: "连接超时",
    });

    // 再次排期重试时更新 scheduledAtMs 并完整保留历史 attempts 记录（T-171）。
    const rescheduled = applyStepEvent(
      steps,
      "run-r",
      {
        type: "step_retry_scheduled",
        stepIndex: 0,
        attemptIndex: 2,
        maxAttempts: 5,
        delayMs: 3000,
        reason: "上游限流",
        recovery: "rate_limited_or_overloaded",
        resetDraft: false,
      },
      2800,
    );
    expect(rescheduled[0]?.retryWait).toMatchObject({
      attemptIndex: 2,
      maxAttempts: 5,
      delayMs: 3000,
      scheduledAtMs: 2800,
      reason: "上游限流",
    });
    expect(rescheduled[0]?.attempts).toHaveLength(1);

    // stripLiveOutput 与 closeRunningSteps 必须剥离 retryWait 但保留 attempts 审计记录。
    const stripped = stripLiveOutput(steps);
    expect("retryWait" in (stripped[0] ?? {})).toBe(false);
    expect(stripped[0]?.attempts).toHaveLength(1);
    const closed = closeRunningSteps(steps, "cancelled");
    expect("retryWait" in (closed[0] ?? {})).toBe(false);
    expect(closed[0]?.attempts).toHaveLength(1);

    const resolved = applyStepEvent(
      steps,
      "run-r",
      { type: "step_retry_resolved", stepIndex: 0, attemptIndex: 1, resolution: "skipped_wait" },
      1300,
    );
    expect(resolved[0]?.retryWait).toBeUndefined();
  });

});
