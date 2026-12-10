import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import {
  deleteSession,
  getSessionDetail,
  listSessions,
  normalizeIpcError,
  renameSession,
} from "@/services/chat";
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
  appendAcceptedRunMessages,
  clearMissingApiKeyError,
  commitUserMessageInTranscript,
  deriveSessionTitle,
  EMPTY_COMPACTIONS,
  mergeDetailWithTerminal,
  NEW_SESSION_DRAFT_KEY,
  omitRecordKey,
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
import type { SessionStoreCoordPort } from "./workbench-coordinator";

export interface UseChatSessionsOptions {
  isDesktop: boolean;
  coord: SessionStoreCoordPort;
  pruneStaleApprovals: (sessionId: string, preservedRunIds: ReadonlySet<string>) => void;
  clearSessionApprovals: (sessionId: string) => void;
}

interface ActiveSessionTarget {
  activeSessionId: string | null;
  newSessionViewId: number;
}

export function useChatSessions({
  isDesktop,
  coord,
  pruneStaleApprovals,
  clearSessionApprovals,
}: UseChatSessionsOptions) {
  // 多会话列表、各会话独立转录与后台流均由顶层常驻持有：切换会话或切入设置均不中断后台运行（ADR-0011 第 5 节）。
  const [sessions, setSessions] = useState<SessionSummaryDto[]>([]);
  const [sessionsLoading, setSessionsLoading] = useState(isDesktop);
  const [sidebarError, setSidebarError] = useState<IpcError | null>(null);
  // 每次进入全新空白会话递增 newSessionViewId，解耦“当前空白会话”与后台尚未返回 ack 的旧新建请求。
  const [activeTarget, setActiveTarget] = useState<ActiveSessionTarget>({
    activeSessionId: null,
    newSessionViewId: 0,
  });
  const [loadingSessionId, setLoadingSessionId] = useState<string | null>(null);
  const [transcripts, setTranscripts] = useState<Record<string, SessionTranscriptState>>({});
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [newSessionError, setNewSessionError] = useState<IpcError | null>(null);

  const mountedRef = useRef(true);
  const contextRefreshSeqRef = useRef<Map<string, number>>(new Map());

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      coord.invalidateInFlightLoads();
    };
  }, [coord]);

  const setSessionError = useCallback((sessionId: string, error: IpcError | null) => {
    setTranscripts((prev) => {
      const existing = prev[sessionId] ?? { messages: [], error: null };
      return {
        ...prev,
        [sessionId]: { ...existing, error },
      };
    });
  }, []);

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
    [],
  );

  const clearSessionDraftIfMatches = useCallback((sessionId: string, expectedDraft: string) => {
    setDrafts((prev) => {
      if ((prev[sessionId] ?? "") !== expectedDraft) return prev;
      return { ...prev, [sessionId]: "" };
    });
  }, []);

  const refreshSessionsList = useCallback(() => {
    if (!isDesktop) return;
    const seq = coord.beginListRefresh();
    listSessions()
      .then((list) => {
        if (!mountedRef.current || !coord.isListRefreshCurrent(seq)) return;
        setSessions(coord.filterAndHydrateSessions(list));
      })
      .catch(() => undefined);
  }, [coord, isDesktop]);

  // 冷启动拉取会话列表：无论期间用户是否已新建/发送，均合并落库历史并结束 loading；
  // 仅在用户尚未主动操作且库非空时自动加载 sessions[0]（T-018 规格）。
  useEffect(() => {
    if (!isDesktop) return;
    let cancelled = false;
    listSessions().then(
      (list) => {
        if (cancelled || !mountedRef.current) return;
        setSessionsLoading(false);
        setSidebarError(null);
        setSessions((prev) => coord.mergeColdStartSessions(prev, list));

        const target = coord.pickColdStartTarget(list);
        if (!target) return;

        setLoadingSessionId(target.sessionId);
        getSessionDetail({ sessionId: target.sessionId }).then(
          (detail) => {
            if (cancelled || !mountedRef.current) return;
            if (!coord.commitColdStartDetail(detail.session.id, target.seq)) return;
            setActiveTarget((prev) => ({ ...prev, activeSessionId: detail.session.id }));
            setLoadingSessionId(null);
            setTranscripts((prev) => ({
              ...prev,
              [detail.session.id]: transcriptFromDetail(detail, detail.messages),
            }));
          },
          (error: unknown) => {
            if (cancelled || !mountedRef.current || !coord.isLoadCurrent(target.seq)) return;
            setLoadingSessionId(null);
            setSidebarError(normalizeIpcError(error));
          },
        );
      },
      (error: unknown) => {
        if (cancelled || !mountedRef.current) return;
        setSessionsLoading(false);
        setSidebarError(normalizeIpcError(error));
      },
    );
    return () => {
      cancelled = true;
    };
  }, [coord, isDesktop]);

  const clearMissingApiKeyErrors = useCallback(() => {
    setNewSessionError((prev) => (prev?.code === "MISSING_API_KEY" ? null : prev));
    setTranscripts(clearMissingApiKeyError);
  }, []);

  const applyWorkspacePersisted = useCallback(
    (updated: SessionSummaryDto) => {
      coord.recordWorkspacePersisted();
      setSessions((prev) =>
        prev.map((item) =>
          item.id === updated.id
            ? { ...updated, isActive: updated.isActive || coord.isSessionRunning(updated.id) }
            : item,
        ),
      );
      setTranscripts((prev) => updateInvalidWorkspaceError(prev, updated.id, null));
    },
    [coord],
  );

  const applyWorkspacePersistError = useCallback((sessionId: string, error: IpcError) => {
    setTranscripts((prev) => updateInvalidWorkspaceError(prev, sessionId, error));
  }, []);

  const clearNewSessionWorkspaceError = useCallback(() => {
    setNewSessionError((prev) => (prev?.code === "INVALID_WORKSPACE" ? null : prev));
  }, []);

  const clearLoadingState = useCallback(() => {
    setLoadingSessionId(null);
  }, []);

  const clearPendingSessionError = useCallback(
    (sessionId: string | null) => {
      if (sessionId === null) {
        setNewSessionError(null);
      } else {
        setSessionError(sessionId, null);
      }
    },
    [setSessionError],
  );

  const applyRunAccepted = useCallback((payload: RunAcceptedPayload) => {
    const now = Date.now();
    setSessions((prev) =>
      upsertAcceptedSessionSummary(prev, {
        ackSessionId: payload.ackSessionId,
        content: payload.content,
        ...(payload.activeModel !== undefined ? { activeModel: payload.activeModel } : {}),
        ...(payload.workspaceRoot !== undefined ? { workspaceRoot: payload.workspaceRoot } : {}),
        now,
      }),
    );
    setTranscripts((prev) => appendAcceptedRunMessages(prev, payload));

    if (payload.sessionIdForRequest === null) {
      if (payload.shouldFocusNewSession) {
        setActiveTarget((prev) => ({ ...prev, activeSessionId: payload.ackSessionId }));
        setDrafts((prev) => ({ ...prev, [NEW_SESSION_DRAFT_KEY]: "" }));
      }
    } else {
      const existingSessionId = payload.sessionIdForRequest;
      setDrafts((prev) => ({ ...prev, [existingSessionId]: "" }));
    }
  }, []);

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
    [],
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
    [],
  );

  const markSessionIdle = useCallback((sessionId: string) => {
    setSessions((prev) =>
      prev.map((item) => (item.id === sessionId ? { ...item, isActive: false } : item)),
    );
  }, []);

  const updateContextStatus = useCallback((sessionId: string, status: ContextStatusDto) => {
    setTranscripts((prev) => updateContextStatusInTranscript(prev, sessionId, status));
  }, []);
  const setStreamCompacting = useCallback(
    (sessionId: string, triggerKind: CompactionTriggerKind | null) => {
      setTranscripts((prev) => setStreamCompactingInTranscript(prev, sessionId, triggerKind));
    },
    [],
  );
  const recordStreamCompacted = useCallback(
    (sessionId: string, compaction: SessionCompactionDto) => {
      setTranscripts((prev) => recordStreamCompactedInTranscript(prev, sessionId, compaction));
    },
    [],
  );
  const recordStreamCompactionFailed = useCallback(
    (sessionId: string, triggerKind: CompactionTriggerKind, error: string) => {
      setTranscripts((prev) =>
        recordStreamCompactionFailedInTranscript(prev, sessionId, triggerKind, error),
      );
    },
    [],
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
              compactions: detail.compactions,
              contextStatus: detail.contextStatus ?? null,
            },
          };
        });
      }, () => undefined);
    },
    [coord, isDesktop],
  );

  const reportNewSessionStartError = useCallback(
    (error: IpcError, isStillOnOriginView: boolean) => {
      if (isStillOnOriginView) {
        setNewSessionError(error);
      } else {
        setSidebarError(error);
      }
    },
    [],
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

  function startNewSession() {
    const nextViewId = coord.beginNewSessionView();
    setActiveTarget({ activeSessionId: null, newSessionViewId: nextViewId });
    setLoadingSessionId(null);
    setNewSessionError(null);
    setSidebarError(null);
    setDrafts((prev) => ({ ...prev, [NEW_SESSION_DRAFT_KEY]: "" }));
  }

  function selectSession(sessionId: string) {
    setSidebarError(null);
    const { seq, reuseInMemoryTranscript } = coord.beginSelectSession(sessionId);
    setActiveTarget((prev) => ({ ...prev, activeSessionId: sessionId }));

    // 后台仍在流式生成的会话保留内存实时转录，避免磁盘旧快照覆盖未落盘的增量输出。
    if (reuseInMemoryTranscript) {
      setLoadingSessionId(null);
      return;
    }

    setLoadingSessionId(sessionId);
    getSessionDetail({ sessionId }).then(
      (detail) => {
        if (!mountedRef.current) return;
        const commit = coord.commitSessionDetail(detail.session.id, seq);
        if (!commit.applied) return;
        setLoadingSessionId(null);

        if (!commit.isRunning) {
          const nextMessages = mergeDetailWithTerminal(detail.messages, commit.terminal);
          const preservedRunIds = new Set(
            nextMessages
              .map((message) => message.runId)
              .filter((runId): runId is string => Boolean(runId)),
          );
          setTranscripts((prev) => {
            const existing = prev[detail.session.id];
            return {
              ...prev,
              [detail.session.id]: transcriptFromDetail(
                detail,
                nextMessages,
                commit.terminal?.error ?? existing?.error ?? null,
                existing?.compactionNotice ?? null,
              ),
            };
          });
          pruneStaleApprovals(detail.session.id, preservedRunIds);
        }

        const mergedSummary: SessionSummaryDto = {
          ...detail.session,
          isActive: detail.isActive || commit.isRunning,
        };
        setSessions((prev) => upsertSessionSummary(prev, mergedSummary));
      },
      (error: unknown) => {
        if (!mountedRef.current || !coord.isLoadCurrent(seq)) return;
        setLoadingSessionId(null);
        setSidebarError(normalizeIpcError(error));
      },
    );
  }

  async function renameSessionById(sessionId: string, title: string): Promise<boolean> {
    coord.markUserActed();
    try {
      const updated = await renameSession({ sessionId, title });
      if (!mountedRef.current) return false;
      coord.recordSessionRenamed(updated.id, updated.title);
      setSidebarError(null);
      setSessions((prev) =>
        prev.map((item) =>
          item.id === updated.id
            ? { ...updated, isActive: updated.isActive || coord.isSessionRunning(updated.id) }
            : item,
        ),
      );
      return true;
    } catch (error: unknown) {
      if (mountedRef.current) {
        setSidebarError(normalizeIpcError(error));
      }
      return false;
    }
  }

  async function deleteSessionById(
    sessionId: string,
  ): Promise<{ deleted: boolean; clearedActive: boolean }> {
    coord.markUserActed();
    if (coord.isSessionRunning(sessionId) || coord.isSessionCompacting(sessionId)) {
      setSidebarError({
        code: "RUN_ALREADY_ACTIVE",
        message: coord.isSessionCompacting(sessionId)
          ? "会话正在压缩上下文，无法删除"
          : "会话正在生成中，无法删除",
        retryable: false,
      });
      return { deleted: false, clearedActive: false };
    }
    try {
      await deleteSession({ sessionId });
      if (!mountedRef.current) return { deleted: false, clearedActive: false };
      const outcome = coord.recordSessionDeleted(sessionId);
      setSidebarError(null);
      setSessions((prev) => prev.filter((item) => item.id !== sessionId));
      setTranscripts((prev) => omitRecordKey(prev, sessionId));
      setDrafts((prev) => omitRecordKey(prev, sessionId));
      clearSessionApprovals(sessionId);

      if (outcome.clearedActive && outcome.nextNewSessionViewId !== undefined) {
        setActiveTarget({ activeSessionId: null, newSessionViewId: outcome.nextNewSessionViewId });
        setLoadingSessionId(null);
      }
      return { deleted: true, clearedActive: outcome.clearedActive };
    } catch (error: unknown) {
      if (mountedRef.current) {
        setSidebarError(normalizeIpcError(error));
      }
      return { deleted: false, clearedActive: false };
    }
  }

  const { activeSessionId, newSessionViewId } = activeTarget;

  function handleDraftChange(value: string) {
    const key = activeSessionId ?? NEW_SESSION_DRAFT_KEY;
    setDrafts((prev) => ({ ...prev, [key]: value }));
  }

  function readDraft(sessionId: string | null): string {
    return drafts[sessionId ?? NEW_SESSION_DRAFT_KEY] ?? "";
  }

  function countUserMessages(sessionId: string): number {
    return transcripts[sessionId]?.messages.filter((item) => item.role === "user").length ?? 0;
  }

  const hasSessionMessages = useCallback(
    (sessionId: string): boolean => (transcripts[sessionId]?.messages.length ?? 0) > 0,
    [transcripts],
  );

  const clearSidebarError = useCallback(() => {
    setSidebarError(null);
  }, []);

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
    [coord],
  );

  const applyRewindResult = useCallback(
    (result: RewindSessionResultDto) => {
      const sessionId = result.detail.session.id;
      coord.recordRewindApplied(sessionId);
      clearSessionApprovals(sessionId);

      // 回退第 1 条用户消息时保留当前 sessions 条目与 workspaceRoot 绑定。
      commitSessionDetailSnapshot(result.detail, true);
      setDrafts((prev) => ({
        ...prev,
        [sessionId]: result.restoredPrompt,
      }));
    },
    [clearSessionApprovals, commitSessionDetailSnapshot, coord],
  );

  const applyCompactionDetail = useCallback(
    (detail: SessionDetailDto, notice: CompactionNotice | null) => {
      commitSessionDetailSnapshot(detail, false, notice);
    },
    [commitSessionDetailSnapshot],
  );

  const currentTranscript = activeSessionId ? transcripts[activeSessionId] : undefined;
  const currentMessages = currentTranscript?.messages ?? [];
  const currentCompactions = currentTranscript?.compactions ?? EMPTY_COMPACTIONS;
  const currentContextStatus = currentTranscript?.contextStatus ?? null;
  const currentStreamCompactingTrigger = currentTranscript?.streamCompactingTrigger ?? null;
  const currentCompactionNotice = currentTranscript?.compactionNotice ?? null;
  const currentChatError = activeSessionId ? (currentTranscript?.error ?? null) : newSessionError;
  const currentDraft = drafts[activeSessionId ?? NEW_SESSION_DRAFT_KEY] ?? "";
  const currentSessionSummary = activeSessionId
    ? sessions.find((item) => item.id === activeSessionId)
    : undefined;
  const sessionTitle = currentSessionSummary?.title ?? deriveSessionTitle(currentMessages);
  const isCurrentSessionLoading =
    activeSessionId !== null && loadingSessionId === activeSessionId && currentMessages.length === 0;

  return {
    sessions,
    sessionsLoading,
    sidebarError,
    activeSessionId,
    newSessionViewId,
    currentMessages,
    currentCompactions,
    currentContextStatus,
    currentStreamCompactingTrigger,
    currentCompactionNotice,
    currentChatError,
    currentDraft,
    sessionTitle,
    isCurrentSessionLoading,
    streamSink,
    readDraft,
    countUserMessages,
    hasSessionMessages,
    setSessionError,
    setSessionCompactionNotice,
    clearSessionDraftIfMatches,
    clearMissingApiKeyErrors,
    applyWorkspacePersisted,
    applyWorkspacePersistError,
    clearNewSessionWorkspaceError,
    startNewSession,
    selectSession,
    renameSessionById,
    deleteSessionById,
    handleDraftChange,
    clearSidebarError,
    applyRewindResult,
    applyCompactionDetail,
    refreshSessionContextStatus,
    refreshSessionsList,
  };
}
