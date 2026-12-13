// @vitest-environment node
import { describe, expect, it } from "vitest";

import type { ChatStreamEvent, TraceStepDto } from "@/types/ipc-chat";
import type { ApprovalCardItem, TimelineStep } from "@/types/ui-chat";

import {
  assignApprovalsToSteps,
  buildStepRows,
  hasTimelineCarryingChatError,
  resolveTurnPresentation,
  type TimelineRow,
} from "./timeline/step-projection";
import {
  applyStepEvent,
  joinStepTexts,
  mergeTerminalSteps,
  stripLiveOutput,
} from "./timeline/step-reducer";

function buildTimelineRows(steps: readonly TimelineStep[]): TimelineRow[] {
  return steps.flatMap((step) => buildStepRows(step, { hideText: true }));
}

function reduce(events: ChatStreamEvent[], runId = "run-1"): TimelineStep[] {
  return events.reduce<TimelineStep[]>((steps, event) => applyStepEvent(steps, runId, event), []);
}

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

    // 失败步无推理无工具时补 model + abnormal；cancelled 工具即便带 isError=true 仍由该工具行承接中止，不补 abnormal。
    expect(
      buildTimelineRows([
        { id: "f-empty", stepIndex: 0, toolCalls: [], status: "failed", error: "超时" },
      ]).map((row) => row.kind),
    ).toEqual(["model", "abnormal"]);
    expect(
      buildTimelineRows([
        {
          id: "c-err",
          stepIndex: 1,
          toolCalls: [
            {
              toolUseId: "tu-c",
              toolName: "exec",
              arguments: {},
              status: "cancelled",
              output: { content: [{ type: "text", text: "exit 1" }], isError: true },
            },
          ],
          status: "cancelled",
        },
      ]).map((row) => row.kind),
    ).toEqual(["tool"]);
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
            toolCalls: [{ toolUseId: "t1", toolName: "read", arguments: {}, status: "completed" }],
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
            toolCalls: [{ toolUseId: "t1", toolName: "read", arguments: {}, status: "completed" }],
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
      toolName: "exec",
      arguments: { command: "cargo test" },
      reason: "需审批",
      rememberOptions: [],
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
        costMicroUsd: 0,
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
      costMicroUsd: 0,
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
            toolName: "read",
            arguments: { path: "a.rs" },
            output: { content: [{ type: "text", text: "1| ok" }], isError: false },
            status: "completed",
          },
          {
            toolUseId: "tu-cut",
            toolName: "exec",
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
          { toolUseId: "tu-done", toolName: "read", arguments: { path: "a.rs" }, status: "completed" },
          { toolUseId: "tu-cut", toolName: "exec", arguments: { command: "sleep 60" }, status: "cancelled" },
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

});

describe("hasTimelineCarryingChatError 错误收口判定", () => {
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
                    toolName: "write",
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
                    toolName: "write",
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

    // exec 规范出参只渲染“退出码 1”，即使包含相同串也不得抑制输入舱横幅。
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
                    toolName: "exec",
                    arguments: { command: "curl x" },
                    status: "error",
                    output: {
                      content: [{ type: "text", text: "exit 1\n上游返回 503" }],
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
                    toolName: "read",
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
                    toolName: "write",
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
            toolName: "write",
            arguments: { path: "a.txt" },
            reason: "路径受限",
            rememberOptions: [],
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
                    toolName: "write",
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
