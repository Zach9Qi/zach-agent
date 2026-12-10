// 提示缓存命中率统计与格式化（T-055 / T-056）：命中率 = 缓存读 / 总上行（IR 已把各协议上行统一为含缓存读写的总数）。
// 只统计协议真实上报了缓存读的步骤，未上报不计入分母、不显示 0%（ADR-0019“只展示真实上报 Token”）。

import type { TimelineStep } from "@/types/ui-chat";

import { formatTokenCount } from "../timeline/step-format";

export interface CacheHitStats {
  cacheReadTokens: number;
  inputTokens: number;
  cacheCreationTokens?: number;
  /** 参与统计的步骤数。 */
  steps: number;
}

interface CacheUsageFields {
  inputTokens?: number | undefined;
  cacheReadTokens?: number | undefined;
  cacheCreationTokens?: number | undefined;
}

function statsFromUsage(usage: CacheUsageFields | undefined): CacheHitStats | undefined {
  if (usage === undefined) return undefined;
  const { inputTokens, cacheReadTokens, cacheCreationTokens } = usage;
  if (cacheReadTokens === undefined || inputTokens === undefined || inputTokens <= 0) return undefined;
  return {
    cacheReadTokens,
    inputTokens,
    ...(cacheCreationTokens !== undefined ? { cacheCreationTokens } : {}),
    steps: 1,
  };
}

function accumulateSteps(
  acc: CacheHitStats | undefined,
  steps: readonly Pick<TimelineStep, "usage">[],
): CacheHitStats | undefined {
  let result = acc;
  for (const step of steps) {
    const part = statsFromUsage(step.usage);
    if (!part) continue;
    if (!result) {
      result = { ...part };
      continue;
    }
    result.cacheReadTokens += part.cacheReadTokens;
    result.inputTokens += part.inputTokens;
    result.steps += 1;
    if (part.cacheCreationTokens !== undefined) {
      result.cacheCreationTokens = (result.cacheCreationTokens ?? 0) + part.cacheCreationTokens;
    }
  }
  return result;
}

/** 单步缓存统计：优先权威 `usage`，流中回退 `liveUsage`（Anthropic `message_start` 即带缓存字段）。 */
export function stepCacheStats(
  step: Pick<TimelineStep, "usage" | "liveUsage">,
): CacheHitStats | undefined {
  return statsFromUsage(step.usage ?? step.liveUsage);
}

/** 回合缓存统计（T-056）：按 Token 加权累加本轮步骤的权威 `step.usage`；忽略流中 `liveUsage`。 */
export function turnCacheStats(
  steps: readonly Pick<TimelineStep, "usage">[],
): CacheHitStats | undefined {
  return accumulateSteps(undefined, steps);
}

/** 会话缓存统计：按 Token 加权累加全部消息中权威 `step.usage`；流中 `liveUsage` 不计入，避免会话值来回跳动。 */
export function sessionCacheStats(
  messages: readonly { steps?: readonly Pick<TimelineStep, "usage">[] | undefined }[],
): CacheHitStats | undefined {
  let acc: CacheHitStats | undefined;
  for (const message of messages) {
    acc = accumulateSteps(acc, message.steps ?? []);
  }
  return acc;
}

/** 整数百分比：非零但不足 0.5% 显示 `<1%`，未满但舍入到 100 显示 `99%`，缓存读异常超过上行时截顶 `100%`。 */
export function formatCacheHitRate(stats: Pick<CacheHitStats, "cacheReadTokens" | "inputTokens">): string {
  const ratio = Math.min(1, Math.max(0, stats.cacheReadTokens / stats.inputTokens));
  const percent = Math.round(ratio * 100);
  if (ratio > 0 && percent === 0) return "<1%";
  if (ratio < 1 && percent === 100) return "99%";
  return `${percent}%`;
}

/** 悬浮说明：精确千分位缓存读 / 上行（及缓存写）；回合与会话级附前缀与统计步数。 */
export function formatCacheHitTitle(
  stats: CacheHitStats,
  options: { scope?: "step" | "turn" | "session" } = {},
): string {
  const scope = options.scope ?? "step";
  const prefix = scope === "session" ? "本会话" : scope === "turn" ? "本轮" : "";
  const parts = [
    `${prefix}缓存命中 ${formatCacheHitRate(stats)}：`,
    `缓存读 ${formatTokenCount(stats.cacheReadTokens)} / 上行 ${formatTokenCount(stats.inputTokens)}`,
  ];
  if (stats.cacheCreationTokens !== undefined) {
    parts.push(` · 缓存写 ${formatTokenCount(stats.cacheCreationTokens)}`);
  }
  if (scope !== "step") parts.push(`（统计 ${stats.steps} 步）`);
  return parts.join("");
}
