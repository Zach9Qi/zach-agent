// @vitest-environment node
import { describe, expect, it } from "vitest";

import type { TokenUsageDto } from "@/types/ipc-chat";
import type { TimelineStep } from "@/types/ui-chat";

import {
  formatCacheHitRate,
  formatCacheHitTitle,
  sessionCacheStats,
  stepCacheStats,
  turnCacheStats,
} from "./metrics/cache-stats";

function step(usage?: TokenUsageDto, liveUsage?: TimelineStep["liveUsage"]): Pick<TimelineStep, "usage" | "liveUsage"> {
  return {
    ...(usage !== undefined ? { usage } : {}),
    ...(liveUsage !== undefined ? { liveUsage } : {}),
  };
}

describe("stepCacheStats 单步缓存统计", () => {
  it("权威 usage 上报缓存读时返回读写与总上行", () => {
    expect(
      stepCacheStats(
        step({ inputTokens: 900, outputTokens: 200, cacheReadTokens: 420, cacheCreationTokens: 80 }),
      ),
    ).toEqual({ cacheReadTokens: 420, inputTokens: 900, cacheCreationTokens: 80, steps: 1 });
  });

  it("OpenAI 真实上报 0 命中时保留 0，且无缓存写字段", () => {
    const stats = stepCacheStats(step({ inputTokens: 1200, outputTokens: 50, cacheReadTokens: 0 }));
    expect(stats).toEqual({ cacheReadTokens: 0, inputTokens: 1200, steps: 1 });
    expect(stats && formatCacheHitRate(stats)).toBe("0%");
  });

  it("协议未上报缓存读时返回 undefined，绝不虚构 0%", () => {
    expect(stepCacheStats(step({ inputTokens: 200, outputTokens: 100 }))).toBeUndefined();
    expect(stepCacheStats(step({ inputTokens: 200, outputTokens: 100, cacheCreationTokens: 50 }))).toBeUndefined();
    expect(stepCacheStats(step())).toBeUndefined();
  });

  it("总上行为 0 或缺失时不计算，避免除零", () => {
    expect(stepCacheStats(step({ inputTokens: 0, outputTokens: 0, cacheReadTokens: 0 }))).toBeUndefined();
    expect(stepCacheStats(step(undefined, { cacheReadTokens: 100 }))).toBeUndefined();
  });

  it("流中仅有 liveUsage 时即时统计，权威 usage 到达后以权威值为准", () => {
    const live = { inputTokens: 1500, cacheReadTokens: 1000 };
    expect(stepCacheStats(step(undefined, live))).toEqual({
      cacheReadTokens: 1000,
      inputTokens: 1500,
      steps: 1,
    });
    expect(
      stepCacheStats(step({ inputTokens: 1600, outputTokens: 10, cacheReadTokens: 1200 }, live)),
    ).toEqual({ cacheReadTokens: 1200, inputTokens: 1600, steps: 1 });
  });
});

describe("turnCacheStats 回合缓存统计", () => {
  it("按 Token 加权累加本轮权威 usage，未上报步骤不进分母，忽略流中 liveUsage", () => {
    const stats = turnCacheStats([
      step({ inputTokens: 900, outputTokens: 200, cacheReadTokens: 420, cacheCreationTokens: 80 }),
      step({ inputTokens: 200, outputTokens: 100 }),
      step(undefined, { inputTokens: 1500, cacheReadTokens: 1000 }),
      step({ inputTokens: 1500, outputTokens: 30, cacheReadTokens: 1000 }),
    ]);
    expect(stats).toEqual({ cacheReadTokens: 1420, inputTokens: 2400, cacheCreationTokens: 80, steps: 2 });
    expect(stats && formatCacheHitRate(stats)).toBe("59%");
  });

  it("多步均上报 cacheCreationTokens 时累加而非覆盖，首步缺失次步上报时正确累计且非 NaN", () => {
    const both = turnCacheStats([
      step({ inputTokens: 900, outputTokens: 100, cacheReadTokens: 420, cacheCreationTokens: 80 }),
      step({ inputTokens: 1100, outputTokens: 120, cacheReadTokens: 580, cacheCreationTokens: 50 }),
    ]);
    expect(both).toEqual({ cacheReadTokens: 1000, inputTokens: 2000, cacheCreationTokens: 130, steps: 2 });

    const laterOnly = turnCacheStats([
      step({ inputTokens: 1000, outputTokens: 50, cacheReadTokens: 400 }),
      step({ inputTokens: 1000, outputTokens: 50, cacheReadTokens: 600, cacheCreationTokens: 60 }),
    ]);
    expect(laterOnly).toEqual({ cacheReadTokens: 1000, inputTokens: 2000, cacheCreationTokens: 60, steps: 2 });
  });

  it("真实上报 0 命中时返回 0%，无可统计步骤或除零保护返回 undefined", () => {
    const zero = turnCacheStats([
      step({ inputTokens: 1200, outputTokens: 50, cacheReadTokens: 0 }),
    ]);
    expect(zero).toEqual({ cacheReadTokens: 0, inputTokens: 1200, steps: 1 });
    expect(zero && formatCacheHitRate(zero)).toBe("0%");

    expect(turnCacheStats([])).toBeUndefined();
    expect(turnCacheStats([step({ inputTokens: 300, outputTokens: 40 })])).toBeUndefined();
    expect(turnCacheStats([step({ inputTokens: 0, outputTokens: 0, cacheReadTokens: 0 })])).toBeUndefined();
  });
});

describe("sessionCacheStats 会话缓存统计", () => {
  it("按 Token 加权累加，未上报缓存的步骤不进分母", () => {
    const stats = sessionCacheStats([
      { steps: [] },
      {
        steps: [
          step({ inputTokens: 900, outputTokens: 200, cacheReadTokens: 420, cacheCreationTokens: 80 }),
          step({ inputTokens: 200, outputTokens: 100 }),
        ] as TimelineStep[],
      },
      {},
      {
        steps: [step({ inputTokens: 1500, outputTokens: 30, cacheReadTokens: 1000 })] as TimelineStep[],
      },
    ]);
    expect(stats).toEqual({ cacheReadTokens: 1420, inputTokens: 2400, cacheCreationTokens: 80, steps: 2 });
    expect(stats && formatCacheHitRate(stats)).toBe("59%");

    // 跨消息多步均有缓存写以及首消息无缓存写、后消息有缓存写均须正确累加。
    const multiWrite = sessionCacheStats([
      { steps: [step({ inputTokens: 1000, outputTokens: 10, cacheReadTokens: 500 })] as TimelineStep[] },
      {
        steps: [
          step({ inputTokens: 1000, outputTokens: 10, cacheReadTokens: 500, cacheCreationTokens: 80 }),
          step({ inputTokens: 1000, outputTokens: 10, cacheReadTokens: 500, cacheCreationTokens: 50 }),
        ] as TimelineStep[],
      },
    ]);
    expect(multiWrite).toEqual({ cacheReadTokens: 1500, inputTokens: 3000, cacheCreationTokens: 130, steps: 3 });
  });

  it("只用权威 usage，流中 liveUsage 不计入会话", () => {
    expect(
      sessionCacheStats([
        { steps: [step(undefined, { inputTokens: 1500, cacheReadTokens: 1000 })] as TimelineStep[] },
      ]),
    ).toBeUndefined();
  });

  it("全部步骤都未上报缓存写时不带 cacheCreationTokens", () => {
    expect(
      sessionCacheStats([
        { steps: [step({ inputTokens: 1000, outputTokens: 1, cacheReadTokens: 500 })] as TimelineStep[] },
      ]),
    ).toEqual({ cacheReadTokens: 500, inputTokens: 1000, steps: 1 });
  });

  it("无可统计步骤时返回 undefined", () => {
    expect(sessionCacheStats([])).toBeUndefined();
    expect(
      sessionCacheStats([{ steps: [step({ inputTokens: 10, outputTokens: 1 })] as TimelineStep[] }]),
    ).toBeUndefined();
  });
});

describe("formatCacheHitRate / formatCacheHitTitle", () => {
  const rate = (cacheReadTokens: number, inputTokens: number) =>
    formatCacheHitRate({ cacheReadTokens, inputTokens });

  it("整数百分比与边界", () => {
    expect(rate(420, 900)).toBe("47%");
    expect(rate(1000, 1500)).toBe("67%");
    expect(rate(0, 1000)).toBe("0%");
    expect(rate(1000, 1000)).toBe("100%");
    expect(rate(4, 1000)).toBe("<1%");
    expect(rate(996, 1000)).toBe("99%");
    // 异常上报（缓存读超过总上行）按 100% 截顶。
    expect(rate(1200, 1000)).toBe("100%");
  });

  it("title 给出精确千分位值，有缓存写时附缓存写，会话级附统计步数", () => {
    expect(
      formatCacheHitTitle({ cacheReadTokens: 420, inputTokens: 900, cacheCreationTokens: 80, steps: 1 }),
    ).toBe("缓存命中 47%：缓存读 420 / 上行 900 · 缓存写 80");
    expect(formatCacheHitTitle({ cacheReadTokens: 12_400, inputTokens: 14_250, steps: 1 })).toBe(
      "缓存命中 87%：缓存读 12,400 / 上行 14,250",
    );
    expect(
      formatCacheHitTitle(
        { cacheReadTokens: 1420, inputTokens: 2400, cacheCreationTokens: 80, steps: 2 },
        { scope: "turn" },
      ),
    ).toBe("本轮缓存命中 59%：缓存读 1,420 / 上行 2,400 · 缓存写 80（统计 2 步）");
    expect(
      formatCacheHitTitle(
        { cacheReadTokens: 0, inputTokens: 1200, steps: 1 },
        { scope: "turn" },
      ),
    ).toBe("本轮缓存命中 0%：缓存读 0 / 上行 1,200（统计 1 步）");
    expect(
      formatCacheHitTitle(
        { cacheReadTokens: 1420, inputTokens: 2400, cacheCreationTokens: 80, steps: 2 },
        { scope: "session" },
      ),
    ).toBe("本会话缓存命中 59%：缓存读 1,420 / 上行 2,400 · 缓存写 80（统计 2 步）");
  });
});
