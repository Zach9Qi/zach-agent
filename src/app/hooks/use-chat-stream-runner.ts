import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type Dispatch,
  type RefObject,
  type SetStateAction,
} from "react";

import { createFrameBatcher } from "@/features/chat/frame-batcher";
import {
  applyStepEvent,
  closeRunningSteps,
  joinStepTexts,
  stripLiveOutput,
} from "@/features/chat/step-reducer";
import { cancelRun, normalizeIpcError, sendMessage } from "@/services/chat";
import type { ChatStreamEnvelope, SessionSummaryDto, StartRunAck } from "@/types/ipc-chat";
import type { IpcError } from "@/types/ipc-common";
import type { ChatMessage } from "@/types/ui-chat";
import type { WorkbenchView } from "@/types/ui-navigation";

import {
  commitUserMessageInTranscript,
  deriveTitleFromContent,
  NEW_SESSION_DRAFT_KEY,
  sortSessionsByRecency,
  type RunRegistry,
  type SessionCoord,
  type SessionRunState,
  type SessionTranscriptState,
  type ToolOutputDeltaEnvelope,
} from "./session-helpers";

type ApprovalRequestedEnvelope = Extract<ChatStreamEnvelope, { type: "approval_requested" }>;
type ApprovalResolvedEnvelope = Extract<ChatStreamEnvelope, { type: "approval_resolved" }>;

export interface StreamRunnerSessionActions {
  setSessions: Dispatch<SetStateAction<SessionSummaryDto[]>>;
  setTranscripts: Dispatch<SetStateAction<Record<string, SessionTranscriptState>>>;
  setDrafts: Dispatch<SetStateAction<Record<string, string>>>;
  setSidebarError: Dispatch<SetStateAction<IpcError | null>>;
  setNewSessionError: Dispatch<SetStateAction<IpcError | null>>;
  setLoadingSessionId: Dispatch<SetStateAction<string | null>>;
  setSessionError: (sessionId: string, error: IpcError | null) => void;
  refreshSessionsList: () => void;
  focusAckSession: (sessionId: string) => void;
}

export interface StreamRunnerApprovalActions {
  recordApprovalRequested: (envelope: ApprovalRequestedEnvelope) => void;
  recordApprovalResolved: (envelope: ApprovalResolvedEnvelope) => void;
  abortRunApprovals: (sessionId: string, runId: string) => void;
}

export interface UseChatStreamRunnerOptions {
  isDesktop: boolean;
  view: WorkbenchView;
  coordRef: RefObject<SessionCoord>;
  runsRef: RefObject<RunRegistry>;
  activeSessionId: string | null;
  newSessionViewId: number;
  drafts: Readonly<Record<string, string>>;
  transcripts: Readonly<Record<string, SessionTranscriptState>>;
  activeModel: string | null | undefined;
  isWorkspaceSaving: () => boolean;
  getPendingNewWorkspace: () => string | null;
  resetPendingWorkspace: () => void;
  pinChatToBottom: () => void;
  onRunStarted?: () => void;
  sessionsActions: StreamRunnerSessionActions;
  approvalsActions: StreamRunnerApprovalActions;
}

function updateAssistantMessage(
  setTranscripts: Dispatch<SetStateAction<Record<string, SessionTranscriptState>>>,
  sessionId: string,
  assistantMessageId: string,
  updater: (item: ChatMessage) => ChatMessage,
  overrideError?: IpcError,
) {
  setTranscripts((prev) => {
    const current = prev[sessionId];
    if (!current) return prev;
    return {
      ...prev,
      [sessionId]: {
        ...current,
        ...(overrideError !== undefined ? { error: overrideError } : {}),
        messages: current.messages.map((item) =>
          item.id === assistantMessageId ? updater(item) : item,
        ),
      },
    };
  });
}

interface StreamEventContext {
  mountedRef: RefObject<boolean>;
  runs: RunRegistry;
  runState: SessionRunState;
  assistantMessageId: string;
  sessionsActions: StreamRunnerSessionActions;
  approvalsActions: StreamRunnerApprovalActions;
  syncActiveRunsState: () => void;
}

function processStreamEnvelope(envelope: ChatStreamEnvelope, ctx: StreamEventContext) {
  if (!ctx.mountedRef.current) return;
  const targetRun = ctx.runs.activeRuns.get(envelope.sessionId);
  if (!targetRun || targetRun.runId !== envelope.runId) return;

  // 高频 tool_output_delta 按帧合并提交；其他事件先同步刷新已排队增量，保证严格事件序（ADR-0015 第 6 节）。
  if (envelope.type === "tool_output_delta") {
    ctx.runState.deltaBatcher.push(envelope);
    return;
  }
  ctx.runState.deltaBatcher.flush();

  // 步骤相关事件先归并进 runState.steps，再随各分支一并写入转录，避免多次 setState 互相覆盖。
  ctx.runState.steps = applyStepEvent(ctx.runState.steps, envelope.runId, envelope);
  const { setTranscripts, setSessions, refreshSessionsList } = ctx.sessionsActions;
  const syncSteps = () => {
    const steps = ctx.runState.steps;
    updateAssistantMessage(setTranscripts, envelope.sessionId, ctx.assistantMessageId, (item) => ({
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
      setTranscripts((prev) =>
        commitUserMessageInTranscript(prev, envelope.sessionId, previousId, {
          messageId: envelope.messageId,
          createdAtMs: envelope.createdAtMs,
        }),
      );
      break;
    }
    case "thinking_delta": {
      const steps = ctx.runState.steps;
      updateAssistantMessage(
        setTranscripts,
        envelope.sessionId,
        ctx.assistantMessageId,
        (item) => ({ ...item, steps, isThinking: true }),
      );
      break;
    }
    case "text_delta": {
      const steps = ctx.runState.steps;
      const nextContent = joinStepTexts(steps);
      ctx.runState.streamedText = nextContent;
      updateAssistantMessage(
        setTranscripts,
        envelope.sessionId,
        ctx.assistantMessageId,
        (item) => ({ ...item, steps, content: nextContent, isThinking: false }),
      );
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

      if (envelope.outcome === "completed") {
        ctx.runs.lastTerminal.delete(envelope.sessionId);
      } else {
        ctx.runs.lastTerminal.set(envelope.sessionId, {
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
        });
      }

      updateAssistantMessage(
        setTranscripts,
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

      if (ctx.runs.activeRuns.get(envelope.sessionId) === ctx.runState) {
        ctx.runs.activeRuns.delete(envelope.sessionId);
        ctx.syncActiveRunsState();
      }
      setSessions((prev) =>
        prev.map((item) =>
          item.id === envelope.sessionId ? { ...item, isActive: false } : item,
        ),
      );
      refreshSessionsList();
      break;
    }
    case "step_started":
    case "redacted_thinking":
    case "model_progress":
    case "model_finished":
    case "tool_call_started":
    case "tool_call_finished":
    case "step_finished":
      syncSteps();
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
  coord: SessionCoord;
  runs: RunRegistry;
  runState: SessionRunState;
  sessionIdForRequest: string | null;
  capturedNewViewId: number;
  startViewSeq: number;
  content: string;
  userMessageId: string;
  assistantMessageId: string;
  activeModel: string | null | undefined;
  resetPendingWorkspace: () => void;
  onRunStarted?: () => void;
  sessionsActions: StreamRunnerSessionActions;
  syncActiveRunsState: () => void;
  syncPendingNewState: () => void;
}

function applyRunAck(ack: StartRunAck, ctx: RunAckContext) {
  if (!ctx.mountedRef.current) return;
  const { coord, runs, runState, sessionsActions } = ctx;
  runState.runId = ack.runId;
  if (runs.pendingNewRuns.get(ctx.capturedNewViewId) === runState) {
    runs.pendingNewRuns.delete(ctx.capturedNewViewId);
    ctx.syncPendingNewState();
  }
  coord.deletedSessionIds.delete(ack.sessionId);
  runs.lastTerminal.delete(ack.sessionId);
  runs.activeRuns.set(ack.sessionId, runState);
  coord.loadedSessionIds.add(ack.sessionId);
  ctx.syncActiveRunsState();

  const now = Date.now();
  coord.listSeq += 1;
  sessionsActions.setSessions((prev) => {
    const existing = prev.find((item) => item.id === ack.sessionId);
    if (existing) {
      return sortSessionsByRecency(
        prev.map((item) =>
          item.id === ack.sessionId
            ? {
                ...item,
                ...(ack.workspaceRoot !== undefined ? { workspaceRoot: ack.workspaceRoot } : {}),
                updatedAtMs: Math.max(item.updatedAtMs, now),
                isActive: true,
              }
            : item,
        ),
      );
    }
    const created: SessionSummaryDto = {
      id: ack.sessionId,
      title: deriveTitleFromContent(ctx.content),
      ...(ctx.activeModel ? { model: ctx.activeModel } : {}),
      ...(ack.workspaceRoot !== undefined ? { workspaceRoot: ack.workspaceRoot } : {}),
      createdAtMs: now,
      updatedAtMs: now,
      isActive: true,
    };
    return sortSessionsByRecency([created, ...prev]);
  });

  sessionsActions.setTranscripts((prev) => {
    const existing = prev[ack.sessionId] ?? { messages: [], error: null };
    return {
      ...prev,
      [ack.sessionId]: {
        error: null,
        messages: [
          ...existing.messages,
          { id: ctx.userMessageId, role: "user", content: ctx.content },
          {
            id: ctx.assistantMessageId,
            role: "assistant",
            content: "",
            status: "streaming",
            runId: ack.runId,
          },
        ],
      },
    };
  });

  if (ctx.sessionIdForRequest === null) {
    // 仅在用户仍停留于发起该请求的空白新建会话时接管焦点与清草稿；若已切往其他空白或已有会话，新会话安静在后台运行。
    if (
      coord.loadSeq === ctx.startViewSeq &&
      coord.activeSessionId === null &&
      coord.newSessionViewId === ctx.capturedNewViewId
    ) {
      coord.activeSessionId = ack.sessionId;
      ctx.resetPendingWorkspace();
      sessionsActions.focusAckSession(ack.sessionId);
      sessionsActions.setDrafts((prev) => ({ ...prev, [NEW_SESSION_DRAFT_KEY]: "" }));
    }
  } else {
    const existingSessionId = ctx.sessionIdForRequest;
    sessionsActions.setDrafts((prev) => ({ ...prev, [existingSessionId]: "" }));
  }

  if (runState.cancelRequestedBeforeAck) {
    runState.cancelRequestedBeforeAck = false;
    cancelRun({ sessionId: ack.sessionId, runId: ack.runId }).catch((error: unknown) => {
      sessionsActions.setSessionError(ack.sessionId, normalizeIpcError(error));
    });
  }

  ctx.onRunStarted?.();
}

export function useChatStreamRunner({
  isDesktop,
  view,
  coordRef,
  runsRef,
  activeSessionId,
  newSessionViewId,
  drafts,
  transcripts,
  activeModel,
  isWorkspaceSaving,
  getPendingNewWorkspace,
  resetPendingWorkspace,
  pinChatToBottom,
  onRunStarted,
  sessionsActions,
  approvalsActions,
}: UseChatStreamRunnerOptions) {
  const [activeRunSessionIds, setActiveRunSessionIds] = useState<ReadonlySet<string>>(
    () => new Set(),
  );
  const [pendingNewViewIds, setPendingNewViewIds] = useState<ReadonlySet<number>>(
    () => new Set(),
  );
  const mountedRef = useRef(true);

  const syncActiveRunsState = useCallback(() => {
    setActiveRunSessionIds(new Set(runsRef.current.activeRuns.keys()));
  }, [runsRef]);

  const syncPendingNewState = useCallback(() => {
    setPendingNewViewIds(new Set(runsRef.current.pendingNewRuns.keys()));
  }, [runsRef]);

  useEffect(() => {
    mountedRef.current = true;
    const runs = runsRef.current;
    return () => {
      mountedRef.current = false;
      for (const run of runs.pendingNewRuns.values()) {
        run.deltaBatcher.cancel();
        run.controller.abort();
      }
      runs.pendingNewRuns.clear();
      for (const run of runs.activeRuns.values()) {
        run.deltaBatcher.cancel();
        run.controller.abort();
      }
      runs.activeRuns.clear();
    };
  }, [runsRef]);

  const { setSessionError } = sessionsActions;
  const handleStop = useCallback(() => {
    const coord = coordRef.current;
    const runs = runsRef.current;
    const currentSessionId = coord.activeSessionId;
    if (currentSessionId === null) {
      const pending = runs.pendingNewRuns.get(coord.newSessionViewId);
      if (pending) {
        pending.cancelRequestedBeforeAck = true;
      }
      return;
    }
    const run = runs.activeRuns.get(currentSessionId);
    if (!run) return;
    // send_message 尚未返回 ack（runId 为空）时先登记延迟取消，待 onAck 拿到真实 runId 后按精确 ID 取消。
    if (!run.runId) {
      run.cancelRequestedBeforeAck = true;
      return;
    }
    cancelRun({ sessionId: currentSessionId, runId: run.runId }).catch((error: unknown) => {
      setSessionError(currentSessionId, normalizeIpcError(error));
    });
  }, [coordRef, runsRef, setSessionError]);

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

  function handleSend() {
    if (!isDesktop || isWorkspaceSaving()) return;
    const coord = coordRef.current;
    const runs = runsRef.current;
    const sessionIdForRequest = coord.activeSessionId;
    const capturedNewViewId = coord.newSessionViewId;
    const workspaceForNewSession = sessionIdForRequest === null ? getPendingNewWorkspace() : null;
    const draftKey = sessionIdForRequest ?? NEW_SESSION_DRAFT_KEY;
    const content = (drafts[draftKey] ?? "").trim();
    if (content === "") return;

    if (sessionIdForRequest === null) {
      if (runs.pendingNewRuns.has(capturedNewViewId)) return;
    } else if (runs.activeRuns.has(sessionIdForRequest)) {
      return;
    }

    coord.userActed = true;
    // 用户此前即便在翻看历史，发送后也回到底部并恢复跟随，看到自己的消息与本轮回复。
    pinChatToBottom();
    // 无论新会话还是重访旧会话，发送新消息时立即令任何在途 get_session_detail 失效，防止旧快照覆盖新轮次。
    const startViewSeq = ++coord.loadSeq;
    sessionsActions.setLoadingSessionId(null);

    const controller = new AbortController();
    const userMessageId = `msg-${++runs.messageSeq}`;
    const assistantMessageId = `msg-${++runs.messageSeq}`;
    const userMessage: ChatMessage = { id: userMessageId, role: "user", content };
    const existingUserCount =
      sessionIdForRequest === null
        ? 0
        : (transcripts[sessionIdForRequest]?.messages.filter((item) => item.role === "user")
            .length ?? 0);

    const deltaBatcher = createFrameBatcher<ToolOutputDeltaEnvelope>((batch) => {
      if (!mountedRef.current || batch.length === 0) return;
      let steps = runState.steps;
      let targetSessionId: string | null = null;
      for (const item of batch) {
        const targetRun = runs.activeRuns.get(item.sessionId);
        if (!targetRun || targetRun !== runState || targetRun.runId !== item.runId) continue;
        steps = applyStepEvent(steps, item.runId, item);
        targetSessionId = item.sessionId;
      }
      if (targetSessionId === null) return;
      runState.steps = steps;
      updateAssistantMessage(
        sessionsActions.setTranscripts,
        targetSessionId,
        assistantMessageId,
        (item) => ({ ...item, steps }),
      );
    });

    const runState: SessionRunState = {
      runId: null,
      assistantMessageId,
      userMessage,
      expectedUserCount: existingUserCount + 1,
      streamedText: "",
      steps: [],
      deltaBatcher,
      controller,
      cancelRequestedBeforeAck: false,
    };

    if (sessionIdForRequest === null) {
      runs.pendingNewRuns.set(capturedNewViewId, runState);
      syncPendingNewState();
      sessionsActions.setNewSessionError(null);
    } else {
      runs.lastTerminal.delete(sessionIdForRequest);
      runs.activeRuns.set(sessionIdForRequest, runState);
      syncActiveRunsState();
      sessionsActions.setSessionError(sessionIdForRequest, null);
    }

    const eventCtx: StreamEventContext = {
      mountedRef,
      runs,
      runState,
      assistantMessageId,
      sessionsActions,
      approvalsActions,
      syncActiveRunsState,
    };

    const ackCtx: RunAckContext = {
      mountedRef,
      coord,
      runs,
      runState,
      sessionIdForRequest,
      capturedNewViewId,
      startViewSeq,
      content,
      userMessageId,
      assistantMessageId,
      activeModel,
      resetPendingWorkspace,
      ...(onRunStarted ? { onRunStarted } : {}),
      sessionsActions,
      syncActiveRunsState,
      syncPendingNewState,
    };

    void sendMessage(
      {
        sessionId: sessionIdForRequest,
        content,
        ...(sessionIdForRequest === null && workspaceForNewSession !== null
          ? { workspaceRoot: workspaceForNewSession }
          : {}),
      },
      {
        signal: controller.signal,
        onAck: (ack) => applyRunAck(ack, ackCtx),
        onEvent: (envelope) => processStreamEnvelope(envelope, eventCtx),
      },
    ).catch((error: unknown) => {
      deltaBatcher.cancel();
      if (!mountedRef.current) return;
      const normalized = normalizeIpcError(error);
      if (sessionIdForRequest === null) {
        if (runs.pendingNewRuns.get(capturedNewViewId) === runState) {
          runs.pendingNewRuns.delete(capturedNewViewId);
          syncPendingNewState();
        }
        if (coord.activeSessionId === null && coord.newSessionViewId === capturedNewViewId) {
          sessionsActions.setNewSessionError(normalized);
        } else {
          sessionsActions.setSidebarError(normalized);
        }
      } else {
        if (runs.activeRuns.get(sessionIdForRequest) === runState) {
          runs.activeRuns.delete(sessionIdForRequest);
          syncActiveRunsState();
        }
        sessionsActions.setSessionError(sessionIdForRequest, normalized);
      }
    });
  }

  return {
    activeRunSessionIds,
    currentIsStreaming,
    handleSend,
    handleStop,
  };
}
