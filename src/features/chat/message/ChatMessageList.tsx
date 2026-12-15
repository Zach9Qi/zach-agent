import { Fragment, memo, useMemo, type ReactNode } from "react";

import { Button } from "@/lib/ui/button";
import type { CompactionTriggerKind, SessionCompactionDto } from "@/types/ipc-chat";
import type { ApprovalDecision, IpcError, Platform } from "@/types/ipc-common";
import type { TerminalShellSyntax } from "@/types/ipc-terminal";
import type { ApprovalCardItem, ChatMessage, TimelineStep } from "@/types/ui-chat";

import { ApprovalCard } from "../approval/ApprovalCard";
import { MessageAttachments } from "../attachments/AttachmentViews";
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
  isSettingsFixRequiredError,
  isVisibleFallbackApproval,
  resolveStreamingPhase,
  resolveTurnPresentation,
} from "../timeline/step-projection";
import { StepTimeline, type StepRetryControl } from "../timeline/StepTimeline";

import { UserMessageFooter } from "./UserMessageFooter";

const EMPTY_COMPACTIONS: readonly SessionCompactionDto[] = [];
const EMPTY_APPROVALS: readonly ApprovalCardItem[] = [];
const EMPTY_STEPS: readonly TimelineStep[] = [];
const EMPTY_STEP_APPROVALS: ReadonlyMap<string, readonly ApprovalCardItem[]> = new Map();
const EMPTY_STEP_APPROVAL_ASSIGNMENT = {
  byStepId: EMPTY_STEP_APPROVALS,
  fallbackApprovals: EMPTY_APPROVALS,
};

// 用户消息不解析 Markdown（spec T-031 Q1）：按双换行分段、单换行折行安全渲染，严禁拼接原始 HTML。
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
  const steps = message.steps ?? EMPTY_STEPS;
  if (message.status === "streaming") {
    if (streamCompactingTrigger !== null && !hasPendingApproval) {
      return formatStreamCompactingPhase(streamCompactingTrigger);
    }
    return resolveStreamingPhase(message, hasPendingApproval);
  }
  return formatStepStatusLabel(steps, message.status);
}

interface UserMessageRowProps {
  message: ChatMessage;
  rewindDisabledReason: string | null;
  rewindBusy: boolean;
  onRequestRewind: (message: ChatMessage) => void;
}

const UserMessageRow = memo(function UserMessageRow({
  message,
  rewindDisabledReason,
  rewindBusy,
  onRequestRewind,
}: UserMessageRowProps) {
  const hasAttachments = (message.attachments?.length ?? 0) > 0;
  const hasText = message.content.trim() !== "";
  return (
    <div data-message-role="user" className="group flex flex-col items-end">
      <div className="max-w-[88%] min-w-0 space-y-2.5 rounded-lg border border-accent-border bg-accent-tint px-4 py-2.5 text-body text-fg @lg:max-w-[78%]">
        {hasAttachments && message.attachments && (
          <MessageAttachments attachments={message.attachments} />
        )}
        {hasText && renderParagraphs(message.content)}
      </div>
      <UserMessageFooter
        message={message}
        rewindDisabledReason={rewindDisabledReason}
        rewindBusy={rewindBusy}
        onRewind={onRequestRewind}
      />
    </div>
  );
});

interface AssistantMessageRowProps {
  message: ChatMessage;
  turnApprovals: readonly ApprovalCardItem[];
  workspaceRoot: string | null;
  platform: Platform | null | undefined;
  terminalShellSyntax?: TerminalShellSyntax | null | undefined;
  turnLatestPendingKey: string | null;
  streamCompactingTrigger: CompactionTriggerKind | null;
  alertError: string | undefined;
  retryControl: StepRetryControl | undefined;
  onResolveApproval: (item: ApprovalCardItem, decision: ApprovalDecision) => void;
}

const AssistantMessageRow = memo(function AssistantMessageRow({
  message,
  turnApprovals,
  workspaceRoot,
  platform,
  terminalShellSyntax,
  turnLatestPendingKey,
  streamCompactingTrigger,
  alertError,
  retryControl,
  onResolveApproval,
}: AssistantMessageRowProps) {
  const steps = message.steps ?? EMPTY_STEPS;
  const { byStepId: stepApprovals, fallbackApprovals: turnFallbackApprovals } = useMemo(() => {
    if (turnApprovals.length === 0) {
      return EMPTY_STEP_APPROVAL_ASSIGNMENT;
    }
    const { byStepId, unmatched } = assignApprovalsToSteps(steps, turnApprovals);
    const fallbackApprovals = unmatched.filter(isVisibleFallbackApproval);
    return {
      byStepId,
      fallbackApprovals: fallbackApprovals.length > 0 ? fallbackApprovals : EMPTY_APPROVALS,
    };
  }, [steps, turnApprovals]);

  const hasTurnPendingApproval = turnApprovals.some(isPendingApproval);
  const { closingStepId, closingText } = resolveTurnPresentation(message);
  const assistantFormattedTime = isTerminalAssistantStatus(message.status)
    ? formatMessageTimestamp(message.createdAtMs)
    : null;
  const assistantIsoDateTime =
    assistantFormattedTime !== null ? formatMessageIsoDateTime(message.createdAtMs) : undefined;
  const streamingPhaseLabel =
    streamCompactingTrigger !== null && !hasTurnPendingApproval
      ? formatStreamCompactingPhase(streamCompactingTrigger)
      : resolveStreamingPhase(message, hasTurnPendingApproval);

  return (
    <article data-message-role="assistant" className="min-w-0 space-y-3 text-body text-fg">
      {steps.length > 0 && (
        <StepTimeline
          steps={steps}
          summary={summaryLabelForTurn(message, hasTurnPendingApproval, streamCompactingTrigger)}
          {...(message.usage !== undefined ? { summaryUsage: message.usage } : {})}
          hasPendingApproval={hasTurnPendingApproval}
          running={message.status === "streaming"}
          {...(message.status !== undefined ? { status: message.status } : {})}
          closingStepId={closingStepId}
          workspaceRoot={workspaceRoot}
          platform={platform}
          terminalShellSyntax={terminalShellSyntax}
          approvalsByStepId={stepApprovals}
          latestPendingApprovalKey={turnLatestPendingKey}
          alertError={alertError}
          retryControl={retryControl}
          onResolveApproval={onResolveApproval}
        />
      )}
      {turnFallbackApprovals.map((card) => {
        const key = approvalCardKey(card);
        return (
          <ApprovalCard
            key={key}
            item={card}
            workspaceRoot={workspaceRoot}
            autoFocus={key === turnLatestPendingKey}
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
      {message.status === "cancelled" && <p className="text-meta text-fg-secondary">已停止生成</p>}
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

export interface ChatCompactionListSlice {
  items: readonly SessionCompactionDto[];
  isManualCompacting: boolean;
  streamCompactingTrigger: CompactionTriggerKind | null;
}

export interface ChatMessageRewindSlice {
  busy: boolean;
  onRequest: (message: ChatMessage) => void;
}

export interface ChatMessageRunControlSlice {
  resumable?: boolean;
  onResumeSession?: () => void;
  onSkipRetryWait?: () => void;
  onStop?: () => void;
  onOpenSettings?: () => void;
}

function resolveResumeHintText(
  latestMessage: ChatMessage | undefined,
  error: IpcError | null,
): string {
  if (
    error?.category === "transient" ||
    error?.category === "rate_limited" ||
    error?.retryable === true
  ) {
    return "连接或限流导致中断，可切换模型后继续";
  }
  if (latestMessage?.role === "user") {
    return "上次回复未完成，可从当前检查点继续";
  }
  if (latestMessage?.status === "max_steps_exceeded") {
    return "可继续执行新一轮步数预算，或切换模型后接力";
  }
  if (latestMessage?.status === "cancelled") {
    return "可从当前检查点继续，或切换模型后接力";
  }
  return "可重试当前检查点，或切换模型后继续";
}

export interface ChatMessageListProps {
  isDesktop: boolean;
  isStreaming: boolean;
  sessionLoading: boolean;
  messages: readonly ChatMessage[];
  approvals: readonly ApprovalCardItem[];
  workspaceRoot: string | null;
  platform?: Platform | null | undefined;
  terminalShellSyntax?: TerminalShellSyntax | null | undefined;
  chatError: IpcError | null;
  timelineCarriesChatError: boolean;
  latestPendingKey: string | null;
  rewind: ChatMessageRewindSlice;
  compaction?: ChatCompactionListSlice;
  runControl?: ChatMessageRunControlSlice;
  onResolveApproval: (item: ApprovalCardItem, decision: ApprovalDecision) => void;
}

export const ChatMessageList = memo(function ChatMessageList({
  isDesktop,
  isStreaming,
  sessionLoading,
  messages,
  approvals,
  workspaceRoot,
  platform,
  terminalShellSyntax,
  chatError,
  timelineCarriesChatError,
  latestPendingKey,
  rewind,
  compaction,
  runControl,
  onResolveApproval,
}: ChatMessageListProps) {
  const compactionItems = compaction?.items ?? EMPTY_COMPACTIONS;
  const isManualCompacting = compaction?.isManualCompacting ?? false;
  const streamCompactingTrigger = compaction?.streamCompactingTrigger ?? null;
  const onSkipRetryWait = runControl?.onSkipRetryWait;
  const onStop = runControl?.onStop;
  const activeRetryControl = useMemo<StepRetryControl | undefined>(
    () =>
      onSkipRetryWait || onStop
        ? {
            ...(onSkipRetryWait ? { onSkipRetryWait } : {}),
            ...(onStop ? { onStop } : {}),
          }
        : undefined,
    [onSkipRetryWait, onStop],
  );

  const approvalsByRunId = useMemo(() => {
    const map = new Map<string, ApprovalCardItem[]>();
    for (const item of approvals) {
      const list = map.get(item.runId);
      if (list) {
        list.push(item);
      } else {
        map.set(item.runId, [item]);
      }
    }
    return map;
  }, [approvals]);

  const timelineItems = useMemo(
    () => interleaveMessagesAndCompactions(messages, compactionItems),
    [messages, compactionItems],
  );

  const orphanApprovals = useMemo(() => {
    if (approvals.length === 0) return EMPTY_APPROVALS;
    const assistantRunIds = new Set<string>();
    for (const message of messages) {
      if (message.role === "assistant" && message.runId) {
        assistantRunIds.add(message.runId);
      }
    }
    const unmatched = approvals.filter(
      (item) => !assistantRunIds.has(item.runId) && isVisibleFallbackApproval(item),
    );
    return unmatched.length > 0 ? unmatched : EMPTY_APPROVALS;
  }, [approvals, messages]);

  const latestMessageIndex = messages.length - 1;
  const latestMessage = messages.at(-1);
  const effectiveTurnError =
    chatError ?? (latestMessage?.role === "assistant" ? latestMessage.error : undefined) ?? null;
  const blockedBySettingsError = isSettingsFixRequiredError(effectiveTurnError);
  const isInterruptedAssistant =
    latestMessage?.role === "assistant" &&
    (latestMessage.status === "failed" ||
      latestMessage.status === "cancelled" ||
      latestMessage.status === "max_steps_exceeded");
  const isCrashedUserOnly = latestMessage?.role === "user" && Boolean(runControl?.resumable);
  const canShowResumeBar =
    !isStreaming &&
    !isManualCompacting &&
    !sessionLoading &&
    runControl?.onResumeSession !== undefined &&
    !blockedBySettingsError &&
    effectiveTurnError?.code !== "INVALID_WORKSPACE" &&
    (isInterruptedAssistant || isCrashedUserOnly || Boolean(runControl?.resumable));
  const showInlineSettingsFallback =
    !isStreaming &&
    !isManualCompacting &&
    !sessionLoading &&
    chatError === null &&
    blockedBySettingsError &&
    runControl?.onOpenSettings !== undefined;

  return (
    <div
      aria-label="对话记录"
      className="mx-auto flex w-full max-w-[1000px] min-w-0 flex-1 flex-col gap-7 px-4 pt-6 pb-8 @lg:px-6"
    >
      {timelineItems.map((entry) => {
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
            <UserMessageRow
              key={message.id}
              message={message}
              rewindDisabledReason={rewindDisabledReason}
              rewindBusy={rewind.busy}
              onRequestRewind={rewind.onRequest}
            />
          );
        }

        const turnApprovals = message.runId
          ? (approvalsByRunId.get(message.runId) ?? EMPTY_APPROVALS)
          : EMPTY_APPROVALS;
        const turnLatestPendingKey =
          latestPendingKey !== null &&
          turnApprovals.some((card) => approvalCardKey(card) === latestPendingKey)
            ? latestPendingKey
            : null;
        const isLatestTurn = messageIndex === latestMessageIndex;
        const activeStreamCompacting = isLatestTurn ? streamCompactingTrigger : null;
        const timelineAlertError =
          isLatestTurn && timelineCarriesChatError && chatError ? chatError.message : undefined;

        const retryControl =
          isLatestTurn && message.status === "streaming" ? activeRetryControl : undefined;

        return (
          <AssistantMessageRow
            key={message.id}
            message={message}
            turnApprovals={turnApprovals}
            workspaceRoot={workspaceRoot}
            platform={platform}
            terminalShellSyntax={terminalShellSyntax}
            turnLatestPendingKey={turnLatestPendingKey}
            streamCompactingTrigger={activeStreamCompacting}
            alertError={timelineAlertError}
            retryControl={retryControl}
            onResolveApproval={onResolveApproval}
          />
        );
      })}
      {canShowResumeBar && runControl?.onResumeSession && (
        <div
          data-resume-turn-bar
          className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2 rounded-sm border border-hairline bg-surface-subtle px-3 py-2 text-ui text-fg-secondary"
        >
          <span className="min-w-0 flex-1 text-meta text-fg-secondary">
            {resolveResumeHintText(latestMessage, effectiveTurnError)}
          </span>
          <Button
            variant="outline"
            size="sm"
            disabled={!isDesktop}
            className="ml-auto shrink-0"
            onClick={runControl.onResumeSession}
          >
            重试 / 继续
          </Button>
        </div>
      )}
      {showInlineSettingsFallback && runControl?.onOpenSettings && (
        <div
          data-settings-fix-bar
          role="alert"
          className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2 rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger"
        >
          <span className="min-w-0 flex-1 break-words text-meta text-danger">
            {effectiveTurnError?.message || "凭据或账户状态异常，请前往设置检查。"}
          </span>
          <Button
            variant="outline"
            size="sm"
            className="ml-auto shrink-0"
            onClick={runControl.onOpenSettings}
          >
            前往设置
          </Button>
        </div>
      )}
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
});
