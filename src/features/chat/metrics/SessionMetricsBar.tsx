import CircleDollarSign from "~icons/lucide/circle-dollar-sign";
import Clock from "~icons/lucide/clock";
import Database from "~icons/lucide/database";
import Gauge from "~icons/lucide/gauge";
import { Fragment, type ReactNode } from "react";

import { formatDuration } from "@/lib/format";
import { formatMicroUsdCost } from "@/shared/model-metadata";

import {
  ContextStatusPopover,
  type ContextStatusPopoverProps,
} from "../compaction/ContextStatusPopover";
import { formatCompactRate } from "../timeline/step-format";

import { formatCacheHitRate, formatCacheHitTitle } from "./cache-stats";
import {
  formatSessionCostTitle,
  formatSessionDurationTitle,
  formatSessionRateTitle,
  type SessionMetrics,
} from "./session-metrics";

export type SessionContextBarProps = ContextStatusPopoverProps;

export interface SessionMetricsBarProps {
  metrics: SessionMetrics | null;
  context?: SessionContextBarProps;
}

/**
 * 悬浮输入舱正下方的会话级信息带（T-073 / T-085 / T-099 / T-120）：
 * 无边框、无底色、无阴影，按需渲染「耗时 | tok/s | 缓存命中 | 费用 | 上下文」，以 1px 发丝竖线分隔，
 * 不与上方抬升输入舱争夺视觉重心；点击上下文微项向上弹出精简只读上下文占用浮层。
 */
export function SessionMetricsBar({ metrics, context }: SessionMetricsBarProps) {
  const items: Array<{ key: string; node: ReactNode }> = [];

  if (metrics?.duration) {
    items.push({
      key: "duration",
      node: (
        <span
          data-session-duration
          title={formatSessionDurationTitle(metrics.duration)}
          className="inline-flex items-center gap-1"
        >
          <Clock size={12} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
          <span>
            耗时{" "}
            <span className="font-medium text-fg">
              {formatDuration(metrics.duration.totalMs)}
            </span>
          </span>
        </span>
      ),
    });
  }

  if (metrics?.outputRate) {
    items.push({
      key: "rate",
      node: (
        <span
          data-session-rate
          title={formatSessionRateTitle(metrics.outputRate)}
          className="inline-flex items-center gap-1"
        >
          <Gauge size={12} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
          <span>
            <span className="font-medium text-fg">
              {formatCompactRate(metrics.outputRate.rate)}
            </span>{" "}
            tok/s
          </span>
        </span>
      ),
    });
  }

  if (metrics?.cache) {
    items.push({
      key: "cache",
      node: (
        <span
          data-session-cache
          title={formatCacheHitTitle(metrics.cache, { scope: "session" })}
          className="inline-flex items-center gap-1"
        >
          <Database size={12} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
          <span>
            缓存命中{" "}
            <span className="font-medium text-fg">{formatCacheHitRate(metrics.cache)}</span>
          </span>
        </span>
      ),
    });
  }

  if (metrics?.cost) {
    const formattedCost = formatMicroUsdCost(metrics.cost.totalMicroUsd);
    if (formattedCost !== null) {
      items.push({
        key: "cost",
        node: (
          <span
            data-session-cost
            title={formatSessionCostTitle(metrics.cost)}
            className="inline-flex items-center gap-1"
          >
            <CircleDollarSign
              size={12}
              strokeWidth={1.6}
              aria-hidden
              className="shrink-0 text-fg-secondary"
            />
            <span>
              费用 <span className="font-medium text-fg">{formattedCost}</span>
            </span>
          </span>
        ),
      });
    }
  }

  if (context) {
    items.push({
      key: "context",
      node: <ContextStatusPopover {...context} />,
    });
  }

  if (items.length === 0) return null;

  return (
    <div
      data-session-metrics
      role="region"
      aria-label="会话统计"
      className="mt-2 flex flex-wrap items-center justify-center gap-x-2.5 gap-y-1 px-2 text-meta text-fg-secondary tabular-nums select-none"
    >
      {items.map((item, index) => (
        <Fragment key={item.key}>
          {index > 0 && <span aria-hidden className="h-2.5 w-px shrink-0 bg-hairline" />}
          {item.node}
        </Fragment>
      ))}
    </div>
  );
}
