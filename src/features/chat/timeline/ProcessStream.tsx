// 运行态过程叙事流：去掉“第 K 步”边界与步级遥测，按语义块（叙述正文、实时思考、跨步探索簇、
// 变更与终端里程碑、流内审批与超长前序按需折叠）连续呈现工作过程（T-052、patterns.md 第 4 节）。

import ChevronRight from "~icons/lucide/chevron-right";
import Lightbulb from "~icons/lucide/lightbulb";
import Search from "~icons/lucide/search";
import { useEffect, useId, useRef, useState } from "react";

import { cn } from "@/lib/cn";
import { firstNonEmptyLine } from "@/lib/format";
import { Collapse } from "@/lib/ui/collapse";
import type { ApprovalDecision, Platform } from "@/types/ipc-common";
import type { TerminalShellSyntax } from "@/types/ipc-terminal";
import type { ApprovalCardItem, TimelineStep } from "@/types/ui-chat";

import { ApprovalCard } from "../approval/ApprovalCard";
import { MarkdownContent } from "../MarkdownContent";
import {
  buildProcessBlocks,
  formatEditDiffStats,
  formatExplorationSummary,
  formatFoldedPrefixSummary,
  splitProcessBlocksForFolding,
  type ProcessBlock,
} from "./process-projection";
import { computeLiveElapsedMs } from "./step-format";
import { approvalCardKey, isPendingApproval } from "./step-projection";
import { Metric, ROW_BUTTON_CLASS } from "./step-timeline-metrics";
import { StepAttemptsRow } from "./StepAttemptsRow";
import { AbnormalRow, ModelRow, ToolRow } from "./StepTimelineRows";

type ExpandMode = "idle" | "auto" | "open" | "closed";

function ProcessThinkingRow({
  step,
  running,
  nowMs,
  containerVisible,
  stepAwaitingApproval,
}: {
  step: TimelineStep;
  running: boolean;
  nowMs: number;
  containerVisible: boolean;
  stepAwaitingApproval: boolean;
}) {
  const hasPlainText = Boolean(step.thinkingText && step.thinkingText.trim().length > 0);
  const autoExpand = containerVisible && running && hasPlainText && !stepAwaitingApproval;
  const [manualMode, setManualMode] = useState<"open" | "closed" | null>(null);
  const preRef = useRef<HTMLPreElement | null>(null);
  const detailId = useId();

  const mode: ExpandMode = manualMode ?? (autoExpand ? "auto" : "idle");
  const open = mode === "open" || mode === "auto";

  // 自动预览态随思考增量滚到底部；用户手动点开看全文（mode === "open"）时不抢滚动位置。
  useEffect(() => {
    if (!running || mode !== "auto") return;
    const pre = preRef.current;
    if (pre) {
      pre.scrollTop = pre.scrollHeight;
    }
  }, [step.thinkingText, running, mode]);

  const liveMs = running
    ? computeLiveElapsedMs(
        {
          startedAtMs: step.thinkingStartedAtMs ?? step.startedAtMs,
          pausedAtMs: step.pausedAtMs,
          excludedWaitMs: step.excludedWaitMs,
        },
        nowMs,
      )
    : undefined;
  // 顶部汇总条已展示“正在思考”，行内保持与其他动作行一致的简洁动词“思考” / “已思考”，避免上下两行重复“正在思考”。
  const action = running ? "思考" : "已思考";
  const target = open
    ? !hasPlainText && step.hasRedactedThinking
      ? "内容已加密"
      : ""
    : step.thinkingText
      ? firstNonEmptyLine(step.thinkingText)
      : "内容已加密";

  return (
    <li data-process-block="thinking">
      <button
        type="button"
        aria-expanded={open}
        aria-controls={detailId}
        onClick={() => setManualMode(open ? "closed" : "open")}
        className={cn(ROW_BUTTON_CLASS, "h-7 text-ui")}
      >
        <Lightbulb size={14} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
        <span className="min-w-0 flex-1 truncate">
          <span className="text-fg">{action}</span>
          {target && " "}
          {target && <span className="text-fg-secondary">{target}</span>}
        </span>
        <Metric
          running={running}
          awaitingApproval={running && stepAwaitingApproval}
          durationMs={running ? undefined : step.thinkingDurationMs}
          liveMs={liveMs}
        />
      </button>
      <Collapse open={open} id={detailId}>
        <section
          aria-label="思考过程详情"
          className="mb-1.5 ml-2 rounded-sm bg-surface-subtle p-2.5 text-meta text-fg-secondary @lg:ml-7.5"
        >
          {step.thinkingText && (
            <pre
              ref={preRef}
              data-live-thinking={running ? "true" : undefined}
              className={cn(
                "overflow-auto font-sans whitespace-pre-wrap",
                mode === "auto" ? "max-h-24" : "max-h-48",
              )}
            >
              {step.thinkingText}
            </pre>
          )}
          {step.hasRedactedThinking && (
            <p className={cn(step.thinkingText && "mt-2")}>部分推理内容已由模型加密，无法查看</p>
          )}
        </section>
      </Collapse>
    </li>
  );
}

function ExplorationClusterRow({
  block,
  nowMs,
  containerVisible,
  workspaceRoot,
  platform,
  terminalShellSyntax,
  latestPendingApprovalKey,
  onResolveApproval,
}: {
  block: Extract<ProcessBlock, { kind: "exploration" }>;
  nowMs: number;
  containerVisible: boolean;
  workspaceRoot?: string | null | undefined;
  platform?: Platform | null | undefined;
  terminalShellSyntax?: TerminalShellSyntax | null | undefined;
  latestPendingApprovalKey: string | null;
  onResolveApproval: (item: ApprovalCardItem, decision: ApprovalDecision) => void;
}) {
  const [manualOpen, setManualOpen] = useState<boolean | null>(null);
  const open = manualOpen ?? block.active;
  const bodyId = useId();
  const runningItem = block.items.findLast((item) => item.call.status === "running");
  const isRunning = runningItem !== undefined;
  const liveMs = runningItem ? computeLiveElapsedMs(runningItem.call, nowMs) : undefined;
  const summaryText = formatExplorationSummary(block);

  return (
    <li data-process-block="exploration">
      <button
        type="button"
        aria-expanded={open}
        aria-controls={bodyId}
        onClick={() => setManualOpen(!open)}
        className={cn(ROW_BUTTON_CLASS, "h-7 text-ui")}
      >
        <ChevronRight
          size={14}
          strokeWidth={1.6}
          aria-hidden
          className={cn(
            "shrink-0 text-fg-secondary transition-transform duration-180 ease-apple",
            open && "rotate-90",
          )}
        />
        <Search size={14} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
        <span className="min-w-0 flex-1 truncate text-fg-secondary">{summaryText}</span>
        <Metric running={isRunning} durationMs={block.totalDurationMs} liveMs={liveMs} />
      </button>
      <Collapse open={open} id={bodyId}>
        <ul aria-label="查阅明细" className="space-y-0.5 pl-2 @lg:pl-4">
          {block.absorbedThinking.map((entry) => (
            <ProcessThinkingRow
              key={entry.key}
              step={entry.step}
              running={false}
              nowMs={nowMs}
              containerVisible={containerVisible && open}
              stepAwaitingApproval={false}
            />
          ))}
          {block.items.map((item) => (
            <ToolRow
              key={item.key}
              step={item.step}
              call={item.call}
              nowMs={nowMs}
              stepVisible={containerVisible && open}
              workspaceRoot={workspaceRoot}
              platform={platform}
              terminalShellSyntax={terminalShellSyntax}
              approvals={[]}
              latestPendingApprovalKey={latestPendingApprovalKey}
              onResolveApproval={onResolveApproval}
            />
          ))}
        </ul>
      </Collapse>
    </li>
  );
}

type RailBlock = Exclude<ProcessBlock, { kind: "narrative" }>;

type ProcessSegment =
  | { kind: "narrative"; block: Extract<ProcessBlock, { kind: "narrative" }> }
  | { kind: "rail"; key: string; blocks: RailBlock[] };

function segmentBlocks(blocks: readonly ProcessBlock[]): ProcessSegment[] {
  const segments: ProcessSegment[] = [];
  let currentRail: RailBlock[] = [];

  function flushRail(): void {
    const first = currentRail[0];
    if (!first) return;
    segments.push({ kind: "rail", key: `rail:${first.key}`, blocks: currentRail });
    currentRail = [];
  }

  for (const block of blocks) {
    if (block.kind === "narrative") {
      flushRail();
      segments.push({ kind: "narrative", block });
    } else {
      currentRail.push(block);
    }
  }
  flushRail();
  return segments;
}

function ProcessSegmentList({
  blocks,
  nowMs,
  containerVisible,
  workspaceRoot,
  platform,
  terminalShellSyntax,
  approvalsByStepId,
  latestPendingApprovalKey,
  alertError,
  onResolveApproval,
}: {
  blocks: readonly ProcessBlock[];
  nowMs: number;
  containerVisible: boolean;
  workspaceRoot?: string | null | undefined;
  platform?: Platform | null | undefined;
  terminalShellSyntax?: TerminalShellSyntax | null | undefined;
  approvalsByStepId?: ReadonlyMap<string, readonly ApprovalCardItem[]> | undefined;
  latestPendingApprovalKey: string | null;
  alertError?: string | undefined;
  onResolveApproval: (item: ApprovalCardItem, decision: ApprovalDecision) => void;
}) {
  const segments = segmentBlocks(blocks);

  return (
    <>
      {segments.map((segment) => {
        if (segment.kind === "narrative") {
          return (
            <div key={segment.block.key} data-process-block="narrative" className="text-body text-fg">
              <MarkdownContent content={segment.block.text} />
            </div>
          );
        }
        return (
          <ul
            key={segment.key}
            aria-label="执行过程"
            className="ml-1.5 space-y-0.5 border-l border-hairline py-0.5 pl-2"
          >
            {segment.blocks.map((block) => {
              switch (block.kind) {
                case "thinking": {
                  const stepApprovals = approvalsByStepId?.get(block.step.id) ?? [];
                  const stepAwaitingApproval =
                    block.step.status === "running" &&
                    (block.step.pausedAtMs !== undefined || stepApprovals.some(isPendingApproval));
                  return (
                    <ProcessThinkingRow
                      key={block.key}
                      step={block.step}
                      running={block.running}
                      nowMs={nowMs}
                      containerVisible={containerVisible}
                      stepAwaitingApproval={stepAwaitingApproval}
                    />
                  );
                }
                case "exploration":
                  return (
                    <ExplorationClusterRow
                      key={block.key}
                      block={block}
                      nowMs={nowMs}
                      containerVisible={containerVisible}
                      workspaceRoot={workspaceRoot}
                      platform={platform}
                      terminalShellSyntax={terminalShellSyntax}
                      latestPendingApprovalKey={latestPendingApprovalKey}
                      onResolveApproval={onResolveApproval}
                    />
                  );
                case "action": {
                  const isTerminal = block.call.toolName === "exec";
                  const wasDenied = block.approvals.some((card) => card.status === "denied");
                  const wasAborted = block.approvals.some((card) => card.status === "aborted");
                  // 过程流中终端运行中自动展开实时输出；成功结束后离场即收起；真实执行报错保持展开；拒绝或中止审批不弹开重复/空详情。
                  const terminalAutoExpand =
                    isTerminal &&
                    !wasAborted &&
                    ((block.call.status === "running" && !wasDenied) ||
                      (block.call.status === "error" && !wasDenied) ||
                      (block.call.status === "completed" && block.isFrontier));
                  const statsText =
                    block.call.toolName === "edit"
                      ? formatEditDiffStats(block.call.arguments)
                      : null;
                  return (
                    <ToolRow
                      key={block.key}
                      step={block.step}
                      call={block.call}
                      nowMs={nowMs}
                      stepVisible={containerVisible}
                      workspaceRoot={workspaceRoot}
                      platform={platform}
                      terminalShellSyntax={terminalShellSyntax}
                      approvals={block.approvals}
                      latestPendingApprovalKey={latestPendingApprovalKey}
                      alertError={alertError}
                      onResolveApproval={onResolveApproval}
                      autoExpandOverride={terminalAutoExpand}
                      statsText={statsText}
                    />
                  );
                }
                case "trailing_approvals":
                  return (
                    <li key={block.key} data-process-block="approvals" className="px-2">
                      {block.approvals.map((card) => {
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
                    </li>
                  );
                case "abnormal":
                  return <AbnormalRow key={block.key} step={block.step} alertError={alertError} />;
                case "attempts":
                  return <StepAttemptsRow key={block.key} attempts={block.attempts} />;
              }
            })}
          </ul>
        );
      })}
    </>
  );
}

export interface ProcessStreamProps {
  steps: readonly TimelineStep[];
  isRunning: boolean;
  nowMs: number;
  outerOpen: boolean;
  closingStepId?: string | null | undefined;
  workspaceRoot?: string | null | undefined;
  platform?: Platform | null | undefined;
  terminalShellSyntax?: TerminalShellSyntax | null | undefined;
  approvalsByStepId?: ReadonlyMap<string, readonly ApprovalCardItem[]> | undefined;
  latestPendingApprovalKey: string | null;
  alertError?: string | undefined;
  onResolveApproval: (item: ApprovalCardItem, decision: ApprovalDecision) => void;
}

export function ProcessStream({
  steps,
  isRunning,
  nowMs,
  outerOpen,
  closingStepId = null,
  workspaceRoot,
  platform,
  terminalShellSyntax,
  approvalsByStepId,
  latestPendingApprovalKey,
  alertError,
  onResolveApproval,
}: ProcessStreamProps) {
  const [olderOpen, setOlderOpen] = useState(false);
  const olderId = useId();

  const blocks = buildProcessBlocks({
    steps,
    isRunning,
    closingStepId,
    approvalsByStepId,
  });

  if (blocks.length === 0) {
    // 运行首帧等待模型响应时顶部状态行已完整表达阶段，不画多余空导轨；终态切至过程视图无明细时回落模型步。
    if (isRunning) return null;
    const firstStep = steps[0];
    if (!firstStep) return null;
    return (
      <div data-process-stream className="mt-1">
        <ul aria-label="执行过程" className="ml-1.5 space-y-0.5 border-l border-hairline py-0.5 pl-2">
          <ModelRow step={firstStep} nowMs={nowMs} stepAwaitingApproval={false} />
        </ul>
      </div>
    );
  }

  const { folded, visible } = splitProcessBlocksForFolding(blocks);
  const foldedSummary = folded.length > 0 ? formatFoldedPrefixSummary(folded) : null;

  return (
    <div data-process-stream className="mt-1.5 space-y-2.5">
      {folded.length > 0 && foldedSummary && (
        <div data-process-older-prefix>
          <button
            type="button"
            aria-expanded={olderOpen}
            aria-controls={olderId}
            onClick={() => setOlderOpen((prev) => !prev)}
            className={cn(
              ROW_BUTTON_CLASS,
              "-mx-2 h-7 w-auto max-w-full text-ui text-fg-secondary hover:text-fg",
            )}
          >
            <ChevronRight
              size={14}
              strokeWidth={1.6}
              aria-hidden
              className={cn(
                "shrink-0 transition-transform duration-180 ease-apple",
                olderOpen && "rotate-90",
              )}
            />
            <span className="min-w-0 truncate tabular-nums">{foldedSummary}</span>
          </button>
          <Collapse open={olderOpen} id={olderId}>
            <div className="space-y-2.5 pt-1.5 pb-1">
              <ProcessSegmentList
                blocks={folded}
                nowMs={nowMs}
                containerVisible={outerOpen && olderOpen}
                workspaceRoot={workspaceRoot}
                platform={platform}
                terminalShellSyntax={terminalShellSyntax}
                approvalsByStepId={approvalsByStepId}
                latestPendingApprovalKey={latestPendingApprovalKey}
                alertError={alertError}
                onResolveApproval={onResolveApproval}
              />
            </div>
          </Collapse>
        </div>
      )}
      <ProcessSegmentList
        blocks={visible}
        nowMs={nowMs}
        containerVisible={outerOpen}
        workspaceRoot={workspaceRoot}
        platform={platform}
        terminalShellSyntax={terminalShellSyntax}
        approvalsByStepId={approvalsByStepId}
        latestPendingApprovalKey={latestPendingApprovalKey}
        alertError={alertError}
        onResolveApproval={onResolveApproval}
      />
    </div>
  );
}
