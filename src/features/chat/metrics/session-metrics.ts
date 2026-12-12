// 会话级汇总指标统计与格式化（T-073）：
// 仅聚合已结束步骤的权威字段（durationMs、modelDurationMs、usage），绝不读流中 liveUsage 避免数值抖动。

import { formatExactDuration } from "@/lib/format";
import { formatExactMicroUsdCost } from "@/shared/model-metadata";
import type { SessionCompactionDto, SessionCostSummaryDto } from "@/types/ipc-chat";
import type { TimelineStep } from "@/types/ui-chat";

import { sessionCacheStats, type CacheHitStats } from "./cache-stats";
import {
  computeTurnOutputRate,
  formatTokenCount,
  formatTokensPerSecond,
  summarizeStepsCost,
  type TurnOutputRateStats,
} from "../timeline/step-format";

export interface SessionDurationStats {
  totalMs: number;
  /** 参与统计的步骤数。 */
  steps: number;
}

export interface SessionMetrics {
  duration?: SessionDurationStats;
  outputRate?: TurnOutputRateStats;
  cache?: CacheHitStats;
  cost?: SessionCostSummaryDto;
}

type SessionMetricStep = Pick<
  TimelineStep,
  "status" | "durationMs" | "usage" | "firstTokenMs" | "modelDurationMs" | "costMicroUsd" | "stopReason"
>;

type SessionMetricCompaction = Pick<SessionCompactionDto, "costMicroUsd" | "usage">;

type SessionMetricMessage = {
  steps?: readonly SessionMetricStep[] | undefined;
};

function collectSettledSteps(messages: readonly SessionMetricMessage[]): SessionMetricStep[] {
  const settled: SessionMetricStep[] = [];
  for (const message of messages) {
    for (const step of message.steps ?? []) {
      if (step.status === "running") continue;
      settled.push(step);
    }
  }
  return settled;
}

function durationFromSettledSteps(
  settled: readonly SessionMetricStep[],
): SessionDurationStats | undefined {
  let totalMs = 0;
  let steps = 0;
  for (const step of settled) {
    if (step.durationMs === undefined || !Number.isFinite(step.durationMs) || step.durationMs < 0) {
      continue;
    }
    totalMs += step.durationMs;
    steps += 1;
  }
  if (steps === 0) return undefined;
  return { totalMs, steps };
}

/** 会话累计执行耗时悬浮说明：精确时长与统计步数。 */
export function formatSessionDurationTitle(stats: SessionDurationStats): string {
  return `本会话累计执行耗时 ${formatExactDuration(stats.totalMs)}（统计 ${stats.steps} 步）`;
}

/** 会话级 Token 速度悬浮说明：精确平均速率、总下行与纯生成耗时及统计步数。 */
export function formatSessionRateTitle(stats: TurnOutputRateStats): string {
  return `本会话平均速率 ${formatTokensPerSecond(stats.rate)}：下行 ${formatTokenCount(stats.outputTokens)} / 纯生成 ${formatExactDuration(stats.decodeMs)}（统计 ${stats.steps} 步）`;
}

function formatScopeParts(steps: number, compactions: number): string {
  const parts: string[] = [];
  if (steps > 0) parts.push(`${steps} 步`);
  if (compactions > 0) parts.push(`${compactions} 次压缩`);
  return parts.join(" 与 ");
}

/** 会话累计费用悬浮说明：精确金额、已统计步/压缩数，以及混合未定价覆盖提示。 */
export function formatSessionCostTitle(stats: SessionCostSummaryDto): string {
  const exact = formatExactMicroUsdCost(stats.totalMicroUsd) ?? "$0";
  const pricedLabel = formatScopeParts(stats.pricedSteps, stats.pricedCompactions);
  if (stats.unpricedSteps > 0 || stats.unpricedCompactions > 0) {
    const unpricedLabel = formatScopeParts(stats.unpricedSteps, stats.unpricedCompactions);
    return `本会话累计费用 ${exact}（仅统计已定价步骤：已统计 ${pricedLabel}，另有 ${unpricedLabel}未定价）`;
  }
  return `本会话累计费用 ${exact}（统计 ${pricedLabel}）`;
}

function costFromSettledStepsAndCompactions(
  settled: readonly SessionMetricStep[],
  compactions: readonly SessionMetricCompaction[],
): SessionCostSummaryDto | undefined {
  const stepSummary = summarizeStepsCost(settled);
  let totalMicroUsd = stepSummary.totalMicroUsd;
  let pricedCompactions = 0;
  let unpricedCompactions = 0;

  for (const compaction of compactions) {
    if (
      compaction.costMicroUsd !== undefined &&
      Number.isFinite(compaction.costMicroUsd) &&
      compaction.costMicroUsd >= 0
    ) {
      totalMicroUsd += Math.round(compaction.costMicroUsd);
      pricedCompactions += 1;
    } else if (compaction.usage !== undefined) {
      unpricedCompactions += 1;
    }
  }

  if (stepSummary.pricedSteps === 0 && pricedCompactions === 0) return undefined;
  return {
    totalMicroUsd,
    pricedSteps: stepSummary.pricedSteps,
    unpricedSteps: stepSummary.unpricedSteps,
    pricedCompactions,
    unpricedCompactions,
  };
}

/** 一次性计算会话级四项指标（共享同一批已结束步骤与压缩检查点）；全部为空时返回 `null` 以完全隐藏信息带。 */
export function computeSessionMetrics(
  messages: readonly SessionMetricMessage[],
  compactions: readonly SessionMetricCompaction[] = [],
): SessionMetrics | null {
  const settled = collectSettledSteps(messages);
  const duration = durationFromSettledSteps(settled);
  const outputRate = computeTurnOutputRate(settled) ?? undefined;
  const cache = sessionCacheStats([{ steps: settled }]);
  const cost = costFromSettledStepsAndCompactions(settled, compactions);
  if (!duration && !outputRate && !cache && !cost) return null;
  return {
    ...(duration !== undefined ? { duration } : {}),
    ...(outputRate !== undefined ? { outputRate } : {}),
    ...(cache !== undefined ? { cache } : {}),
    ...(cost !== undefined ? { cost } : {}),
  };
}
