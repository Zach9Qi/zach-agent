// 单步聚合容器：双行结构化步头（首行步序+模型名+整步耗时，次行左对齐极简微分组指标带），
// 严禁卡片套框、彩色左竖条、彩色胶囊、渐变与阴影（ADR-0017/0019、patterns.md 第 4 节）。

import ChevronRight from "~icons/lucide/chevron-right";
import Clock from "~icons/lucide/clock";
import { memo, useId, useState } from "react";

import { cn } from "@/lib/cn";
import { formatDuration, formatExactDuration, formatLiveDuration } from "@/lib/format";
import { Collapse } from "@/lib/ui/collapse";
import { formatMicroUsdCost } from "@/shared/model-metadata";
import type { ApprovalDecision, Platform } from "@/types/ipc-common";
import type { TerminalShellSyntax } from "@/types/ipc-terminal";
import type {
  ApprovalCardItem,
  ChatMessageStatus,
  TimelineStep,
} from "@/types/ui-chat";

import { ApprovalCard } from "../approval/ApprovalCard";
import { MarkdownContent } from "../MarkdownContent";
import { stepCacheStats } from "../metrics/cache-stats";
import {
  aggregateStepTokens,
  computeLiveElapsedMs,
  computeTokensPerSecond,
  formatStepCostTitle,
} from "./step-format";
import {
  approvalCardKey,
  buildStepRows,
  isPendingApproval,
  isStepWaitingForFirstToken,
  isVisibleFallbackApproval,
  partitionStepApprovals,
} from "./step-projection";
import {
  BreathingDot,
  CacheMicroGroup,
  CostMicroGroup,
  HairlineDivider,
  MICRO_GROUP_CLASS,
  RateMetric,
  TokenMicroGroup,
} from "./step-timeline-metrics";
import { StepAttemptsRow } from "./StepAttemptsRow";
import { AbnormalRow, ModelRow, ReasoningRow, ToolRow } from "./StepTimelineRows";

const STEP_BUTTON_BASE =
  "flex w-full min-w-0 flex-col rounded-sm px-2 py-1 text-left transition-colors duration-140 ease-apple " +
  "focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none";

const STEP_BUTTON = `${STEP_BUTTON_BASE} hover:bg-fill-hover`;
const EMPTY_APPROVALS: readonly ApprovalCardItem[] = [];

function computeStepAutoOpen(
  turnStatus: ChatMessageStatus,
  step: TimelineStep,
  isLastStep: boolean,
): boolean {
  // 终态回溯视图：展开外层后全部步骤默认展开，方便一次回溯每步结果；单步仍可手动收起（T-052）。
  if (turnStatus !== "streaming") return true;
  // 流中用户手动切入按步视图时保持 T-041 逐步收起策略：已有后继的已完成步收起，运行/失败/末步展开。
  return step.status !== "completed" || isLastStep;
}

export interface StepGroupProps {
  step: TimelineStep;
  displayIndex: number;
  isLastStep: boolean;
  turnStatus: ChatMessageStatus;
  nowMs: number;
  outerOpen: boolean;
  hideText: boolean;
  workspaceRoot?: string | null | undefined;
  platform?: Platform | null | undefined;
  terminalShellSyntax?: TerminalShellSyntax | null | undefined;
  approvals: readonly ApprovalCardItem[];
  latestPendingApprovalKey: string | null;
  alertError?: string | undefined;
  onResolveApproval: (item: ApprovalCardItem, decision: ApprovalDecision) => void;
}

export const StepGroup = memo(function StepGroup({
  step,
  displayIndex,
  isLastStep,
  turnStatus,
  nowMs,
  outerOpen,
  hideText,
  workspaceRoot,
  platform,
  terminalShellSyntax,
  approvals,
  latestPendingApprovalKey,
  alertError,
  onResolveApproval,
}: StepGroupProps) {
  const stepAutoOpen = computeStepAutoOpen(turnStatus, step, isLastStep);
  const stepLockedOpen = approvals.some(isPendingApproval);
  const [manualOpen, setManualOpen] = useState<boolean | null>(null);
  const effectiveOpen = stepLockedOpen || (manualOpen ?? stepAutoOpen);
  const bodyId = useId();

  function handleStepToggle() {
    // 存在 pending/submitting 审批卡锁定展开期间，忽略折叠点击以免破坏原有展开记忆（ADR-0017 第 4 节）。
    if (stepLockedOpen) return;
    setManualOpen(!(manualOpen ?? stepAutoOpen));
  }

  const label = `第 ${displayIndex} 步`;
  const modelName = step.model && step.model.trim() !== "" ? step.model : null;
  const isStepRunning = step.status === "running";
  const stepAwaitingApproval = isStepRunning && (stepLockedOpen || step.pausedAtMs !== undefined);
  const liveStepMs = isStepRunning ? computeLiveElapsedMs(step, nowMs) : undefined;
  // 审批挂起时仅顶部汇总条展示“等待审批”，步头右侧保持静态冻结耗时（无耗时则留空、无额外呼吸点，T-051）。
  const stepRightStatus = isStepRunning
    ? liveStepMs !== undefined
      ? formatLiveDuration(liveStepMs)
      : null
    : step.durationMs !== undefined
      ? formatDuration(step.durationMs)
      : null;
  const stepDurationTitle =
    !isStepRunning && step.durationMs !== undefined && stepRightStatus !== null
      ? (() => {
          const exact = formatExactDuration(step.durationMs);
          return exact !== stepRightStatus ? exact : undefined;
        })()
      : undefined;

  const waitingForFirstToken = isStepWaitingForFirstToken(step);
  const showWaitingTtft = waitingForFirstToken && liveStepMs !== undefined;
  const hasLockedTtft = !showWaitingTtft && step.firstTokenMs !== undefined;
  const rate = computeTokensPerSecond(step);
  const hasTimingGroup = showWaitingTtft || hasLockedTtft || rate !== null;
  const stepTokens = aggregateStepTokens(step);
  const hasTokenGroup =
    stepTokens !== undefined &&
    (stepTokens.inputTokens !== undefined || stepTokens.outputTokens !== undefined);
  const cacheStats = stepCacheStats(step);
  const formattedStepCost =
    step.costMicroUsd !== undefined ? formatMicroUsdCost(step.costMicroUsd) : null;
  const hasSecondaryRow =
    hasTimingGroup || hasTokenGroup || cacheStats !== undefined || formattedStepCost !== null;

  const rows = buildStepRows(step, { hideText });
  const leadRow = rows.find((row) => row.kind === "reasoning" || row.kind === "model");
  const toolRows = rows.filter((row): row is Extract<typeof row, { kind: "tool" }> => row.kind === "tool");
  const abnormalRow = rows.find((row) => row.kind === "abnormal");
  const visibleStepText = !hideText && step.text ? step.text : null;

  const { byToolUseId: approvalsByToolUseId, trailing: rawTrailingApprovals } = partitionStepApprovals(
    step.toolCalls,
    approvals,
  );
  const trailingApprovals = rawTrailingApprovals.filter(isVisibleFallbackApproval);
  const stepVisible = outerOpen && effectiveOpen;

  return (
    <li data-timeline-step={step.id} data-step-index={step.stepIndex}>
      <button
        type="button"
        aria-expanded={effectiveOpen}
        aria-disabled={stepLockedOpen || undefined}
        aria-controls={bodyId}
        onClick={handleStepToggle}
        className={cn(stepLockedOpen ? `${STEP_BUTTON_BASE} cursor-default` : STEP_BUTTON, "min-h-7 text-ui")}
      >
        <span data-step-primary className="flex w-full min-w-0 items-center gap-2">
          <ChevronRight
            size={14}
            strokeWidth={1.6}
            aria-hidden
            className={cn(
              "shrink-0 text-fg-secondary transition-transform duration-180 ease-apple",
              effectiveOpen && "rotate-90",
              // 锁定期保留图标占位，避免首行“第 K 步”左移并与次行 pl-5.5 错位。
              stepLockedOpen && "invisible",
            )}
          />
          <span className="flex min-w-0 flex-1 items-center gap-1.5">
            <span data-step-label className="shrink-0 font-medium text-fg">
              {label}
            </span>
            {/* 空格须作为独立文本节点，确保按钮可访问名称在步序、模型、耗时与指标间保持清晰分隔 */}
            {modelName && " "}
            {modelName && (
              <span
                data-step-model
                title={modelName}
                className="min-w-0 truncate font-mono text-meta text-fg-secondary"
              >
                {modelName}
              </span>
            )}
          </span>
          {stepRightStatus && " "}
          {stepRightStatus && (
            <span
              data-step-duration
              title={stepDurationTitle}
              className="shrink-0 text-meta text-fg-secondary tabular-nums"
            >
              {stepRightStatus}
            </span>
          )}
          {isStepRunning && !stepAwaitingApproval && <BreathingDot />}
        </span>

        {hasSecondaryRow && (
          <>
            {" "}
            <span
              data-step-metrics
              className="mt-1 flex w-full min-w-0 flex-wrap items-center gap-x-2 gap-y-1 pl-5.5 text-meta tabular-nums"
            >
              {hasTimingGroup && (
                <span data-metric-group="timing" className={MICRO_GROUP_CLASS}>
                  {showWaitingTtft && (
                    <span className="inline-flex items-center gap-1">
                      <Clock size={12} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
                      <span className="text-fg-secondary">等待首字</span>
                      {" "}
                      <span className="font-medium text-fg">{formatLiveDuration(liveStepMs)}</span>
                    </span>
                  )}
                  {hasLockedTtft && (
                    <span className="inline-flex items-center gap-1">
                      <Clock size={12} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
                      <span className="text-fg-secondary">首字</span>
                      {" "}
                      <span className="font-medium text-fg">{formatDuration(step.firstTokenMs as number)}</span>
                    </span>
                  )}
                  {(showWaitingTtft || hasLockedTtft) && rate !== null && (
                    <>
                      {" "}
                      <HairlineDivider />
                    </>
                  )}
                  {rate !== null && <RateMetric rate={rate} />}
                </span>
              )}
              {hasTimingGroup && hasTokenGroup && " "}
              {hasTokenGroup && stepTokens && (
                <TokenMicroGroup tokens={stepTokens} dataAttr="step" live={turnStatus === "streaming"} />
              )}
              {(hasTimingGroup || hasTokenGroup) && cacheStats && " "}
              {cacheStats && <CacheMicroGroup stats={cacheStats} />}
              {(hasTimingGroup || hasTokenGroup || cacheStats !== undefined) &&
                formattedStepCost !== null &&
                " "}
              {formattedStepCost !== null && step.costMicroUsd !== undefined && (
                <CostMicroGroup
                  costMicroUsd={step.costMicroUsd}
                  title={formatStepCostTitle(step.costMicroUsd)}
                  scope="step"
                />
              )}
            </span>
          </>
        )}
      </button>

      <Collapse open={effectiveOpen} id={bodyId}>
        <div className="space-y-1 pt-0.5 pb-1 pl-1.5 @lg:pl-3">
          {leadRow && (
            <ul aria-label={`${label}推理与响应`} className="space-y-0.5">
              {leadRow.kind === "reasoning" ? (
                <ReasoningRow
                  key={leadRow.key}
                  step={leadRow.step}
                  nowMs={nowMs}
                  stepAwaitingApproval={stepAwaitingApproval}
                />
              ) : (
                <ModelRow
                  key={leadRow.key}
                  step={leadRow.step}
                  nowMs={nowMs}
                  stepAwaitingApproval={stepAwaitingApproval}
                  suppressHeaderDuplicates
                />
              )}
            </ul>
          )}

          {visibleStepText !== null && (
            <div data-step-text className="px-2 py-1 text-body text-fg">
              <MarkdownContent content={visibleStepText} />
            </div>
          )}

          {toolRows.length > 0 && (
            <ul aria-label={`${label}工具调用`} className="space-y-0.5">
              {toolRows.map((row) => (
                <ToolRow
                  key={row.key}
                  step={row.step}
                  call={row.call}
                  nowMs={nowMs}
                  stepVisible={stepVisible}
                  workspaceRoot={workspaceRoot}
                  platform={platform}
                  terminalShellSyntax={terminalShellSyntax}
                  approvals={approvalsByToolUseId.get(row.call.toolUseId) ?? EMPTY_APPROVALS}
                  latestPendingApprovalKey={latestPendingApprovalKey}
                  alertError={alertError}
                  onResolveApproval={onResolveApproval}
                />
              ))}
            </ul>
          )}

          {trailingApprovals.length > 0 && (
            <div data-step-approvals className="px-2">
              {trailingApprovals.map((card) => {
                const key = approvalCardKey(card);
                return (
                  <ApprovalCard
                    key={key}
                    item={card}
                    workspaceRoot={workspaceRoot}
                    autoFocus={key === latestPendingApprovalKey}
                    onResolve={onResolveApproval}
                  />
                );
              })}
            </div>
          )}

          {abnormalRow && (
            <ul aria-label={`${label}状态`} className="space-y-0.5">
              <AbnormalRow key={abnormalRow.key} step={abnormalRow.step} alertError={alertError} />
            </ul>
          )}

          {step.attempts && step.attempts.length > 0 && (
            <ul aria-label={`${label}重试记录`} className="space-y-0.5">
              <StepAttemptsRow attempts={step.attempts} />
            </ul>
          )}
        </div>
      </Collapse>
    </li>
  );
});
