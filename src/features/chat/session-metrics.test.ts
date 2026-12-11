// @vitest-environment node
import { describe, expect, it } from "vitest";

import type { TimelineStep } from "@/types/ui-chat";

import {
  computeSessionMetrics,
  formatSessionCostTitle,
  formatSessionDuration,
  formatSessionDurationTitle,
  formatSessionRateTitle,
} from "./metrics/session-metrics";

function makeStep(overrides: Partial<TimelineStep> = {}): TimelineStep {
  return {
    id: "run:step:0",
    stepIndex: 0,
    status: "completed",
    toolCalls: [],
    ...overrides,
  };
}

describe("session-metrics 会话级指标聚合与格式化", () => {
  it("formatSessionDuration 覆盖 ms / s / m / h 自适应格式与四舍五入进位边界", () => {
    expect(formatSessionDuration(0)).toBe("0ms");
    expect(formatSessionDuration(420)).toBe("420ms");
    expect(formatSessionDuration(999.6)).toBe("1.0s");
    expect(formatSessionDuration(18_400)).toBe("18.4s");
    expect(formatSessionDuration(59_940)).toBe("59.9s");
    expect(formatSessionDuration(59_960)).toBe("1m 00s");
    expect(formatSessionDuration(84_000)).toBe("1m 24s");
    expect(formatSessionDuration(135_000)).toBe("2m 15s");
    expect(formatSessionDuration(3_599_400)).toBe("59m 59s");
    expect(formatSessionDuration(3_599_600)).toBe("1h 00m");
    expect(formatSessionDuration(3_912_000)).toBe("1h 05m");
    expect(formatSessionDuration(-50)).toBe("0ms");
  });

  it("formatSessionDurationTitle 在 1 小时及以上保留秒级精度并附统计步数", () => {
    expect(formatSessionDurationTitle({ totalMs: 84_000, steps: 4 })).toBe(
      "本会话累计执行耗时 1m 24s（统计 4 步）",
    );
    expect(formatSessionDurationTitle({ totalMs: 3_912_000, steps: 12 })).toBe(
      "本会话累计执行耗时 1h 05m 12s（统计 12 步）",
    );
  });

  it("跨多轮汇总累计耗时、加权纯生成速率与缓存命中率，跳过 running 步骤与流中 liveUsage", () => {
    const messages = [
      { steps: [] },
      {
        steps: [
          makeStep({
            durationMs: 1_500,
            firstTokenMs: 400,
            modelDurationMs: 1_400, // decode = 1000ms
            usage: { inputTokens: 900, outputTokens: 200, cacheReadTokens: 420, cacheCreationTokens: 80 },
          }),
          makeStep({
            stepIndex: 1,
            status: "failed",
            durationMs: 700,
            // 无模型耗时与缓存读：计入耗时，但不稀释速率与缓存分母。
            usage: { inputTokens: 200, outputTokens: 0 },
          }),
        ],
      },
      {
        steps: [
          makeStep({
            durationMs: 2_200,
            firstTokenMs: 300,
            modelDurationMs: 1_300, // decode = 1000ms
            usage: { inputTokens: 1_500, outputTokens: 100, cacheReadTokens: 1_000 },
          }),
          makeStep({
            stepIndex: 1,
            status: "running",
            durationMs: 9_999,
            firstTokenMs: 100,
            modelDurationMs: 500,
            usage: { inputTokens: 5_000, outputTokens: 500, cacheReadTokens: 4_500 },
            liveUsage: { inputTokens: 5_000, outputTokens: 500, cacheReadTokens: 4_500 },
          }),
        ],
      },
    ];

    const metrics = computeSessionMetrics(messages);
    expect(metrics).not.toBeNull();
    expect(metrics?.duration).toEqual({ totalMs: 4_400, steps: 3 });
    expect(metrics?.outputRate).toEqual({
      rate: 150,
      outputTokens: 300,
      decodeMs: 2_000,
      steps: 2,
    });
    expect(metrics?.cache).toEqual({
      cacheReadTokens: 1_420,
      inputTokens: 2_400,
      cacheCreationTokens: 80,
      steps: 2,
    });
    expect(metrics?.outputRate && formatSessionRateTitle(metrics.outputRate)).toBe(
      "本会话平均速率 150.0 tok/s：下行 300 / 纯生成 2.0s（统计 2 步）",
    );
  });

  it("空会话或仅运行中/无权威字段步骤返回 null，避免误显占位或 0%", () => {
    expect(computeSessionMetrics([])).toBeNull();
    expect(computeSessionMetrics([{}, { steps: [] }])).toBeNull();
    expect(
      computeSessionMetrics([
        {
          steps: [
            makeStep({
              status: "running",
              liveUsage: { inputTokens: 1_000, outputTokens: 80, cacheReadTokens: 500 },
            }),
          ],
        },
      ]),
    ).toBeNull();
    expect(computeSessionMetrics([{ steps: [makeStep({ durationMs: Number.NaN })] }])).toBeNull();
    expect(computeSessionMetrics([{ steps: [makeStep({ durationMs: 1_000 })] }])?.outputRate).toBeUndefined();
  });

  it("跨步骤与压缩聚合会话累计费用：区分 $0 免费与未知省略，混合未定价给出精确覆盖统计与提示", () => {
    // 1. 仅未定价消耗步且无压缩计费：cost 为 undefined
    expect(
      computeSessionMetrics([
        { steps: [makeStep({ stopReason: { kind: "end_turn" }, usage: { inputTokens: 100, outputTokens: 20 } })] },
      ]),
    ).toBeNull();

    // 2. 免费 $0 步骤：保留 totalMicroUsd = 0，不省略
    const freeMetrics = computeSessionMetrics([
      { steps: [makeStep({ costMicroUsd: 0, stopReason: { kind: "end_turn" } })] },
    ]);
    expect(freeMetrics?.cost).toEqual({
      totalMicroUsd: 0,
      pricedSteps: 1,
      unpricedSteps: 0,
      pricedCompactions: 0,
      unpricedCompactions: 0,
    });
    expect(freeMetrics?.cost && formatSessionCostTitle(freeMetrics.cost)).toBe(
      "本会话累计费用 $0（统计 1 步）",
    );

    // 3. 混合计费（含 running 忽略、已定价压缩、未定价有响应步、零用量 401 报错步、未定价有 usage 压缩）
    const mixed = computeSessionMetrics(
      [
        {
          steps: [
            makeStep({ costMicroUsd: 700, stopReason: { kind: "tool_use" }, usage: { inputTokens: 200, outputTokens: 40 } }),
            makeStep({ stepIndex: 1, stopReason: { kind: "end_turn" }, usage: { inputTokens: 100, outputTokens: 20 } }),
            makeStep({ stepIndex: 2, status: "failed", usage: { inputTokens: 0, outputTokens: 0 } }),
            makeStep({ stepIndex: 3, status: "running", costMicroUsd: 99_999 }),
          ],
        },
      ],
      [
        { costMicroUsd: 550, usage: { inputTokens: 150, outputTokens: 20 } },
        { usage: { inputTokens: 120, outputTokens: 10 } },
        {},
      ],
    );
    expect(mixed?.cost).toEqual({
      totalMicroUsd: 1_250,
      pricedSteps: 1,
      unpricedSteps: 1,
      pricedCompactions: 1,
      unpricedCompactions: 1,
    });
    expect(mixed?.cost && formatSessionCostTitle(mixed.cost)).toBe(
      "本会话累计费用 $0.00125（仅统计已定价步骤：已统计 1 步 与 1 次压缩，另有 1 步 与 1 次压缩未定价）",
    );

    // 4. 所有步骤均未定价但存在 1 次已定价压缩时，仍聚合输出 cost 与 unpricedSteps
    const compactionOnly = computeSessionMetrics(
      [{ steps: [makeStep({ stopReason: { kind: "end_turn" } })] }],
      [{ costMicroUsd: 500, usage: { inputTokens: 80, outputTokens: 10 } }],
    );
    expect(compactionOnly?.cost).toEqual({
      totalMicroUsd: 500,
      pricedSteps: 0,
      unpricedSteps: 1,
      pricedCompactions: 1,
      unpricedCompactions: 0,
    });
  });
});
