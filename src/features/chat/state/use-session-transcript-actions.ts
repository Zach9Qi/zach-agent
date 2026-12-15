import {
  useCallback,
  useMemo,
  useRef,
  type Dispatch,
  type RefObject,
  type SetStateAction,
} from "react";

import { getSessionDetail } from "@/services/chat";
import type {
  CompactionTriggerKind,
  ContextStatusDto,
  RewindSessionResultDto,
  SessionCompactionDto,
  SessionDetailDto,
  SessionSummaryDto,
} from "@/types/ipc-chat";
import type { IpcError } from "@/types/ipc-common";
import type { ChatMessage, CompactionNotice } from "@/types/ui-chat";

import {
  areComposerDraftsEqual,
  EMPTY_COMPOSER_DRAFT,
  plainDraft,
  type ComposerDraft,
} from "../composer/slash-commands";
import type { SessionStoreCoordPort } from "./chat-coordinator";
import {
  appendAcceptedRunMessages,
  clearMissingApiKeyError,
  commitUserMessageInTranscript,
  mergePersistedSessionField,
  NEW_SESSION_DRAFT_KEY,
  recordStreamCompactedInTranscript,
  recordStreamCompactionFailedInTranscript,
  setStreamCompactingInTranscript,
  transcriptFromDetail,
  updateAssistantMessageInTranscript,
  updateContextStatusInTranscript,
  updateInvalidWorkspaceError,
  upsertAcceptedSessionSummary,
  upsertSessionSummary,
  type RunAcceptedPayload,
  type SessionTranscriptState,
  type StreamSessionSink,
} from "./session-helpers";

export interface ActiveSessionTarget {
  activeSessionId: string | null;
  newSessionViewId: number;
}

interface UseSessionTranscriptActionsOptions {
  isDesktop: boolean;
  coord: SessionStoreCoordPort;
  mountedRef: RefObject<boolean>;
  clearSessionApprovals: (sessionId: string) => void;
  refreshSessionsList: () => void;
  setSessions: Dispatch<SetStateAction<SessionSummaryDto[]>>;
  setActiveTarget: Dispatch<SetStateAction<ActiveSessionTarget>>;
  setLoadingSessionId: Dispatch<SetStateAction<string | null>>;
  setTranscripts: Dispatch<SetStateAction<Record<string, SessionTranscriptState>>>;
  setDrafts: Dispatch<SetStateAction<Record<string, ComposerDraft>>>;
  setNewSessionError: Dispatch<SetStateAction<IpcError | null>>;
  setSidebarError: Dispatch<SetStateAction<IpcError | null>>;
}

/**
 * 封装会话转录、错误、草稿、上下文状态与 streamSink 的状态写入动作，
 * 与 `useChatSessions` 的列表/切换/CRUD 生命周期解耦。
 */
export function useSessionTranscriptActions({
  isDesktop,
  coord,
  mountedRef,
  clearSessionApprovals,
  refreshSessionsList,
  setSessions,
  setActiveTarget,
  setLoadingSessionId,
  setTranscripts,
  setDrafts,
  setNewSessionError,
  setSidebarError,
}: UseSessionTranscriptActionsOptions) {
  const contextRefreshSeqRef = useRef<Map<string, number>>(new Map());

  const setSessionError = useCallback(
    (sessionId: string, error: IpcError | null) => {
      setTranscripts((prev) => {
        const existing = prev[sessionId] ?? { messages: [], error: null };
        return {
          ...prev,
          [sessionId]: { ...existing, error },
        };
      });
    },
    [setTranscripts],
  );

  const setSessionCompactionNotice = useCallback(
    (sessionId: string, notice: CompactionNotice | null) => {
      setTranscripts((prev) => {
        const existing = prev[sessionId] ?? { messages: [], error: null };
        return {
          ...prev,
          [sessionId]: { ...existing, compactionNotice: notice },
        };
      });
    },
    [setTranscripts],
  );

  const clearSessionDraftIfMatches = useCallback(
    (sessionId: string, expectedDraft: ComposerDraft) => {
      setDrafts((prev) => {
        if (!areComposerDraftsEqual(prev[sessionId] ?? EMPTY_COMPOSER_DRAFT, expectedDraft)) {
          return prev;
        }
        return { ...prev, [sessionId]: EMPTY_COMPOSER_DRAFT };
      });
    },
    [setDrafts],
  );

  const clearMissingApiKeyErrors = useCallback(() => {
    setNewSessionError((prev) => (prev?.code === "MISSING_API_KEY" ? null : prev));
    setTranscripts(clearMissingApiKeyError);
  }, [setNewSessionError, setTranscripts]);

  const applyWorkspacePersisted = useCallback(
    (updated: SessionSummaryDto) => {
      coord.recordWorkspacePersisted(updated.id);
      setSessions((prev) =>
        mergePersistedSessionField(prev, updated, coord.isSessionRunning, "workspaceRoot"),
      );
      setLoadingSessionId((prev) => (prev === updated.id ? null : prev));
      setTranscripts((prev) => updateInvalidWorkspaceError(prev, updated.id, null));
    },
    [coord, setLoadingSessionId, setSessions, setTranscripts],
  );

  const applyApprovalModePersisted = useCallback(
    (updated: SessionSummaryDto) => {
      coord.recordApprovalModePersisted(updated.id);
      setSessions((prev) =>
        mergePersistedSessionField(prev, updated, coord.isSessionRunning, "approvalMode"),
      );
      setLoadingSessionId((prev) => (prev === updated.id ? null : prev));
    },
    [coord, setLoadingSessionId, setSessions],
  );

  const applyPresetPersisted = useCallback(
    (updated: SessionSummaryDto) => {
      coord.recordPresetPersisted(updated.id);
      setSessions((prev) =>
        mergePersistedSessionField(prev, updated, coord.isSessionRunning, "presetId"),
      );
      setLoadingSessionId((prev) => (prev === updated.id ? null : prev));
    },
    [coord, setLoadingSessionId, setSessions],
  );

  const applyWorkspacePersistError = useCallback(
    (sessionId: string, error: IpcError) => {
      setTranscripts((prev) => updateInvalidWorkspaceError(prev, sessionId, error));
    },
    [setTranscripts],
  );

  const clearNewSessionWorkspaceError = useCallback(() => {
    setNewSessionError((prev) => (prev?.code === "INVALID_WORKSPACE" ? null : prev));
  }, [setNewSessionError]);

  const clearLoadingState = useCallback(() => {
    setLoadingSessionId(null);
  }, [setLoadingSessionId]);

  const clearPendingSessionError = useCallback(
    (sessionId: string | null) => {
      if (sessionId === null) {
        setNewSessionError(null);
      } else {
        setSessionError(sessionId, null);
      }
    },
    [setNewSessionError, setSessionError],
  );

  const applyRunAccepted = useCallback(
    (payload: RunAcceptedPayload) => {
      const now = Date.now();
      setSessions((prev) =>
        upsertAcceptedSessionSummary(prev, {
          ackSessionId: payload.ackSessionId,
          content: payload.content,
          approvalMode: payload.approvalMode,
          ...(payload.presetId !== undefined ? { presetId: payload.presetId } : {}),
          ...(payload.activeModel !== undefined ? { activeModel: payload.activeModel } : {}),
          ...(payload.workspaceRoot !== undefined ? { workspaceRoot: payload.workspaceRoot } : {}),
          ...(payload.attachments?.length ? { attachments: payload.attachments } : {}),
          now,
        }),
      );
      setTranscripts((prev) => appendAcceptedRunMessages(prev, payload));

      if (!payload.isResume) {
        if (payload.sessionIdForRequest === null) {
          if (payload.shouldFocusNewSession) {
            setActiveTarget((prev) => ({ ...prev, activeSessionId: payload.ackSessionId }));
            setDrafts((prev) => ({ ...prev, [NEW_SESSION_DRAFT_KEY]: EMPTY_COMPOSER_DRAFT }));
          }
        } else {
          const existingSessionId = payload.sessionIdForRequest;
          setDrafts((prev) => ({ ...prev, [existingSessionId]: EMPTY_COMPOSER_DRAFT }));
        }
      }
    },
    [setActiveTarget, setDrafts, setSessions, setTranscripts],
  );

  const commitUserMessage = useCallback(
    (
      sessionId: string,
      previousMessageId: string,
      committed: { messageId: string; createdAtMs: number },
    ) => {
      setTranscripts((prev) =>
        commitUserMessageInTranscript(prev, sessionId, previousMessageId, committed),
      );
    },
    [setTranscripts],
  );

  const updateAssistantMessage = useCallback(
    (
      sessionId: string,
      assistantMessageId: string,
      updater: (item: ChatMessage) => ChatMessage,
      overrideError?: IpcError,
    ) => {
      setTranscripts((prev) =>
        updateAssistantMessageInTranscript(
          prev,
          sessionId,
          assistantMessageId,
          updater,
          overrideError,
        ),
      );
    },
    [setTranscripts],
  );

  const markSessionIdle = useCallback(
    (sessionId: string, resumable?: boolean) => {
      setSessions((prev) =>
        prev.map((item) => (item.id === sessionId ? { ...item, isActive: false } : item)),
      );
      if (resumable !== undefined) {
        setTranscripts((prev) => {
          const existing = prev[sessionId];
          if (!existing) return prev;
          return {
            ...prev,
            [sessionId]: { ...existing, resumable },
          };
        });
      }
    },
    [setSessions, setTranscripts],
  );

  const updateContextStatus = useCallback(
    (sessionId: string, status: ContextStatusDto) => {
      setTranscripts((prev) => updateContextStatusInTranscript(prev, sessionId, status));
    },
    [setTranscripts],
  );

  const setStreamCompacting = useCallback(
    (sessionId: string, triggerKind: CompactionTriggerKind | null) => {
      setTranscripts((prev) => setStreamCompactingInTranscript(prev, sessionId, triggerKind));
    },
    [setTranscripts],
  );

  const recordStreamCompacted = useCallback(
    (sessionId: string, compaction: SessionCompactionDto) => {
      setTranscripts((prev) => recordStreamCompactedInTranscript(prev, sessionId, compaction));
    },
    [setTranscripts],
  );

  const recordStreamCompactionFailed = useCallback(
    (sessionId: string, triggerKind: CompactionTriggerKind, error: string) => {
      setTranscripts((prev) =>
        recordStreamCompactionFailedInTranscript(prev, sessionId, triggerKind, error),
      );
    },
    [setTranscripts],
  );

  const refreshSessionContextStatus = useCallback(
    (sessionId: string) => {
      if (!isDesktop || !sessionId) return;
      const nextSeq = (contextRefreshSeqRef.current.get(sessionId) ?? 0) + 1;
      contextRefreshSeqRef.current.set(sessionId, nextSeq);
      getSessionDetail({ sessionId }).then((detail) => {
        if (!mountedRef.current || contextRefreshSeqRef.current.get(sessionId) !== nextSeq) return;
        if (
          coord.isSessionDeleted(sessionId) ||
          coord.isSessionRunning(sessionId) ||
          coord.isSessionCompacting(sessionId)
        ) {
          return;
        }
        setTranscripts((prev) => {
          const existing = prev[sessionId];
          if (!existing) return prev;
          return {
            ...prev,
            [sessionId]: {
              ...existing,
              resumable: detail.resumable,
              compactions: detail.compactions,
              contextStatus: detail.contextStatus ?? null,
            },
          };
        });
      }, () => undefined);
    },
    [coord, isDesktop, mountedRef, setTranscripts],
  );

  const reportNewSessionStartError = useCallback(
    (error: IpcError, isStillOnOriginView: boolean) => {
      if (isStillOnOriginView) {
        setNewSessionError(error);
      } else {
        setSidebarError(error);
      }
    },
    [setNewSessionError, setSidebarError],
  );

  const streamSink = useMemo<StreamSessionSink>(
    () => ({
      clearLoadingState,
      clearPendingSessionError,
      applyRunAccepted,
      commitUserMessage,
      updateAssistantMessage,
      markSessionIdle,
      updateContextStatus,
      setStreamCompacting,
      recordStreamCompacted,
      recordStreamCompactionFailed,
      refreshSessionContextStatus,
      reportSessionError: setSessionError,
      reportNewSessionStartError,
      refreshSessionsList,
    }),
    [
      applyRunAccepted,
      clearLoadingState,
      clearPendingSessionError,
      commitUserMessage,
      markSessionIdle,
      recordStreamCompacted,
      recordStreamCompactionFailed,
      refreshSessionContextStatus,
      refreshSessionsList,
      reportNewSessionStartError,
      setSessionError,
      setStreamCompacting,
      updateAssistantMessage,
      updateContextStatus,
    ],
  );

  const commitSessionDetailSnapshot = useCallback(
    (
      detail: SessionDetailDto,
      forceTranscriptSync: boolean,
      notice: CompactionNotice | null = null,
    ) => {
      const sessionId = detail.session.id;
      const nextSeq = (contextRefreshSeqRef.current.get(sessionId) ?? 0) + 1;
      contextRefreshSeqRef.current.set(sessionId, nextSeq);
      setLoadingSessionId((prev) => (prev === sessionId ? null : prev));
      setSidebarError(null);
      if (forceTranscriptSync || !coord.isSessionRunning(sessionId)) {
        setTranscripts((prev) => ({
          ...prev,
          [sessionId]: transcriptFromDetail(detail, detail.messages, null, notice),
        }));
      }
      const updatedSummary: SessionSummaryDto = {
        ...detail.session,
        isActive: detail.isActive || coord.isSessionRunning(sessionId),
      };
      setSessions((prev) => upsertSessionSummary(prev, updatedSummary, true));
    },
    [coord, setLoadingSessionId, setSessions, setSidebarError, setTranscripts],
  );

  const applyRewindResult = useCallback(
    (result: RewindSessionResultDto) => {
      const sessionId = result.detail.session.id;
      coord.recordRewindApplied(sessionId);
      clearSessionApprovals(sessionId);

      // 回退第 1 条用户消息时保留当前 sessions 条目与 workspaceRoot 绑定。
      // 回填为普通文本草稿（commandId: null），避免历史消息以 `/` 开头时误进命令态。
      commitSessionDetailSnapshot(result.detail, true);
      setDrafts((prev) => ({
        ...prev,
        [sessionId]: plainDraft(result.restoredPrompt),
      }));
    },
    [clearSessionApprovals, commitSessionDetailSnapshot, coord, setDrafts],
  );

  const applyCompactionDetail = useCallback(
    (detail: SessionDetailDto, notice: CompactionNotice | null) => {
      commitSessionDetailSnapshot(detail, false, notice);
    },
    [commitSessionDetailSnapshot],
  );

  return {
    streamSink,
    setSessionError,
    setSessionCompactionNotice,
    clearSessionDraftIfMatches,
    clearMissingApiKeyErrors,
    applyWorkspacePersisted,
    applyApprovalModePersisted,
    applyPresetPersisted,
    applyWorkspacePersistError,
    clearNewSessionWorkspaceError,
    applyRewindResult,
    applyCompactionDetail,
    refreshSessionContextStatus,
  };
}
