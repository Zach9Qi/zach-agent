// 步骤时间轴内指标微分组与展开区详情网格展示原语（ADR-0018 / ADR-0019、T-041）。

import ArrowDown from "~icons/lucide/arrow-down";
import ArrowUp from "~icons/lucide/arrow-up";
import Gauge from "~icons/lucide/gauge";

import { cn } from "@/lib/cn";
import { formatDuration, formatExactDuration, formatLiveDuration } from "@/lib/format";
import { formatExactMicroUsdCost, formatMicroUsdCost } from "@/shared/model-metadata";
import type { TimelineStep } from "@/types/ui-chat";

import { formatCacheHitRate, formatCacheHitTitle, stepCacheStats, type CacheHitStats } from "../metrics/cache-stats";
import {
  computeTokensPerSecond,
  formatCompactRate,
  formatCompactTokenCount,
  formatTokenCount,
  formatTokensPerSecond,
  type DirectionalTokens,
} from "./step-format";
import { useSmoothedCount } from "../metrics/use-smoothed-count";

export const ROW_BUTTON_BASE_CLASS =
  "flex w-full min-w-0 items-center gap-2 rounded-sm px-2 text-left transition-colors duration-140 ease-apple " +
  "focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none";

export const ROW_BUTTON_CLASS = `${ROW_BUTTON_BASE_CLASS} hover:bg-fill-hover`;

export const MICRO_GROUP_CLASS =
  "inline-flex items-center gap-1.5 rounded-xs bg-surface-subtle px-1.5 py-0.5 text-meta tabular-nums";

export function BreathingDot() {
  return (
    <span
      aria-hidden
      className="size-1.5 shrink-0 rounded-full bg-accent dot-accent-halo animate-breathe"
    />
  );
}

export function HairlineDivider() {
  return <span aria-hidden className="h-2.5 w-px shrink-0 bg-hairline" />;
}

export function TokenMicroGroup({
  tokens,
  dataAttr,
  live,
}: {
  tokens: DirectionalTokens;
  dataAttr: "summary" | "step";
  live: boolean;
}) {
  // 流中 Token 按帧缓出过渡到真实值（终态立即落定），千级起缩写，悬浮 title 给出精确千分位值（T-041）。
  const smoothedInput = useSmoothedCount(tokens.inputTokens, live);
  const smoothedOutput = useSmoothedCount(tokens.outputTokens, live);
  const hasInput = tokens.inputTokens !== undefined && smoothedInput !== undefined;
  const hasOutput = tokens.outputTokens !== undefined && smoothedOutput !== undefined;
  if (!hasInput && !hasOutput) return null;
  return (
    <span
      data-metric-group="tokens"
      data-token-scope={dataAttr}
      className={MICRO_GROUP_CLASS}
    >
      {hasInput && (
        <span
          data-token-direction="input"
          title={`上行 ${formatTokenCount(tokens.inputTokens as number)}`}
          className="inline-flex items-center gap-0.5"
        >
          <ArrowUp size={12} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
          <span className="sr-only">↑</span>
          <span className="font-medium text-fg">{formatCompactTokenCount(smoothedInput)}</span>
        </span>
      )}
      {hasInput && hasOutput && (
        <>
          {" "}
          <HairlineDivider />
        </>
      )}
      {hasOutput && (
        <span
          data-token-direction="output"
          title={`下行 ${formatTokenCount(tokens.outputTokens as number)}`}
          className="inline-flex items-center gap-0.5"
        >
          <ArrowDown size={12} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
          <span className="sr-only">↓</span>
          <span className="font-medium text-fg">{formatCompactTokenCount(smoothedOutput)}</span>
        </span>
      )}
    </span>
  );
}

/** 速率指标项（T-040 / T-041 / T-056）：`Gauge` + 缩写数值 + `tok/s`，悬浮 title 给出精确说明。 */
export function RateMetric({
  rate,
  title,
  scope = "step",
}: {
  rate: number;
  title?: string | undefined;
  scope?: "step" | "turn" | undefined;
}) {
  return (
    <span
      data-metric-rate
      data-rate-scope={scope}
      title={title ?? formatTokensPerSecond(rate)}
      className="inline-flex items-center gap-1"
    >
      <Gauge size={12} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
      <span className="font-medium text-fg">{formatCompactRate(rate)}</span>
      {" "}
      <span className="text-fg-secondary">tok/s</span>
    </span>
  );
}

/** 缓存命中微分组（T-055 / T-056）：弱灰标签 + 整数百分比，悬浮 title 给出精确缓存读写与上行（回合级附统计步数）。 */
export function CacheMicroGroup({
  stats,
  scope = "step",
}: {
  stats: CacheHitStats;
  scope?: "step" | "turn" | undefined;
}) {
  return (
    <span
      data-metric-group="cache"
      data-cache-scope={scope}
      title={formatCacheHitTitle(stats, { scope })}
      className={MICRO_GROUP_CLASS}
    >
      <span className="text-fg-secondary">缓存</span>
      {" "}
      <span className="font-medium text-fg">{formatCacheHitRate(stats)}</span>
    </span>
  );
}

/** 费用微分组（T-099）：弱灰标签 + 美元金额（免费 `$0` / `< $0.001` / `$0.012`），未知彻底省略。 */
export function CostMicroGroup({
  costMicroUsd,
  title,
  scope = "step",
}: {
  costMicroUsd: number;
  title: string;
  scope?: "step" | "turn" | undefined;
}) {
  const formatted = formatMicroUsdCost(costMicroUsd);
  if (formatted === null) return null;
  return (
    <span
      data-metric-group="cost"
      data-cost-scope={scope}
      title={title}
      className={MICRO_GROUP_CLASS}
    >
      <span className="text-fg-secondary">费用</span>
      {" "}
      <span className="font-medium text-fg">{formatted}</span>
    </span>
  );
}

export function Metric({
  running,
  awaitingApproval = false,
  hasAttachedApproval = false,
  durationMs,
  liveMs,
}: {
  running: boolean;
  awaitingApproval?: boolean;
  hasAttachedApproval?: boolean;
  durationMs: number | undefined;
  liveMs?: number | undefined;
}) {
  if (running) {
    if (awaitingApproval) {
      // 下方已直接挂载未决审批卡时不重复“等待审批”与呼吸点；已跑 ≥ 100ms 保留静态冻结秒表，刚启动拦截时留白（T-051）。
      if (hasAttachedApproval) {
        if (liveMs !== undefined && liveMs >= 100) {
          return (
            <span data-row-metric className="shrink-0 text-meta text-fg-secondary tabular-nums">
              {formatLiveDuration(liveMs)}
            </span>
          );
        }
        return null;
      }
      return (
        <span data-row-metric className="shrink-0 text-meta text-fg-secondary tabular-nums">
          等待审批
        </span>
      );
    }
    if (liveMs !== undefined) {
      return (
        <span
          data-row-metric
          className="inline-flex shrink-0 items-center gap-1.5 text-meta text-fg-secondary tabular-nums"
        >
          <span>{formatLiveDuration(liveMs)}</span>
          <BreathingDot />
        </span>
      );
    }
    return <BreathingDot />;
  }
  if (durationMs === undefined) return null;
  const compactDuration = formatDuration(durationMs);
  const exactDuration = formatExactDuration(durationMs);
  return (
    <span
      data-row-metric
      title={exactDuration !== compactDuration ? exactDuration : undefined}
      className="shrink-0 text-meta text-fg-secondary tabular-nums"
    >
      {compactDuration}
    </span>
  );
}

interface DetailField {
  key: string;
  label: string;
  value: string;
  fullRow?: boolean;
}

function DetailGridSection({
  section,
  fields,
  separated,
}: {
  section: string;
  fields: readonly DetailField[];
  separated: boolean;
}) {
  if (fields.length === 0) return null;
  return (
    <dl
      data-usage-section={section}
      className={cn(
        "grid grid-cols-[repeat(auto-fill,minmax(88px,1fr))] gap-x-3 gap-y-1.5 tabular-nums",
        separated && "mt-2 border-t border-hairline pt-2",
      )}
    >
      {fields.map((field) => (
        <div
          key={field.key}
          className={cn("min-w-0", field.fullRow && "col-span-full")}
        >
          <dt className="font-sans text-meta text-fg-secondary">{field.label}</dt>
          <dd className={cn("font-mono text-meta font-medium text-fg", field.fullRow && "break-all")}>
            {field.value}
          </dd>
        </div>
      ))}
    </dl>
  );
}

export function UsageDetail({
  step,
  includeModel = false,
  fallbackUnknownModel = false,
  includeStopReason = false,
  hasPrecedingContent = false,
}: {
  step: TimelineStep;
  includeModel?: boolean;
  fallbackUnknownModel?: boolean;
  includeStopReason?: boolean;
  hasPrecedingContent?: boolean;
}) {
  const modelName = step.model && step.model.trim() !== "" ? step.model : null;
  const identityFields: DetailField[] = [];
  if (includeModel && (modelName !== null || fallbackUnknownModel)) {
    identityFields.push({
      key: "model",
      label: "模型",
      value: modelName ?? "未知",
      fullRow: true,
    });
  }
  if (includeStopReason && step.stopReason) {
    identityFields.push({
      key: "stopReason",
      label: "停止原因",
      value:
        step.stopReason.kind === "other"
          ? `${step.stopReason.kind} ${step.stopReason.value}`
          : step.stopReason.kind,
      fullRow: true,
    });
  }

  const rate = computeTokensPerSecond(step);
  const timingFields: DetailField[] = [];
  if (step.firstTokenMs !== undefined) {
    timingFields.push({ key: "firstToken", label: "首字", value: formatExactDuration(step.firstTokenMs) });
  }
  if (step.modelDurationMs !== undefined) {
    timingFields.push({ key: "modelDuration", label: "模型", value: formatExactDuration(step.modelDurationMs) });
  }
  if (step.durationMs !== undefined) {
    timingFields.push({ key: "stepDuration", label: "整步", value: formatExactDuration(step.durationMs) });
  }
  if (rate !== null) {
    timingFields.push({ key: "rate", label: "速率", value: formatTokensPerSecond(rate) });
  }

  const effectiveUsage = step.usage ?? step.liveUsage;
  const tokenFields: DetailField[] = [];
  if (effectiveUsage?.inputTokens !== undefined) {
    tokenFields.push({ key: "input", label: "上行", value: formatTokenCount(effectiveUsage.inputTokens) });
  }
  if (effectiveUsage?.outputTokens !== undefined) {
    tokenFields.push({ key: "output", label: "下行", value: formatTokenCount(effectiveUsage.outputTokens) });
  }
  if (effectiveUsage?.cacheReadTokens !== undefined) {
    tokenFields.push({
      key: "cacheRead",
      label: "缓存读",
      value: formatTokenCount(effectiveUsage.cacheReadTokens),
    });
  }
  if (effectiveUsage?.cacheCreationTokens !== undefined) {
    tokenFields.push({
      key: "cacheCreation",
      label: "缓存写",
      value: formatTokenCount(effectiveUsage.cacheCreationTokens),
    });
  }
  const cacheStats = stepCacheStats(step);
  if (cacheStats) {
    tokenFields.push({ key: "cacheHitRate", label: "缓存命中", value: formatCacheHitRate(cacheStats) });
  }
  if (effectiveUsage?.reasoningTokens !== undefined) {
    tokenFields.push({
      key: "reasoning",
      label: "推理",
      value: formatTokenCount(effectiveUsage.reasoningTokens),
    });
  }
  const exactCost = formatExactMicroUsdCost(step.costMicroUsd);
  if (exactCost !== null) {
    tokenFields.push({ key: "cost", label: "费用", value: exactCost });
  }

  if (identityFields.length === 0 && timingFields.length === 0 && tokenFields.length === 0) {
    return null;
  }

  const hasIdentity = identityFields.length > 0;
  const hasTiming = timingFields.length > 0;
  return (
    <div data-usage-detail>
      <DetailGridSection
        section="identity"
        fields={identityFields}
        separated={hasPrecedingContent}
      />
      <DetailGridSection
        section="timing"
        fields={timingFields}
        separated={hasPrecedingContent || hasIdentity}
      />
      <DetailGridSection
        section="tokens"
        fields={tokenFields}
        separated={hasPrecedingContent || hasIdentity || hasTiming}
      />
    </div>
  );
}
