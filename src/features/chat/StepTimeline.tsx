// 汇总条与按步聚合时间轴壳组件：流中展开、正常完成自动收折（尊重用户手动切换）、异常终态保持展开；
// 外层 1px 竖向导轨无外框卡片、无阴影（patterns.md 第 4 节、ADR-0017/0019）。

import { ChevronRight, Clock, ListChecks } from "lucide-react";
import { useId, useState } from "react";

import { cn } from "@/lib/cn";
import { Collapse } from "@/lib/ui/collapse";
import type { TokenUsageDto } from "@/types/ipc-chat";
import type { ApprovalDecision } from "@/types/ipc-common";
import type { ApprovalCardItem, ChatMessageStatus, TimelineStep } from "@/types/ui-chat";

import {
  aggregateTurnTokens,
  computeTurnLiveElapsedMs,
  formatDuration,
  formatLiveSeconds,
} from "./step-format";
import { isPendingApproval } from "./step-projection";
import {
  BreathingDot,
  MICRO_GROUP_CLASS,
  ROW_BUTTON_BASE_CLASS,
  ROW_BUTTON_CLASS,
  TokenMicroGroup,
} from "./step-timeline-metrics";
import { StepGroup } from "./StepGroup";
import { useLiveClock } from "./use-live-clock";

const NOOP_APPROVAL = () => undefined;

function inferTimelineStatus(steps: readonly TimelineStep[], running: boolean): ChatMessageStatus {
  if (running) return "streaming";
  if (steps.some((step) => step.status === "failed")) return "failed";
  if (steps.some((step) => step.status === "cancelled")) return "cancelled";
  return "completed";
}

export interface StepTimelineProps {
  steps: readonly TimelineStep[];
  summary: string;
  summaryUsage?: TokenUsageDto | undefined;
  hasPendingApproval?: boolean;
  running?: boolean;
  status?: ChatMessageStatus;
  closingStepId?: string | null;
  workspaceRoot?: string | null | undefined;
  approvalsByStepId?: ReadonlyMap<string, readonly ApprovalCardItem[]>;
  latestPendingApprovalKey?: string | null;
  onResolveApproval?: (item: ApprovalCardItem, decision: ApprovalDecision) => void;
}

export function StepTimeline({
  steps,
  summary,
  summaryUsage,
  hasPendingApproval = false,
  running = false,
  status,
  closingStepId = null,
  workspaceRoot,
  approvalsByStepId,
  latestPendingApprovalKey = null,
  onResolveApproval = NOOP_APPROVAL,
}: StepTimelineProps) {
  const effectiveStatus = status ?? inferTimelineStatus(steps, running);
  const isRunning = effectiveStatus === "streaming";
  const outerAutoOpen = effectiveStatus !== "completed";
  const outerLockedOpen =
    hasPendingApproval ||
    steps.some((step) => (approvalsByStepId?.get(step.id) ?? []).some(isPendingApproval));
  const [outerManualOpen, setOuterManualOpen] = useState<boolean | null>(null);
  const effectiveOuterOpen = outerLockedOpen || (outerManualOpen ?? outerAutoOpen);
  const listId = useId();

  // 仅当存在运行中且非审批挂起的计时目标时开启 100ms 时钟，空闲/暂停/卸载零后台定时器（ADR-0019 第 2 节）。
  const hasActiveTicker =
    isRunning &&
    !hasPendingApproval &&
    steps.some((step) => {
      if (step.status !== "running") return false;
      const stepApprovals = approvalsByStepId?.get(step.id) ?? [];
      const stepPaused = step.pausedAtMs !== undefined || stepApprovals.some(isPendingApproval);
      if (stepPaused) return false;
      return (
        step.startedAtMs !== undefined ||
        step.toolCalls.some(
          (call) =>
            call.status === "running" && call.startedAtMs !== undefined && call.pausedAtMs === undefined,
        )
      );
    });
  const nowMs = useLiveClock(hasActiveTicker);

  function handleOuterToggle() {
    // 存在 pending/submitting 审批卡锁定展开期间，忽略折叠点击以免篡改手动记忆态（ADR-0017 第 4 节）。
    if (outerLockedOpen) return;
    setOuterManualOpen(!(outerManualOpen ?? outerAutoOpen));
  }

  const summaryDurationMs = isRunning
    ? computeTurnLiveElapsedMs(steps, nowMs)
    : (() => {
        const timed = steps.filter((step) => step.durationMs !== undefined);
        return timed.length > 0
          ? timed.reduce((sum, step) => sum + (step.durationMs ?? 0), 0)
          : undefined;
      })();
  const summaryDurationText =
    summaryDurationMs !== undefined
      ? isRunning
        ? formatLiveSeconds(summaryDurationMs)
        : formatDuration(summaryDurationMs)
      : null;
  const summaryTokens = aggregateTurnTokens(steps, summaryUsage, effectiveStatus);
  const hasSummaryTokens =
    summaryTokens !== undefined &&
    (summaryTokens.inputTokens !== undefined || summaryTokens.outputTokens !== undefined);

  return (
    <div data-step-timeline>
      {/* status 不支持从内容取名：放在按钮内部会让 Chromium 算出空的按钮名称，所以包在按钮外层 */}
      <div role={isRunning ? "status" : undefined} className="flex">
        <button
          type="button"
          aria-expanded={effectiveOuterOpen}
          aria-disabled={outerLockedOpen || undefined}
          aria-controls={listId}
          onClick={handleOuterToggle}
          className={cn(
            outerLockedOpen
              ? `${ROW_BUTTON_BASE_CLASS} cursor-default`
              : `${ROW_BUTTON_CLASS} hover:text-fg`,
            "-mx-2 min-h-8 w-auto max-w-full flex-wrap gap-x-2 gap-y-1 py-1 text-ui text-fg-secondary",
          )}
        >
          <span className="inline-flex min-w-0 max-w-full items-center gap-2">
            {isRunning ? (
              <BreathingDot />
            ) : (
              <ListChecks size={14} strokeWidth={1.6} aria-hidden className="shrink-0" />
            )}
            <span className="min-w-0 truncate tabular-nums" title={summary}>
              {summary}
            </span>
          </span>
          {summaryDurationText && " "}
          {summaryDurationText && (
            <span data-summary-duration data-metric-group="duration" className={MICRO_GROUP_CLASS}>
              <Clock size={12} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
              <span className="font-medium text-fg">{summaryDurationText}</span>
            </span>
          )}
          {hasSummaryTokens && summaryTokens && " "}
          {hasSummaryTokens && summaryTokens && (
            <TokenMicroGroup tokens={summaryTokens} dataAttr="summary" live={isRunning} />
          )}
          {!outerLockedOpen && (
            <ChevronRight
              size={14}
              strokeWidth={1.6}
              aria-hidden
              className={cn(
                "shrink-0 transition-transform duration-180 ease-apple",
                effectiveOuterOpen && "rotate-90",
              )}
            />
          )}
        </button>
      </div>
      <Collapse open={effectiveOuterOpen} id={listId}>
        <ol aria-label="执行步骤" className="mt-1 ml-1.5 space-y-1 border-l border-hairline py-0.5 pl-2">
          {steps.map((step, index) => (
            <StepGroup
              key={step.id}
              step={step}
              displayIndex={index + 1}
              totalSteps={steps.length}
              isLastStep={index === steps.length - 1}
              turnStatus={effectiveStatus}
              nowMs={nowMs}
              outerOpen={effectiveOuterOpen}
              hideText={closingStepId === step.id}
              workspaceRoot={workspaceRoot}
              approvals={approvalsByStepId?.get(step.id) ?? []}
              latestPendingApprovalKey={latestPendingApprovalKey}
              onResolveApproval={onResolveApproval}
            />
          ))}
        </ol>
      </Collapse>
    </div>
  );
}
