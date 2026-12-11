// 步骤与工具调用的纯格式化与指标统计函数（耗时、秒表、Token 缩写与聚合、速率、摘要、工具目标与出入参）。
// 零同层依赖，供 tool-presenters、step-projection、StepTimeline 与 ChatWorkspace 共同复用，彻底打断循环依赖。

import { asArgRecord } from "@/shared/builtin-tools";
import { formatExactMicroUsdCost } from "@/shared/model-metadata";
import type { RunFinishedOutcome, TokenUsageDto, ToolOutputDto } from "@/types/ipc-chat";
import type { ChatMessageStatus, TimelineStep } from "@/types/ui-chat";

// 已中止工具的说明文字与空出参占位；工具状态本身由 status 表达，不写进出参。
export const ABORTED_TOOL_TEXT = "已中止";

export interface LiveTimingTarget {
  startedAtMs?: number | undefined;
  pausedAtMs?: number | undefined;
  excludedWaitMs?: number | undefined;
}

export interface DirectionalTokens {
  inputTokens?: number | undefined;
  outputTokens?: number | undefined;
}

export function formatDuration(ms: number): string {
  if (ms < 1000) return `${Math.max(0, Math.round(ms))}ms`;
  return `${(ms / 1000).toFixed(1)}s`;
}

/** 运行中实时秒表格式：统一保留 1 位小数（如 `0.4s`、`12.3s`），配合 `tabular-nums` 防抖动（ADR-0019 第 2 节）。 */
export function formatLiveSeconds(ms: number): string {
  return `${(Math.max(0, ms) / 1000).toFixed(1)}s`;
}

/**
 * 计算单步或单个工具调用的实时已用耗时（毫秒，扣除人工审批挂起时长，ADR-0019 第 2 节）：
 * 缺失 `startedAtMs` 时返回 `undefined`，绝不虚构 `0.0s`。
 */
export function computeLiveElapsedMs(
  target: LiveTimingTarget,
  nowMs: number,
): number | undefined {
  if (target.startedAtMs === undefined) return undefined;
  const effectiveNow = target.pausedAtMs ?? nowMs;
  return Math.max(0, effectiveNow - target.startedAtMs - (target.excludedWaitMs ?? 0));
}

/** 汇总回合内已完成步的权威 `durationMs` 与运行步的实时耗时；无任何步可计时时返回 `undefined`。 */
export function computeTurnLiveElapsedMs(
  steps: readonly TimelineStep[],
  nowMs: number,
): number | undefined {
  let total = 0;
  let hasAny = false;
  for (const step of steps) {
    if (step.durationMs !== undefined) {
      total += Math.max(0, step.durationMs);
      hasAny = true;
    } else if (step.status === "running") {
      const live = computeLiveElapsedMs(step, nowMs);
      if (live !== undefined) {
        total += live;
        hasAny = true;
      }
    }
  }
  return hasAny ? total : undefined;
}

/** 固定英文千分位整数格式（不依赖宿主系统 locale，如 `1,240`；ADR-0018 第 4 节）。 */
export function formatTokenCount(count: number): string {
  const normalized = Math.max(0, Math.round(count));
  return String(normalized).replace(/\B(?=(\d{3})+(?!\d))/g, ",");
}

const COMPACT_UNITS = [
  { value: 1_000_000, suffix: "M" },
  { value: 1_000, suffix: "k" },
] as const;

/**
 * 按 k/M 缩写非负数值：缩写后小于 100 保留 1 位小数（`12.3k`），否则取整（`123k`）；
 * 舍入进位到下一档时升档（`999,500` → `1.0M`，不出现 `1000k`）。返回 `null` 表示低于最小档位。
 */
function formatWithUnit(value: number): string | null {
  for (let i = COMPACT_UNITS.length - 1; i >= 0; i -= 1) {
    const unit = COMPACT_UNITS[i];
    if (!unit) continue;
    const scaled = value / unit.value;
    const oneDecimal = Math.round(scaled * 10) / 10;
    if (oneDecimal < 1) continue;
    const text = oneDecimal < 100 ? oneDecimal.toFixed(1) : String(Math.round(scaled));
    const higher = COMPACT_UNITS[i - 1];
    if (higher && Math.round(scaled) >= higher.value / unit.value) continue;
    return `${text}${unit.suffix}`;
  }
  return null;
}

/**
 * 指标带（汇总条与步头次行）Token 缩写（T-041）：四舍五入后小于 `1,000` 原样显示（如 `999`），
 * 千级起按 k/M 缩写（`1.5k`、`12.3k`、`123k`、`1.2M`）；展开详情仍用 `formatTokenCount` 精确值。
 */
export function formatCompactTokenCount(count: number): string {
  const normalized = Math.max(0, Math.round(count));
  if (normalized < 1_000) return String(normalized);
  return formatWithUnit(normalized) ?? formatTokenCount(normalized);
}

/** 指标带速率数值缩写（不含单位，T-041）：`<0.1`、百以下 1 位小数、百级取整、千级起按 k 缩写。 */
export function formatCompactRate(rate: number): string {
  if (rate < 0.1) return "<0.1";
  const oneDecimal = Math.round(rate * 10) / 10;
  if (oneDecimal < 100) return oneDecimal.toFixed(1);
  if (Math.round(rate) < 1000) return String(Math.round(rate));
  return formatWithUnit(rate) ?? String(Math.round(rate));
}

/** 提取单步已真实上报的上下行用量：优先权威 `usage`，其次流中 `liveUsage`；未上报方向保持 `undefined`。 */
export function aggregateStepTokens(
  step: Pick<TimelineStep, "usage" | "liveUsage">,
): DirectionalTokens | undefined {
  if (step.usage !== undefined) {
    return {
      inputTokens: step.usage.inputTokens,
      outputTokens: step.usage.outputTokens,
    };
  }
  if (step.liveUsage !== undefined) {
    const result: DirectionalTokens = {};
    if (step.liveUsage.inputTokens !== undefined) {
      result.inputTokens = step.liveUsage.inputTokens;
    }
    if (step.liveUsage.outputTokens !== undefined) {
      result.outputTokens = step.liveUsage.outputTokens;
    }
    if (result.inputTokens !== undefined || result.outputTokens !== undefined) {
      return result;
    }
  }
  return undefined;
}

function sumStepDirectionalTokens(
  steps: readonly Pick<TimelineStep, "usage" | "liveUsage">[],
): DirectionalTokens | undefined {
  let inputSum = 0;
  let outputSum = 0;
  let hasInput = false;
  let hasOutput = false;
  for (const step of steps) {
    const part = aggregateStepTokens(step);
    if (!part) continue;
    if (part.inputTokens !== undefined) {
      inputSum += part.inputTokens;
      hasInput = true;
    }
    if (part.outputTokens !== undefined) {
      outputSum += part.outputTokens;
      hasOutput = true;
    }
  }
  if (!hasInput && !hasOutput) return undefined;
  return {
    ...(hasInput ? { inputTokens: inputSum } : {}),
    ...(hasOutput ? { outputTokens: outputSum } : {}),
  };
}

/**
 * 聚合回合级真实上下行 Token（ADR-0019 第 2 节）：
 * - 运行中（`streaming`）：分步累加 `usage ?? liveUsage` 中已真实上报的方向，绝不虚构未上报方向；
 * - 终态：若所有步骤均无权威 `step.usage` 且 `messageUsage` 为全零 `0/0`（如流中途取消/报错），返回 `undefined` 省略 Token 组；
 *   其余情况优先采用 `messageUsage`，缺失时按各步累加。
 */
export function aggregateTurnTokens(
  steps: readonly Pick<TimelineStep, "usage" | "liveUsage">[],
  messageUsage?: TokenUsageDto,
  status?: ChatMessageStatus,
): DirectionalTokens | undefined {
  if (status === "streaming") {
    return sumStepDirectionalTokens(steps);
  }

  const hasAuthoritativeStepUsage = steps.some((step) => step.usage !== undefined);
  if (messageUsage !== undefined) {
    if (
      !hasAuthoritativeStepUsage &&
      messageUsage.inputTokens === 0 &&
      messageUsage.outputTokens === 0
    ) {
      return undefined;
    }
    return {
      inputTokens: messageUsage.inputTokens,
      outputTokens: messageUsage.outputTokens,
    };
  }

  return sumStepDirectionalTokens(steps);
}

export interface TurnOutputRateStats {
  rate: number;
  outputTokens: number;
  decodeMs: number;
  /** 参与统计的步骤数。 */
  steps: number;
}

function stepDecodeSample(
  step: Pick<TimelineStep, "usage" | "firstTokenMs" | "modelDurationMs">,
): { outputTokens: number; decodeMs: number } | null {
  const outputTokens = step.usage?.outputTokens;
  const modelDurationMs = step.modelDurationMs;
  if (outputTokens === undefined || outputTokens <= 0) return null;
  if (modelDurationMs === undefined || modelDurationMs <= 0) return null;
  const decodeMs =
    step.firstTokenMs !== undefined && modelDurationMs > step.firstTokenMs
      ? modelDurationMs - step.firstTokenMs
      : modelDurationMs;
  if (decodeMs <= 0) return null;
  return { outputTokens, decodeMs };
}

/**
 * 计算单步模型输出速率（`tok/s`，ADR-0018 第 4 节）：
 * - 仅当 `outputTokens > 0` 且 `modelDurationMs > 0` 时计算；
 * - 若 `firstTokenMs` 存在且 `modelDurationMs > firstTokenMs`，以纯生成阶段 `decodeMs = modelDurationMs - firstTokenMs` 计算；
 * - 否则回落使用 `modelDurationMs`（防止单帧或瞬时 flush 除零）。
 */
export function computeTokensPerSecond(
  step: Pick<TimelineStep, "usage" | "firstTokenMs" | "modelDurationMs">,
): number | null {
  const sample = stepDecodeSample(step);
  if (!sample) return null;
  return (sample.outputTokens * 1000) / sample.decodeMs;
}

/**
 * 计算回合加权平均纯生成速率（`tok/s`，T-056）：
 * 与 `computeTokensPerSecond` 保持严格同口径，按 `Σ outputTokens / Σ decodeMs` 加权，
 * 跳过未上报输出或模型耗时的步骤以免稀释；无可统计步骤返回 `null`。
 */
export function computeTurnOutputRate(
  steps: readonly Pick<TimelineStep, "usage" | "firstTokenMs" | "modelDurationMs">[],
): TurnOutputRateStats | null {
  let outputTokens = 0;
  let decodeMs = 0;
  let count = 0;
  for (const step of steps) {
    const sample = stepDecodeSample(step);
    if (!sample) continue;
    outputTokens += sample.outputTokens;
    decodeMs += sample.decodeMs;
    count += 1;
  }
  if (count === 0 || decodeMs <= 0) return null;
  return {
    rate: (outputTokens * 1000) / decodeMs,
    outputTokens,
    decodeMs,
    steps: count,
  };
}

/** 格式化输出速率：小于 `0.1` 显示 `"<0.1 tok/s"`，其余保留 1 位小数（如 `"64.5 tok/s"`）。 */
export function formatTokensPerSecond(rate: number): string {
  if (rate < 0.1) return "<0.1 tok/s";
  return `${rate.toFixed(1)} tok/s`;
}

/** 回合平均速率悬浮说明：精确速率、总下行与纯生成耗时及统计步数（T-056）。 */
export function formatTurnRateTitle(stats: TurnOutputRateStats): string {
  return `本轮平均速率 ${formatTokensPerSecond(stats.rate)}：下行 ${formatTokenCount(stats.outputTokens)} / 纯生成 ${formatDuration(stats.decodeMs)}（统计 ${stats.steps} 步）`;
}

export interface StepCostSummary {
  totalMicroUsd: number;
  pricedSteps: number;
  unpricedSteps: number;
}

export type CostMetricStep = Pick<TimelineStep, "costMicroUsd" | "stopReason" | "usage">;

/** 判断单步是否实际消耗过模型调用（已返回停止原因或存在非零 Token），用于区分未定价模型与前置鉴权失败。 */
export function isStepModelUsageConsumed(
  step: Pick<TimelineStep, "stopReason" | "usage">,
): boolean {
  if (step.stopReason !== undefined) return true;
  const usage = step.usage;
  if (!usage) return false;
  return (
    usage.inputTokens > 0 ||
    usage.outputTokens > 0 ||
    (usage.cacheReadTokens ?? 0) > 0 ||
    (usage.cacheCreationTokens ?? 0) > 0 ||
    (usage.reasoningTokens ?? 0) > 0 ||
    (usage.totalTokens ?? 0) > 0
  );
}

/** 统计步骤集合中的已定价总微美元费用及已定价/未定价步数。 */
export function summarizeStepsCost(steps: readonly CostMetricStep[]): StepCostSummary {
  let totalMicroUsd = 0;
  let pricedSteps = 0;
  let unpricedSteps = 0;
  for (const step of steps) {
    if (
      step.costMicroUsd !== undefined &&
      Number.isFinite(step.costMicroUsd) &&
      step.costMicroUsd >= 0
    ) {
      totalMicroUsd += Math.round(step.costMicroUsd);
      pricedSteps += 1;
    } else if (isStepModelUsageConsumed(step)) {
      unpricedSteps += 1;
    }
  }
  return { totalMicroUsd, pricedSteps, unpricedSteps };
}

/** 聚合步骤费用汇总；至少存在 1 条已定价步骤（含 `$0` 免费）才返回对象，全部未定价返回 `undefined`。 */
export function aggregateStepsCost(steps: readonly CostMetricStep[]): StepCostSummary | undefined {
  const summary = summarizeStepsCost(steps);
  return summary.pricedSteps > 0 ? summary : undefined;
}

/** 单步费用悬浮说明：精确美元金额。 */
export function formatStepCostTitle(costMicroUsd: number): string {
  return `本步费用 ${formatExactMicroUsdCost(costMicroUsd) ?? "$0"}`;
}

/** 回合费用悬浮说明：精确累计金额与已定价/未定价覆盖提示。 */
export function formatTurnCostTitle(stats: StepCostSummary): string {
  const exact = formatExactMicroUsdCost(stats.totalMicroUsd) ?? "$0";
  if (stats.unpricedSteps > 0) {
    return `本回合累计费用 ${exact}（仅统计已定价步骤：已统计 ${stats.pricedSteps} 步，另有 ${stats.unpricedSteps} 步未定价）`;
  }
  return `本回合累计费用 ${exact}（统计 ${stats.pricedSteps} 步）`;
}

function addOptNumber(lhs: number | undefined, rhs: number | undefined): number | undefined {
  if (lhs !== undefined && rhs !== undefined) return lhs + rhs;
  return lhs ?? rhs;
}

/** 汇总步骤列表中所有带 `usage` 的步骤用量；无任意步携带用量时返回 `undefined`。 */
export function sumStepUsages(
  steps: readonly Pick<TimelineStep, "usage">[],
): TokenUsageDto | undefined {
  let acc: TokenUsageDto | undefined;
  for (const step of steps) {
    if (!step.usage) continue;
    if (!acc) {
      acc = { ...step.usage };
      continue;
    }
    const cacheRead = addOptNumber(acc.cacheReadTokens, step.usage.cacheReadTokens);
    const cacheCreation = addOptNumber(acc.cacheCreationTokens, step.usage.cacheCreationTokens);
    const reasoning = addOptNumber(acc.reasoningTokens, step.usage.reasoningTokens);
    const total = addOptNumber(acc.totalTokens, step.usage.totalTokens);
    acc = {
      inputTokens: acc.inputTokens + step.usage.inputTokens,
      outputTokens: acc.outputTokens + step.usage.outputTokens,
      ...(cacheRead !== undefined ? { cacheReadTokens: cacheRead } : {}),
      ...(cacheCreation !== undefined ? { cacheCreationTokens: cacheCreation } : {}),
      ...(reasoning !== undefined ? { reasoningTokens: reasoning } : {}),
      ...(total !== undefined ? { totalTokens: total } : {}),
    };
  }
  return acc;
}

const TERMINAL_LABELS: Record<RunFinishedOutcome, string> = {
  completed: "已完成",
  cancelled: "已停止",
  failed: "未完成",
  max_steps_exceeded: "已达步数上限",
};

/** 终态顶部汇总条前缀文案：`已完成 N 步` / `已停止 N 步` / `未完成 N 步` / `已达步数上限 N 步`。 */
export function formatStepStatusLabel(
  steps: readonly TimelineStep[],
  status: ChatMessageStatus | undefined,
): string {
  const label =
    TERMINAL_LABELS[status === undefined || status === "streaming" ? "completed" : status];
  return `${label} ${steps.length} 步`;
}

const TARGET_KEYS = ["path", "file", "file_path", "cmd", "command", "query", "pattern", "url"];

/** 从（已脱敏的）工具入参中挑一个最能说明目标的字符串字段，供子行“动作 + 目标”展示。 */
export function describeToolTarget(args: unknown): string {
  const record = asArgRecord(args);
  if (!record) return "";
  for (const key of TARGET_KEYS) {
    const value = record[key];
    if (typeof value === "string" && value.length > 0) return value;
  }
  return "";
}

/** 工具出参的纯文本视图：图片只显示来源摘要，base64 数据不展开。 */
export function formatToolOutput(output: ToolOutputDto): string {
  return output.content
    .map((item) => {
      if (item.type === "text") return item.text;
      return item.source.type === "url"
        ? `[图片] ${item.source.url}`
        : `[图片 ${item.source.mediaType}]`;
    })
    .join("\n");
}

export function formatToolArguments(args: unknown): string {
  try {
    return JSON.stringify(args, null, 2) ?? "";
  } catch {
    return String(args);
  }
}
