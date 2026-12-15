import { useCallback, useEffect, useRef, useState, type RefObject } from "react";

import {
  cancelRun,
  normalizeIpcError,
  resumeSession,
  sendMessage,
  skipRetryWait,
} from "@/services/chat";
import type { ChatStreamEnvelope, StartRunAck } from "@/types/ipc-chat";
import type { ApprovalMode, IpcError } from "@/types/ipc-common";
import type { ChatMessage, TimelineStep } from "@/types/ui-chat";
import type { WorkbenchView } from "@/types/ui-navigation";

import {
  resolveComposerSubmission,
  type ComposerDraft,
} from "../composer/slash-commands";
import { createFrameBatcher } from "../timeline/frame-batcher";
import { isSettingsFixRequiredError } from "../timeline/step-projection";
import {
  applyStepEvent,
  closeRunningSteps,
  joinStepTexts,
  stripLiveOutput,
} from "../timeline/step-reducer";
import type { StreamRunnerCoordPort } from "./chat-coordinator";
import type {
  SessionRunState,
  StreamSessionSink,
  ToolOutputDeltaEnvelope,
} from "./session-helpers";

type ApprovalRequestedEnvelope = Extract<ChatStreamEnvelope, { type: "approval_requested" }>;
type ApprovalResolvedEnvelope = Extract<ChatStreamEnvelope, { type: "approval_resolved" }>;

export interface StreamRunnerApprovalActions {
  recordApprovalRequested: (envelope: ApprovalRequestedEnvelope) => void;
  recordApprovalResolved: (envelope: ApprovalResolvedEnvelope) => void;
  abortRunApprovals: (sessionId: string, runId: string) => void;
}

export interface UseChatStreamRunnerOptions {
  isDesktop: boolean;
  view: WorkbenchView;
  coord: StreamRunnerCoordPort;
  activeSessionId: string | null;
  newSessionViewId: number;
  readDraft: (sessionId: string | null) => ComposerDraft | string;
  countUserMessages: (sessionId: string) => number;
  getResumeContext?: (sessionId: string) => {
    resumable: boolean;
    error: IpcError | null;
    messages: readonly ChatMessage[];
  };
  activeModel: string | null | undefined;
  isWorkspaceSaving: () => boolean;
  getPendingNewWorkspace: () => string | null;
  resetPendingWorkspace: () => void;
  isApprovalModeSaving?: () => boolean;
  getPendingNewApprovalMode?: () => ApprovalMode | null;
  resetPendingApprovalMode?: () => void;
  isPresetSaving?: () => boolean;
  hasExplicitNewPreset?: () => boolean;
  getPendingNewPresetId?: () => string | null;
  resetPendingPreset?: () => void;
  pinChatToBottom: () => void;
  onRunStarted?: () => void;
  sessionSink: StreamSessionSink;
  approvalsActions: StreamRunnerApprovalActions;
}

interface StreamEventContext {
  mountedRef: RefObject<boolean>;
  coord: StreamRunnerCoordPort;
  runState: SessionRunState;
  assistantMessageId: string;
  sessionSink: StreamSessionSink;
  approvalsActions: StreamRunnerApprovalActions;
}

function processStreamEnvelope(envelope: ChatStreamEnvelope, ctx: StreamEventContext) {
  if (!ctx.mountedRef.current) return;
  if (!ctx.coord.matchActiveRun(envelope.sessionId, envelope.runId)) return;
  // 按 per-run 单调 seq 丢弃重复或倒退的乱序流事件，避免正文/思考/工具增量重复拼接（ADR-0010 / T-116）。
  if (ctx.runState.lastEventSeq !== null && envelope.seq <= ctx.runState.lastEventSeq) {
    return;
  }
  ctx.runState.lastEventSeq = envelope.seq;

  // 高频 tool_output_delta 按帧合并提交；其他事件先同步刷新已排队增量，保证严格事件序（ADR-0015 第 6 节）。
  if (envelope.type === "tool_output_delta") {
    ctx.runState.deltaBatcher.push(envelope);
    return;
  }
  ctx.runState.deltaBatcher.flush();

  // 步骤相关事件先归并进 runState.steps，再随各分支一并写入转录，避免多次 setState 互相覆盖。
  ctx.runState.steps = applyStepEvent(ctx.runState.steps, envelope.runId, envelope);
  const { sessionSink } = ctx;
  const syncSteps = () => {
    const steps = ctx.runState.steps;
    sessionSink.updateAssistantMessage(envelope.sessionId, ctx.assistantMessageId, (item) => ({
      ...item,
      steps,
    }));
  };

  switch (envelope.type) {
    case "user_message_committed": {
      const previousId = ctx.runState.userMessage.id;
      ctx.runState.userMessage = {
        ...ctx.runState.userMessage,
        id: envelope.messageId,
        createdAtMs: envelope.createdAtMs,
      };
      sessionSink.commitUserMessage(envelope.sessionId, previousId, {
        messageId: envelope.messageId,
        createdAtMs: envelope.createdAtMs,
      });
      break;
    }
    case "thinking_delta": {
      const steps = ctx.runState.steps;
      sessionSink.updateAssistantMessage(envelope.sessionId, ctx.assistantMessageId, (item) => ({
        ...item,
        steps,
        isThinking: true,
      }));
      break;
    }
    case "text_delta": {
      const steps = ctx.runState.steps;
      const nextContent = joinStepTexts(steps);
      ctx.runState.streamedText = nextContent;
      sessionSink.updateAssistantMessage(envelope.sessionId, ctx.assistantMessageId, (item) => ({
        ...item,
        steps,
        content: nextContent,
        isThinking: false,
      }));
      break;
    }
    case "approval_requested":
      ctx.approvalsActions.recordApprovalRequested(envelope);
      if (ctx.runState.steps.length > 0) {
        syncSteps();
      }
      break;
    case "approval_resolved":
      ctx.approvalsActions.recordApprovalResolved(envelope);
      if (ctx.runState.steps.length > 0) {
        syncSteps();
      }
      break;
    case "run_finished": {
      ctx.approvalsActions.abortRunApprovals(envelope.sessionId, envelope.runId);
      const terminalError =
        envelope.outcome === "failed"
          ? (envelope.error ?? {
              code: "INTERNAL_ERROR" as const,
              message: "生成失败，请重试",
              retryable: false,
            })
          : undefined;
      // 取消/报错路径内核不补发 step_finished，这里统一闭合仍在 running 的步与工具。
      const closedSteps = closeRunningSteps(
        ctx.runState.steps,
        envelope.outcome,
        terminalError?.message,
      );
      ctx.runState.steps = closedSteps;

      const terminalSnapshot =
        envelope.outcome === "completed"
          ? null
          : {
              outcome: envelope.outcome,
              assistantMessageId: ctx.assistantMessageId,
              userMessage: ctx.runState.userMessage,
              expectedUserCount: ctx.runState.expectedUserCount,
              content: ctx.runState.streamedText,
              runId: envelope.runId,
              finishedAtMs: envelope.finishedAtMs,
              ...(terminalError ? { error: terminalError } : {}),
              // 切回会话后应显示历史投影（不含实时文本），回退快照剥离 liveOutput。
              steps: stripLiveOutput(closedSteps),
            };

      sessionSink.updateAssistantMessage(
        envelope.sessionId,
        ctx.assistantMessageId,
        (item) => ({
          ...item,
          createdAtMs: envelope.finishedAtMs,
          status: envelope.outcome,
          isThinking: false,
          usage: envelope.usage,
          steps: closedSteps,
          ...(terminalError ? { error: terminalError } : {}),
        }),
        terminalError,
      );

      ctx.coord.completeRun(envelope.sessionId, ctx.runState, terminalSnapshot);
      sessionSink.setStreamCompacting(envelope.sessionId, null);
      sessionSink.markSessionIdle(envelope.sessionId, envelope.outcome !== "completed");
      sessionSink.refreshSessionsList();
      sessionSink.refreshSessionContextStatus(envelope.sessionId);
      break;
    }
    case "step_retry_scheduled": {
      const steps = ctx.runState.steps;
      if (envelope.resetDraft) {
        const nextContent = joinStepTexts(steps);
        ctx.runState.streamedText = nextContent;
        sessionSink.updateAssistantMessage(envelope.sessionId, ctx.assistantMessageId, (item) => ({
          ...item,
          steps,
          content: nextContent,
          isThinking: false,
        }));
      } else {
        syncSteps();
      }
      break;
    }
    case "step_attempt_failed":
    case "step_retry_resolved":
    case "step_started":
    case "redacted_thinking":
    case "model_progress":
    case "model_finished":
    case "tool_call_started":
    case "tool_call_finished":
    case "step_finished":
      syncSteps();
      break;
    case "context_status_updated":
      sessionSink.updateContextStatus(envelope.sessionId, envelope.status);
      break;
    case "context_compaction_started":
      sessionSink.setStreamCompacting(envelope.sessionId, envelope.triggerKind);
      break;
    case "context_compacted":
      sessionSink.recordStreamCompacted(envelope.sessionId, envelope.compaction);
      break;
    case "context_compaction_failed":
      sessionSink.recordStreamCompactionFailed(
        envelope.sessionId,
        envelope.triggerKind,
        envelope.error,
      );
      break;
    case "run_started":
      break;
    default: {
      const _exhaustive: never = envelope;
      return _exhaustive;
    }
  }
}

interface RunAckContext {
  mountedRef: RefObject<boolean>;
  coord: StreamRunnerCoordPort;
  runState: SessionRunState;
  sessionIdForRequest: string | null;
  capturedNewViewId: number;
  startViewSeq: number;
  content: string;
  userMessageId: string;
  assistantMessageId: string;
  activeModel: string | null | undefined;
  isResume?: boolean;
  resetPendingWorkspace: () => void;
  resetPendingApprovalMode?: () => void;
  resetPendingPreset?: () => void;
  onRunStarted?: () => void;
  sessionSink: StreamSessionSink;
}

function applyRunAck(ack: StartRunAck, ctx: RunAckContext) {
  if (!ctx.mountedRef.current) return;
  const { shouldFocusNewSession, shouldCancelImmediately } = ctx.coord.promoteRunOnAck({
    ackSessionId: ack.sessionId,
    runId: ack.runId,
    run: ctx.runState,
    sessionIdForRequest: ctx.sessionIdForRequest,
    capturedNewViewId: ctx.capturedNewViewId,
    startViewSeq: ctx.startViewSeq,
  });

  if (shouldFocusNewSession) {
    ctx.resetPendingWorkspace();
    ctx.resetPendingApprovalMode?.();
    ctx.resetPendingPreset?.();
  }

  if (ack.attachments?.length) {
    ctx.runState.userMessage = { ...ctx.runState.userMessage, attachments: ack.attachments };
  }

  ctx.sessionSink.applyRunAccepted({
    ackSessionId: ack.sessionId,
    runId: ack.runId,
    approvalMode: ack.approvalMode,
    ...(ack.presetId !== undefined ? { presetId: ack.presetId } : {}),
    ...(ack.workspaceRoot !== undefined ? { workspaceRoot: ack.workspaceRoot } : {}),
    ...(ack.attachments?.length ? { attachments: ack.attachments } : {}),
    sessionIdForRequest: ctx.sessionIdForRequest,
    shouldFocusNewSession,
    content: ctx.content,
    userMessageId: ctx.userMessageId,
    assistantMessageId: ctx.assistantMessageId,
    ...(ctx.activeModel !== undefined ? { activeModel: ctx.activeModel } : {}),
    ...(ctx.isResume ? { isResume: true } : {}),
  });

  if (shouldCancelImmediately) {
    cancelRun({ sessionId: ack.sessionId, runId: ack.runId }).catch((error: unknown) => {
      ctx.sessionSink.reportSessionError(ack.sessionId, normalizeIpcError(error));
    });
  }

  ctx.onRunStarted?.();
}

export function useChatStreamRunner({
  isDesktop,
  view,
  coord,
  activeSessionId,
  newSessionViewId,
  readDraft,
  countUserMessages,
  getResumeContext,
  activeModel,
  isWorkspaceSaving,
  getPendingNewWorkspace,
  resetPendingWorkspace,
  isApprovalModeSaving,
  getPendingNewApprovalMode,
  resetPendingApprovalMode,
  isPresetSaving,
  hasExplicitNewPreset,
  getPendingNewPresetId,
  resetPendingPreset,
  pinChatToBottom,
  onRunStarted,
  sessionSink,
  approvalsActions,
}: UseChatStreamRunnerOptions) {
  const [activeRunSessionIds, setActiveRunSessionIds] = useState<ReadonlySet<string>>(
    () => new Set(),
  );
  const [pendingNewViewIds, setPendingNewViewIds] = useState<ReadonlySet<number>>(
    () => new Set(),
  );
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    const unsubscribe = coord.subscribeRunSets(({ activeSessionIds, pendingNewViewIds: next }) => {
      if (!mountedRef.current) return;
      setActiveRunSessionIds(activeSessionIds);
      setPendingNewViewIds(next);
    });
    return () => {
      mountedRef.current = false;
      unsubscribe();
      coord.abortAllRuns();
    };
  }, [coord]);

  const handleStop = useCallback(() => {
    const target = coord.getStopTarget();
    if (!target) return;
    if (target.kind === "pending") {
      target.run.cancelRequestedBeforeAck = true;
      return;
    }
    // send_message 尚未返回 ack（runId 为空）时先登记延迟取消，待 onAck 拿到真实 runId 后按精确 ID 取消。
    if (!target.run.runId) {
      target.run.cancelRequestedBeforeAck = true;
      return;
    }
    cancelRun({ sessionId: target.sessionId, runId: target.run.runId }).catch((error: unknown) => {
      sessionSink.reportSessionError(target.sessionId, normalizeIpcError(error));
    });
  }, [coord, sessionSink]);

  const handleSkipRetryWait = useCallback(() => {
    if (!isDesktop) return;
    const target = coord.getStopTarget();
    if (!target || target.kind !== "active" || !target.run.runId) return;
    skipRetryWait({ sessionId: target.sessionId, runId: target.run.runId }).catch(
      (error: unknown) => {
        sessionSink.reportSessionError(target.sessionId, normalizeIpcError(error));
      },
    );
  }, [coord, isDesktop, sessionSink]);

  const currentIsStreaming =
    activeSessionId === null
      ? pendingNewViewIds.has(newSessionViewId)
      : activeRunSessionIds.has(activeSessionId);

  useEffect(() => {
    if (!currentIsStreaming || view !== "chat") return;
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      if (event.key === "Escape") {
        event.preventDefault();
        handleStop();
      }
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => {
      window.removeEventListener("keydown", handleKeyDown);
    };
  }, [currentIsStreaming, view, handleStop]);

  function launchStreamRun(params: {
    sessionIdForRequest: string | null;
    capturedNewViewId: number;
    startViewSeq: number;
    content: string;
    userMessage: ChatMessage;
    assistantMessageId: string;
    expectedUserCount: number;
    initialSteps?: TimelineStep[];
    isResume?: boolean;
    startRequest: (streamOptions: {
      signal: AbortSignal;
      onAck: (ack: StartRunAck) => void;
      onEvent: (envelope: ChatStreamEnvelope) => void;
    }) => Promise<StartRunAck>;
  }) {
    const {
      sessionIdForRequest, capturedNewViewId, startViewSeq, content,
      userMessage, assistantMessageId, expectedUserCount,
      initialSteps = [], isResume = false, startRequest,
    } = params;

    // 用户此前即便在翻看历史，发送/续跑后也回到底部并恢复跟随。
    pinChatToBottom();
    // 令任何在途 get_session_detail 失效，防止旧快照覆盖新轮次。
    sessionSink.clearLoadingState();

    const controller = new AbortController();
    const deltaBatcher = createFrameBatcher<ToolOutputDeltaEnvelope>((batch) => {
      if (!mountedRef.current || batch.length === 0) return;
      let steps = runState.steps;
      let targetSessionId: string | null = null;
      for (const item of batch) {
        if (!coord.matchActiveRun(item.sessionId, item.runId, runState)) continue;
        steps = applyStepEvent(steps, item.runId, item);
        targetSessionId = item.sessionId;
      }
      if (targetSessionId === null) return;
      runState.steps = steps;
      sessionSink.updateAssistantMessage(targetSessionId, assistantMessageId, (item) => ({
        ...item,
        steps,
      }));
    });

    const runState: SessionRunState = {
      runId: null,
      lastEventSeq: null,
      assistantMessageId,
      userMessage,
      expectedUserCount,
      streamedText: joinStepTexts(initialSteps),
      steps: initialSteps,
      deltaBatcher,
      controller,
      cancelRequestedBeforeAck: false,
    };

    if (sessionIdForRequest === null) {
      coord.registerPendingNewRun(capturedNewViewId, runState);
    } else {
      coord.registerActiveRun(sessionIdForRequest, runState);
    }
    sessionSink.clearPendingSessionError(sessionIdForRequest);

    const eventCtx: StreamEventContext = {
      mountedRef, coord, runState, assistantMessageId, sessionSink, approvalsActions,
    };

    const ackCtx: RunAckContext = {
      mountedRef, coord, runState, sessionIdForRequest, capturedNewViewId, startViewSeq,
      content, userMessageId: userMessage.id, assistantMessageId, activeModel,
      ...(isResume ? { isResume: true } : {}),
      resetPendingWorkspace,
      ...(resetPendingApprovalMode ? { resetPendingApprovalMode } : {}),
      ...(resetPendingPreset ? { resetPendingPreset } : {}),
      ...(onRunStarted ? { onRunStarted } : {}),
      sessionSink,
    };

    void startRequest({
      signal: controller.signal,
      onAck: (ack) => applyRunAck(ack, ackCtx),
      onEvent: (envelope) => processStreamEnvelope(envelope, eventCtx),
    }).catch((error: unknown) => {
      deltaBatcher.cancel();
      if (!mountedRef.current) return;
      const normalized = normalizeIpcError(error);
      if (sessionIdForRequest === null) {
        const { isStillOnOriginView } = coord.failPendingNewRun(capturedNewViewId, runState);
        sessionSink.reportNewSessionStartError(normalized, isStillOnOriginView);
      } else {
        coord.failActiveRun(sessionIdForRequest, runState);
        sessionSink.reportSessionError(sessionIdForRequest, normalized);
        if (isResume && normalized.code === "CONFLICT") {
          sessionSink.markSessionIdle(sessionIdForRequest, false);
          sessionSink.refreshSessionContextStatus(sessionIdForRequest);
        }
      }
    });
  }

  function handleSend(draftOverride?: ComposerDraft) {
    if (!isDesktop || isWorkspaceSaving() || isApprovalModeSaving?.() || isPresetSaving?.()) return;
    const target = coord.getSendTarget();
    const rawDraft = draftOverride ?? readDraft(target.sessionIdForRequest);
    const draft: ComposerDraft =
      typeof rawDraft === "string" ? { commandId: null, text: rawDraft } : rawDraft;
    const submission = resolveComposerSubmission(draft);
    if (submission.kind !== "message") return;
    const content = submission.content;
    const explicitSkills = submission.explicitSkills;
    const pendingAttachments = draft.attachments ?? [];
    if (content === "" && pendingAttachments.length === 0) return;

    const plan = coord.beginRunAttempt(target);
    if (!plan) return;

    const { sessionIdForRequest, capturedNewViewId, startViewSeq, userMessageId, assistantMessageId } =
      plan;
    const workspaceForNewSession = sessionIdForRequest === null ? getPendingNewWorkspace() : null;
    const approvalModeForNewSession =
      sessionIdForRequest === null ? (getPendingNewApprovalMode?.() ?? null) : null;
    const presetIdForNewSession =
      sessionIdForRequest === null ? (getPendingNewPresetId?.() ?? null) : null;
    const hasExplicitPresetForNewSession =
      sessionIdForRequest === null ? (hasExplicitNewPreset?.() ?? false) : false;
    const existingUserCount =
      sessionIdForRequest === null ? 0 : countUserMessages(sessionIdForRequest);

    launchStreamRun({
      sessionIdForRequest,
      capturedNewViewId,
      startViewSeq,
      content,
      userMessage: { id: userMessageId, role: "user", content },
      assistantMessageId,
      expectedUserCount: existingUserCount + 1,
      startRequest: (streamOptions) =>
        sendMessage(
          {
            sessionId: sessionIdForRequest,
            content,
            ...(sessionIdForRequest === null && workspaceForNewSession !== null
              ? { workspaceRoot: workspaceForNewSession }
              : {}),
            ...(sessionIdForRequest === null && approvalModeForNewSession !== null
              ? { approvalMode: approvalModeForNewSession }
              : {}),
            ...(sessionIdForRequest === null &&
            (presetIdForNewSession !== null || hasExplicitPresetForNewSession)
              ? { presetId: presetIdForNewSession }
              : {}),
            ...(pendingAttachments.length > 0
              ? {
                  attachments: pendingAttachments.map((item) =>
                    item.source === "blob_ref"
                      ? { kind: "blob_ref" as const, sha256: item.sha256 }
                      : { kind: "inline" as const, mediaType: item.mediaType, base64Data: item.base64Data },
                  ),
                }
              : {}),
            ...(explicitSkills && explicitSkills.length > 0
              ? { explicitSkills: [...explicitSkills] }
              : {}),
          },
          streamOptions,
        ),
    });
  }

  function handleResume() {
    if (!isDesktop || isWorkspaceSaving() || isApprovalModeSaving?.() || isPresetSaving?.()) return;
    const target = coord.getSendTarget();
    const sessionId = target.sessionIdForRequest;
    if (sessionId === null) return;

    const resumeCtx = getResumeContext?.(sessionId);
    if (resumeCtx && (isSettingsFixRequiredError(resumeCtx.error) || !resumeCtx.resumable)) {
      return;
    }
    const history = resumeCtx?.messages ?? [];
    const lastMsg = history.at(-1);
    const reuseAssistant =
      lastMsg?.role === "assistant" &&
      (lastMsg.status === "failed" || lastMsg.status === "cancelled" || lastMsg.status === "max_steps_exceeded");

    const plan = coord.beginRunAttempt(target);
    if (!plan) return;

    const assistantMessageId = reuseAssistant ? lastMsg.id : plan.assistantMessageId;
    const initialSteps = reuseAssistant && lastMsg.steps ? [...lastMsg.steps] : [];
    const lastUser = history.findLast((item) => item.role === "user");

    launchStreamRun({
      sessionIdForRequest: sessionId,
      capturedNewViewId: plan.capturedNewViewId,
      startViewSeq: plan.startViewSeq,
      content: "",
      userMessage: lastUser ?? { id: plan.userMessageId, role: "user", content: "" },
      assistantMessageId,
      expectedUserCount: countUserMessages(sessionId),
      initialSteps,
      isResume: true,
      startRequest: (streamOptions) => resumeSession({ sessionId }, streamOptions),
    });
  }

  return {
    activeRunSessionIds,
    currentIsStreaming,
    handleSend,
    handleResume,
    handleStop,
    handleSkipRetryWait,
  };
}
