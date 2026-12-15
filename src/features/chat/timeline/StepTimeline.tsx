// 汇总条与双模式时间轴壳组件：运行中默认进入过程叙事流，大循环结束默认切回按步回溯视图（正常完成自动收折，
// 点开后全步展开；异常终态保持展开）；外层展开时提供克制的“按步 / 过程”视图切换（patterns.md 第 4 节、T-052）。

import AlignLeft from "~icons/lucide/align-left";
import ChevronRight from "~icons/lucide/chevron-right";
import Clock from "~icons/lucide/clock";
import ListChecks from "~icons/lucide/list-checks";
import ListTree from "~icons/lucide/list-tree";
import { memo, useId, useMemo, useState } from "react";

import { cn } from "@/lib/cn";
import { formatDuration, formatExactDuration, formatLiveDuration } from "@/lib/format";
import { Button } from "@/lib/ui/button";
import { Collapse } from "@/lib/ui/collapse";
import type { TokenUsageDto } from "@/types/ipc-chat";
import type { ApprovalDecision, Platform } from "@/types/ipc-common";
import type { TerminalShellSyntax } from "@/types/ipc-terminal";
import type {
  ApprovalCardItem,
  ChatMessageStatus,
  StepRetryWait,
  TimelineStep,
} from "@/types/ui-chat";

import { turnCacheStats } from "../metrics/cache-stats";
import { ProcessStream } from "./ProcessStream";
import {
  aggregateStepsCost,
  aggregateTurnTokens,
  computeTurnLiveElapsedMs,
  computeTurnOutputRate,
  formatTurnCostTitle,
  formatTurnRateTitle,
} from "./step-format";
import { isPendingApproval } from "./step-projection";
import {
  BreathingDot,
  CacheMicroGroup,
  CostMicroGroup,
  HairlineDivider,
  MICRO_GROUP_CLASS,
  RateMetric,
  ROW_BUTTON_BASE_CLASS,
  ROW_BUTTON_CLASS,
  TokenMicroGroup,
} from "./step-timeline-metrics";
import { StepGroup } from "./StepGroup";
import { useLiveClock } from "../metrics/use-live-clock";

export type TimelineViewMode = "process" | "steps";

const NOOP_APPROVAL = () => undefined;
const EMPTY_APPROVALS: readonly ApprovalCardItem[] = [];

function inferTimelineStatus(steps: readonly TimelineStep[], running: boolean): ChatMessageStatus {
  if (running) return "streaming";
  if (steps.some((step) => step.status === "failed")) return "failed";
  if (steps.some((step) => step.status === "cancelled")) return "cancelled";
  return "completed";
}

function formatRetryCountdown(wait: StepRetryWait, nowMs: number): string {
  const delayMs = Number.isFinite(wait.delayMs) ? Math.max(0, wait.delayMs) : 0;
  const scheduledAtMs = Number.isFinite(wait.scheduledAtMs) ? wait.scheduledAtMs : nowMs;
  const remainingMs = Math.max(0, delayMs - Math.max(0, nowMs - scheduledAtMs));
  const remainingSec = Math.ceil(remainingMs / 1000);
  return remainingSec > 0 ? `剩余 ${remainingSec}s` : "即将重试";
}

export interface StepRetryControl {
  onSkipRetryWait?: () => void;
  onStop?: () => void;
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
  platform?: Platform | null | undefined;
  terminalShellSyntax?: TerminalShellSyntax | null | undefined;
  approvalsByStepId?: ReadonlyMap<string, readonly ApprovalCardItem[]>;
  latestPendingApprovalKey?: string | null;
  alertError?: string | undefined;
  retryControl?: StepRetryControl | undefined;
  onResolveApproval?: (item: ApprovalCardItem, decision: ApprovalDecision) => void;
}

export const StepTimeline = memo(function StepTimeline({
  steps,
  summary,
  summaryUsage,
  hasPendingApproval = false,
  running = false,
  status,
  closingStepId = null,
  workspaceRoot,
  platform,
  terminalShellSyntax,
  approvalsByStepId,
  latestPendingApprovalKey = null,
  alertError,
  retryControl,
  onResolveApproval = NOOP_APPROVAL,
}: StepTimelineProps) {
  const effectiveStatus = status ?? inferTimelineStatus(steps, running);
  const isRunning = effectiveStatus === "streaming";
  const activeRetryWait = isRunning
    ? steps.findLast((step) => step.status === "running" && step.retryWait !== undefined)?.retryWait
    : undefined;
  const outerAutoOpen = effectiveStatus !== "completed";
  const outerLockedOpen =
    hasPendingApproval ||
    activeRetryWait !== undefined ||
    steps.some((step) => (approvalsByStepId?.get(step.id) ?? []).some(isPendingApproval));
  const [outerManualOpen, setOuterManualOpen] = useState<boolean | null>(null);
  const effectiveOuterOpen = outerLockedOpen || (outerManualOpen ?? outerAutoOpen);

  // 视图切换记忆绑定当前生命周期阶段（运行中 vs 终态），大循环结束自动落回终态按步回溯视图（T-052）。
  const autoViewMode: TimelineViewMode = isRunning ? "process" : "steps";
  const [manualView, setManualView] = useState<{
    forRunning: boolean;
    mode: TimelineViewMode;
  } | null>(null);
  const effectiveViewMode: TimelineViewMode =
    manualView !== null && manualView.forRunning === isRunning ? manualView.mode : autoViewMode;
  // 外层收折时隐藏切换入口保持收折胶囊零冗余；外层展开期间（含审批挂起时）允许切入按步视图核查模型与指标。
  const showViewSwitcher = effectiveOuterOpen;

  const listId = useId();

  // 仅当存在运行中且非审批挂起的计时目标（含重试退避倒计时）时开启时钟，空闲/暂停/卸载零后台定时器（ADR-0019 第 2 节、ADR-0034 第 5 节）。
  const hasActiveTicker =
    isRunning &&
    !hasPendingApproval &&
    (Boolean(activeRetryWait) ||
      steps.some((step) => {
        if (step.status !== "running") return false;
        const stepApprovals = approvalsByStepId?.get(step.id) ?? [];
        const stepPaused = step.pausedAtMs !== undefined || stepApprovals.some(isPendingApproval);
        if (stepPaused) return false;
        return (
          step.startedAtMs !== undefined ||
          step.thinkingStartedAtMs !== undefined ||
          step.toolCalls.some(
            (call) =>
              call.status === "running" && call.startedAtMs !== undefined && call.pausedAtMs === undefined,
          )
        );
      }));
  const nowMs = useLiveClock(hasActiveTicker);

  function handleOuterToggle() {
    // 存在 pending/submitting 审批卡锁定展开期间，忽略折叠点击以免篡改手动记忆态（ADR-0017 第 4 节）。
    if (outerLockedOpen) return;
    setOuterManualOpen(!(outerManualOpen ?? outerAutoOpen));
  }

  function handleViewToggle() {
    const nextMode: TimelineViewMode = effectiveViewMode === "process" ? "steps" : "process";
    setManualView(nextMode === autoViewMode ? null : { forRunning: isRunning, mode: nextMode });
  }

  const terminalDurationMs = useMemo(() => {
    if (isRunning) return undefined;
    const timed = steps.filter((step) => step.durationMs !== undefined);
    return timed.length > 0
      ? timed.reduce((sum, step) => sum + (step.durationMs ?? 0), 0)
      : undefined;
  }, [isRunning, steps]);
  const summaryDurationMs = isRunning ? computeTurnLiveElapsedMs(steps, nowMs) : terminalDurationMs;
  const summaryDurationText =
    summaryDurationMs !== undefined
      ? isRunning
        ? formatLiveDuration(summaryDurationMs)
        : formatDuration(summaryDurationMs)
      : null;
  const summaryDurationTitle =
    !isRunning && summaryDurationMs !== undefined
      ? `本轮累计耗时 ${formatExactDuration(summaryDurationMs)}`
      : undefined;
  // 本轮平均速率与缓存命中率仅在终态展示，避免运行中波动并保持过程叙事流汇总条精简（T-056）。
  const summaryRate = useMemo(
    () => (isRunning ? null : computeTurnOutputRate(steps)),
    [isRunning, steps],
  );
  const hasSummaryTiming = summaryDurationText !== null || summaryRate !== null;
  const summaryTokens = useMemo(
    () => aggregateTurnTokens(steps, summaryUsage, effectiveStatus),
    [steps, summaryUsage, effectiveStatus],
  );
  const hasSummaryTokens =
    summaryTokens !== undefined &&
    (summaryTokens.inputTokens !== undefined || summaryTokens.outputTokens !== undefined);
  const summaryCache = useMemo(
    () => (isRunning ? undefined : turnCacheStats(steps)),
    [isRunning, steps],
  );
  const summaryCost = useMemo(
    () => (isRunning ? undefined : aggregateStepsCost(steps)),
    [isRunning, steps],
  );

  return (
    <div data-step-timeline data-timeline-view={effectiveViewMode}>
      <div data-timeline-header className="flex items-start justify-between gap-2">
        {/* status 不支持从内容取名：放在按钮外层，避免 Chromium 算出空的按钮名称 */}
        <div role={isRunning ? "status" : undefined} className="flex min-w-0 flex-1">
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
              "min-h-8 w-auto max-w-full gap-2 bg-surface-raised px-2.5 py-1 text-ui text-fg-secondary shadow-card",
            )}
          >
            <span className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
              <span className="inline-flex min-w-0 max-w-full items-center gap-2">
                {isRunning ? (
                  <BreathingDot />
                ) : (
                  <ListChecks
                    size={14}
                    strokeWidth={1.6}
                    aria-hidden
                    className={cn(
                      "shrink-0",
                      effectiveStatus === "failed" ? "text-danger" : "text-fg-secondary",
                    )}
                  />
                )}
                <span className="min-w-0 truncate font-medium text-fg tabular-nums" title={summary}>
                  {summary}
                </span>
              </span>
              {hasSummaryTiming && " "}
              {hasSummaryTiming && (
                <span data-metric-group="duration" className={MICRO_GROUP_CLASS}>
                  {summaryDurationText && (
                    <span
                      data-summary-duration
                      title={summaryDurationTitle}
                      className="inline-flex items-center gap-1"
                    >
                      <Clock size={12} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
                      <span className="font-medium text-fg">{summaryDurationText}</span>
                    </span>
                  )}
                  {summaryDurationText && summaryRate !== null && (
                    <>
                      {" "}
                      <HairlineDivider />
                    </>
                  )}
                  {summaryRate !== null && (
                    <RateMetric rate={summaryRate.rate} title={formatTurnRateTitle(summaryRate)} scope="turn" />
                  )}
                </span>
              )}
              {hasSummaryTokens && summaryTokens && " "}
              {hasSummaryTokens && summaryTokens && (
                <TokenMicroGroup tokens={summaryTokens} dataAttr="summary" live={isRunning} />
              )}
              {summaryCache && " "}
              {summaryCache && <CacheMicroGroup stats={summaryCache} scope="turn" />}
              {summaryCost && " "}
              {summaryCost && (
                <CostMicroGroup
                  costMicroUsd={summaryCost.totalMicroUsd}
                  title={formatTurnCostTitle(summaryCost)}
                  scope="turn"
                />
              )}
            </span>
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
        {showViewSwitcher && (
          <button
            type="button"
            data-timeline-view-toggle
            aria-label={effectiveViewMode === "process" ? "切换为按步查看" : "切换为过程视图"}
            title={effectiveViewMode === "process" ? "切换为按步回溯视图" : "切换为过程叙事视图"}
            onClick={handleViewToggle}
            className="inline-flex h-8 shrink-0 items-center gap-1 rounded-sm px-2 text-meta text-fg-secondary transition-colors duration-140 ease-apple hover:bg-fill-hover hover:text-fg focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
          >
            {effectiveViewMode === "process" ? (
              <>
                <ListTree size={12} strokeWidth={1.6} aria-hidden className="shrink-0" />
                <span>按步</span>
              </>
            ) : (
              <>
                <AlignLeft size={12} strokeWidth={1.6} aria-hidden className="shrink-0" />
                <span>过程</span>
              </>
            )}
          </button>
        )}
      </div>
      <Collapse open={effectiveOuterOpen} id={listId}>
        {activeRetryWait && (
          <div
            data-timeline-retry-wait
            role="status"
            className="mt-1.5 flex flex-wrap items-center justify-between gap-x-3 gap-y-2 rounded-sm bg-warning-soft px-3 py-2 text-ui text-warning"
          >
            <div className="flex min-w-0 flex-1 items-start gap-2">
              <Clock
                size={14}
                strokeWidth={1.6}
                aria-hidden
                className="mt-0.5 shrink-0 text-warning"
              />
              <div className="min-w-0 flex-1">
                <p className="text-meta font-medium text-warning tabular-nums">
                  {`等待重试 · 第 ${Math.min(activeRetryWait.attemptIndex + 1, activeRetryWait.maxAttempts)}/${activeRetryWait.maxAttempts} 次尝试 · ${formatRetryCountdown(activeRetryWait, nowMs)}`}
                </p>
                {activeRetryWait.reason.trim() !== "" && (
                  <p className="mt-0.5 break-words text-meta text-warning">
                    {activeRetryWait.reason}
                  </p>
                )}
              </div>
            </div>
            {(retryControl?.onSkipRetryWait || retryControl?.onStop) && (
              <div className="ml-auto flex shrink-0 items-center gap-1.5">
                {retryControl.onSkipRetryWait && (
                  <Button variant="outline" size="sm" onClick={retryControl.onSkipRetryWait}>
                    立即重试
                  </Button>
                )}
                {retryControl.onStop && (
                  <Button variant="plain" size="sm" onClick={retryControl.onStop}>
                    停止
                  </Button>
                )}
              </div>
            )}
          </div>
        )}
        {effectiveViewMode === "process" ? (
          <ProcessStream
            steps={steps}
            isRunning={isRunning}
            nowMs={nowMs}
            outerOpen={effectiveOuterOpen}
            closingStepId={closingStepId}
            workspaceRoot={workspaceRoot}
            platform={platform}
            terminalShellSyntax={terminalShellSyntax}
            approvalsByStepId={approvalsByStepId}
            latestPendingApprovalKey={latestPendingApprovalKey}
            alertError={alertError}
            onResolveApproval={onResolveApproval}
          />
        ) : (
          <ol aria-label="执行步骤" className="mt-1 ml-1.5 space-y-1 border-l border-hairline py-0.5 pl-2">
            {steps.map((step, index) => {
              const stepHasActiveClock =
                step.status === "running" || step.toolCalls.some((call) => call.status === "running");
              return (
                <StepGroup
                  key={step.id}
                  step={step}
                  displayIndex={index + 1}
                  isLastStep={index === steps.length - 1}
                  turnStatus={effectiveStatus}
                  nowMs={stepHasActiveClock ? nowMs : 0}
                  outerOpen={effectiveOuterOpen}
                  hideText={closingStepId === step.id}
                  workspaceRoot={workspaceRoot}
                  platform={platform}
                  terminalShellSyntax={terminalShellSyntax}
                  approvals={approvalsByStepId?.get(step.id) ?? EMPTY_APPROVALS}
                  latestPendingApprovalKey={latestPendingApprovalKey}
                  alertError={alertError}
                  onResolveApproval={onResolveApproval}
                />
              );
            })}
          </ol>
        )}
      </Collapse>
    </div>
  );
});
