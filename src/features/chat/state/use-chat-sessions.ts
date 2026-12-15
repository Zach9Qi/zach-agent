import { useCallback, useEffect, useRef, useState } from "react";

import {
  deleteSession,
  getSessionDetail,
  listSessions,
  normalizeIpcError,
  renameSession,
} from "@/services/chat";
import type { SessionSummaryDto } from "@/types/ipc-chat";
import type { IpcError } from "@/types/ipc-common";
import type { ChatMessage } from "@/types/ui-chat";

import { EMPTY_COMPOSER_DRAFT, type ComposerDraft } from "../composer/slash-commands";
import type { SessionStoreCoordPort } from "./chat-coordinator";
import {
  deriveSessionTitle,
  EMPTY_COMPACTIONS,
  mergeDetailWithTerminal,
  NEW_SESSION_DRAFT_KEY,
  omitRecordKey,
  transcriptFromDetail,
  upsertSessionSummary,
  type SessionTranscriptState,
} from "./session-helpers";
import {
  useSessionTranscriptActions,
  type ActiveSessionTarget,
} from "./use-session-transcript-actions";

const EMPTY_MESSAGES: ChatMessage[] = [];

export interface UseChatSessionsOptions {
  isDesktop: boolean;
  coord: SessionStoreCoordPort;
  pruneStaleApprovals: (sessionId: string, preservedRunIds: ReadonlySet<string>) => void;
  clearSessionApprovals: (sessionId: string) => void;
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
  const [drafts, setDrafts] = useState<Record<string, ComposerDraft>>({});
  const [newSessionError, setNewSessionError] = useState<IpcError | null>(null);

  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      coord.invalidateInFlightLoads();
    };
  }, [coord]);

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

  const transcriptActions = useSessionTranscriptActions({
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
  });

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

  function startNewSession(): number {
    const nextViewId = coord.beginNewSessionView();
    setActiveTarget({ activeSessionId: null, newSessionViewId: nextViewId });
    setLoadingSessionId(null);
    setNewSessionError(null);
    setSidebarError(null);
    setDrafts((prev) => ({ ...prev, [NEW_SESSION_DRAFT_KEY]: EMPTY_COMPOSER_DRAFT }));
    return nextViewId;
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

  function handleDraftChange(value: ComposerDraft) {
    const key = activeSessionId ?? NEW_SESSION_DRAFT_KEY;
    setDrafts((prev) => ({ ...prev, [key]: value }));
  }

  function readDraft(sessionId: string | null): ComposerDraft {
    return drafts[sessionId ?? NEW_SESSION_DRAFT_KEY] ?? EMPTY_COMPOSER_DRAFT;
  }

  function countUserMessages(sessionId: string): number {
    return transcripts[sessionId]?.messages.filter((item) => item.role === "user").length ?? 0;
  }

  function getResumeContext(sessionId: string): {
    resumable: boolean;
    error: IpcError | null;
    messages: readonly ChatMessage[];
  } {
    const entry = transcripts[sessionId];
    return {
      resumable: Boolean(entry?.resumable),
      error: entry?.error ?? null,
      messages: entry?.messages ?? EMPTY_MESSAGES,
    };
  }

  const hasSessionMessages = useCallback(
    (sessionId: string): boolean => (transcripts[sessionId]?.messages.length ?? 0) > 0,
    [transcripts],
  );

  const clearSidebarError = useCallback(() => {
    setSidebarError(null);
  }, []);

  const currentTranscript = activeSessionId ? transcripts[activeSessionId] : undefined;
  const currentMessages = currentTranscript?.messages ?? EMPTY_MESSAGES;
  const currentCompactions = currentTranscript?.compactions ?? EMPTY_COMPACTIONS;
  const currentContextStatus = currentTranscript?.contextStatus ?? null;
  const currentStreamCompactingTrigger = currentTranscript?.streamCompactingTrigger ?? null;
  const currentCompactionNotice = currentTranscript?.compactionNotice ?? null;
  const currentChatError = activeSessionId ? (currentTranscript?.error ?? null) : newSessionError;
  const currentResumable = activeSessionId ? Boolean(currentTranscript?.resumable) : false;
  const currentDraft = drafts[activeSessionId ?? NEW_SESSION_DRAFT_KEY] ?? EMPTY_COMPOSER_DRAFT;
  const currentSessionSummary = activeSessionId
    ? sessions.find((item) => item.id === activeSessionId)
    : undefined;
  const sessionTitle = currentSessionSummary?.title ?? deriveSessionTitle(currentMessages);
  const isCurrentSessionLoading =
    activeSessionId !== null && loadingSessionId === activeSessionId && currentMessages.length === 0;
  // 冷启动在 listSessions() 结束且已拾取首条会话、等待 getSessionDetail() 完成期间，activeSessionId 暂仍为 null；
  // 显式暴露解析未决态，防止提前误判为空白草稿态而触发默认预设模型覆盖。
  const isColdStartSessionResolving =
    sessionsLoading || (activeSessionId === null && loadingSessionId !== null);

  return {
    sessions,
    sessionsLoading,
    isColdStartSessionResolving,
    sidebarError,
    activeSessionId,
    newSessionViewId,
    currentMessages,
    currentCompactions,
    currentContextStatus,
    currentStreamCompactingTrigger,
    currentCompactionNotice,
    currentChatError,
    currentResumable,
    currentDraft,
    sessionTitle,
    isCurrentSessionLoading,
    ...transcriptActions,
    readDraft,
    countUserMessages,
    getResumeContext,
    hasSessionMessages,
    startNewSession,
    selectSession,
    renameSessionById,
    deleteSessionById,
    handleDraftChange,
    clearSidebarError,
    refreshSessionsList,
  };
}
