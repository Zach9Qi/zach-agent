import { Fragment, type ReactNode } from "react";

import type { CompactionTriggerKind, SessionCompactionDto } from "@/types/ipc-chat";
import type { ApprovalDecision, IpcError } from "@/types/ipc-common";
import type { ApprovalCardItem, ChatMessage, TimelineTerminalLink } from "@/types/ui-chat";

import { ApprovalCard } from "../approval/ApprovalCard";
import {
  formatStreamCompactingPhase,
  interleaveMessagesAndCompactions,
} from "../compaction/compaction-helpers";
import { CompactionDivider } from "../compaction/CompactionDivider";
import { MarkdownContent } from "../MarkdownContent";
import {
  formatMessageIsoDateTime,
  formatMessageTimestamp,
  getRewindDisabledReason,
  isTerminalAssistantStatus,
} from "../metrics/message-time";
import { formatStepStatusLabel } from "../timeline/step-format";
import {
  approvalCardKey,
  assignApprovalsToSteps,
  isPendingApproval,
  isVisibleFallbackApproval,
  resolveStreamingPhase,
  resolveTurnPresentation,
} from "../timeline/step-projection";
import { StepTimeline } from "../timeline/StepTimeline";

import { UserMessageFooter } from "./UserMessageFooter";

// 用户消息不解析 Markdown（spec T-031 Q1）：按双换行分段、单换行折行安全渲染，严禁拼接原始 HTML。
// 用户常粘贴日志、路径和带 `*`、`#`、`_` 的片段，原样显示才与输入框里看到的一致。
function renderParagraphs(text: string): ReactNode {
  const paragraphs = text.split(/\n{2,}/);
  return paragraphs.map((paragraph, paragraphIndex) => {
    const lines = paragraph.split("\n");
    return (
      <p key={paragraphIndex} className="break-words">
        {lines.map((line, lineIndex) => (
          <Fragment key={lineIndex}>
            {lineIndex > 0 && <br />}
            {line}
          </Fragment>
        ))}
      </p>
    );
  });
}

// 运行态汇总条展示实时阶段（含流内压缩、审批暂停与等待首字），终态展示状态步数前缀，耗时与真实上下行 Token 由 StepTimeline 微分组承接。
function summaryLabelForTurn(
  message: ChatMessage,
  hasPendingApproval: boolean,
  streamCompactingTrigger: CompactionTriggerKind | null,
): string {
  const steps = message.steps ?? [];
  if (message.status === "streaming") {
    if (streamCompactingTrigger !== null && !hasPendingApproval) {
      return formatStreamCompactingPhase(streamCompactingTrigger);
    }
    return resolveStreamingPhase(message, hasPendingApproval);
  }
  return formatStepStatusLabel(steps, message.status);
}

export interface ChatCompactionListSlice {
  items: readonly SessionCompactionDto[];
  isManualCompacting: boolean;
  streamCompactingTrigger: CompactionTriggerKind | null;
}

export interface ChatMessageListProps {
  isDesktop: boolean;
  isStreaming: boolean;
  sessionLoading: boolean;
  messages: readonly ChatMessage[];
  approvals: readonly ApprovalCardItem[];
  workspaceRoot: string | null;
  chatError: IpcError | null;
  timelineCarriesChatError: boolean;
  latestPendingKey: string | null;
  rewindBusy: boolean;
  compaction?: ChatCompactionListSlice;
  onResolveApproval: (item: ApprovalCardItem, decision: ApprovalDecision) => void;
  onRequestRewind: (message: ChatMessage) => void;
  terminalLink?: TimelineTerminalLink | undefined;
}

export function ChatMessageList({
  isDesktop,
  isStreaming,
  sessionLoading,
  messages,
  approvals,
  workspaceRoot,
  chatError,
  timelineCarriesChatError,
  latestPendingKey,
  rewindBusy,
  compaction,
  onResolveApproval,
  onRequestRewind,
  terminalLink,
}: ChatMessageListProps) {
  const compactionItems = compaction?.items ?? [];
  const isManualCompacting = compaction?.isManualCompacting ?? false;
  const streamCompactingTrigger = compaction?.streamCompactingTrigger ?? null;

  const matchedApprovalKeys = new Set<string>();
  const approvalsByRunId = new Map<string, ApprovalCardItem[]>();
  for (const item of approvals) {
    const list = approvalsByRunId.get(item.runId);
    if (list) {
      list.push(item);
    } else {
      approvalsByRunId.set(item.runId, [item]);
    }
  }

  const timelineItems = interleaveMessagesAndCompactions(messages, compactionItems);

  const renderedItems = timelineItems.map((entry) => {
    if (entry.kind === "compaction") {
      return (
        <CompactionDivider key={`cmp:${entry.compaction.id}`} compaction={entry.compaction} />
      );
    }

    const { message, messageIndex } = entry;
    if (message.role === "user") {
      const rewindDisabledReason = getRewindDisabledReason(message, {
        isDesktop,
        isStreaming,
        isCompacting: isManualCompacting,
        sessionLoading,
      });
      return (
        <div key={message.id} data-message-role="user" className="group flex flex-col items-end">
          <div className="max-w-[88%] min-w-0 space-y-3 rounded-lg border border-accent-border bg-accent-tint px-4 py-2.5 text-body text-fg @lg:max-w-[78%]">
            {renderParagraphs(message.content)}
          </div>
          <UserMessageFooter
            message={message}
            rewindDisabledReason={rewindDisabledReason}
            rewindBusy={rewindBusy}
            onRewind={onRequestRewind}
          />
        </div>
      );
    }

    const turnApprovals = message.runId ? (approvalsByRunId.get(message.runId) ?? []) : [];
    for (const card of turnApprovals) {
      matchedApprovalKeys.add(approvalCardKey(card));
    }
    const steps = message.steps ?? [];
    const { byStepId: stepApprovals, unmatched: rawTurnFallbackApprovals } = assignApprovalsToSteps(
      steps,
      turnApprovals,
    );
    const turnFallbackApprovals = rawTurnFallbackApprovals.filter(isVisibleFallbackApproval);
    const hasTurnPendingApproval = turnApprovals.some(isPendingApproval);
    const { closingStepId, closingText } = resolveTurnPresentation(message);

    const isLatestTurn = messageIndex === messages.length - 1;
    const activeStreamCompacting = isLatestTurn ? streamCompactingTrigger : null;
    const timelineAlertError =
      isLatestTurn && timelineCarriesChatError && chatError ? chatError.message : undefined;
    const assistantFormattedTime = isTerminalAssistantStatus(message.status)
      ? formatMessageTimestamp(message.createdAtMs)
      : null;
    const assistantIsoDateTime =
      assistantFormattedTime !== null ? formatMessageIsoDateTime(message.createdAtMs) : undefined;
    const streamingPhaseLabel =
      activeStreamCompacting !== null && !hasTurnPendingApproval
        ? formatStreamCompactingPhase(activeStreamCompacting)
        : resolveStreamingPhase(message, hasTurnPendingApproval);

    return (
      <article
        key={message.id}
        data-message-role="assistant"
        className="min-w-0 space-y-3 text-body text-fg"
      >
        {steps.length > 0 && (
          <StepTimeline
            steps={steps}
            summary={summaryLabelForTurn(message, hasTurnPendingApproval, activeStreamCompacting)}
            {...(message.usage !== undefined ? { summaryUsage: message.usage } : {})}
            hasPendingApproval={hasTurnPendingApproval}
            running={message.status === "streaming"}
            {...(message.status !== undefined ? { status: message.status } : {})}
            closingStepId={closingStepId}
            workspaceRoot={workspaceRoot}
            approvalsByStepId={stepApprovals}
            latestPendingApprovalKey={latestPendingKey}
            alertError={timelineAlertError}
            onResolveApproval={onResolveApproval}
            terminalLink={terminalLink}
          />
        )}
        {turnFallbackApprovals.map((card) => {
          const key = approvalCardKey(card);
          return (
            <ApprovalCard
              key={key}
              item={card}
              workspaceRoot={workspaceRoot}
              autoFocus={key === latestPendingKey}
              onResolve={onResolveApproval}
            />
          );
        })}
        {closingText !== null && <MarkdownContent content={closingText} />}
        {message.status === "streaming" &&
          steps.length === 0 &&
          turnFallbackApprovals.length === 0 && (
            <p role="status" className="flex items-center gap-2 text-ui text-fg-secondary">
              <span
                className="size-1.5 rounded-full bg-accent dot-accent-halo animate-breathe"
                aria-hidden
              />
              <span>{streamingPhaseLabel}</span>
            </p>
          )}
        {message.status === "cancelled" && (
          <p className="text-meta text-fg-secondary">已停止生成</p>
        )}
        {message.status === "max_steps_exceeded" && (
          <p className="text-meta text-fg-secondary">已达到单轮最大步数上限</p>
        )}
        {message.status === "failed" &&
          steps.length === 0 &&
          closingText === null &&
          message.content.length === 0 && (
            <p className="text-meta text-fg-secondary">本次回复未完成</p>
          )}
        {assistantFormattedTime !== null && (
          <div className="flex items-center justify-start">
            <time
              dateTime={assistantIsoDateTime}
              className="select-none text-meta text-fg-secondary tabular-nums"
            >
              {assistantFormattedTime}
            </time>
          </div>
        )}
      </article>
    );
  });

  const orphanApprovals = approvals.filter(
    (item) => !matchedApprovalKeys.has(approvalCardKey(item)) && isVisibleFallbackApproval(item),
  );

  return (
    <div
      aria-label="对话记录"
      className="mx-auto flex w-full max-w-[1000px] min-w-0 flex-1 flex-col gap-7 px-4 pt-6 pb-8 @lg:px-6"
    >
      {renderedItems}
      {isManualCompacting && (
        <p
          data-manual-compacting
          role="status"
          className="flex items-center gap-2 text-ui text-fg-secondary"
        >
          <span
            className="size-1.5 rounded-full bg-accent dot-accent-halo animate-breathe"
            aria-hidden
          />
          <span>正在压缩上下文…</span>
        </p>
      )}
      {orphanApprovals.map((card) => {
        const key = approvalCardKey(card);
        return (
          <ApprovalCard
            key={key}
            item={card}
            workspaceRoot={workspaceRoot}
            autoFocus={key === latestPendingKey}
            onResolve={onResolveApproval}
          />
        );
      })}
    </div>
  );
}
