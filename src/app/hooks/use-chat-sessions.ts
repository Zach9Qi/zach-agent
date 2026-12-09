import { useCallback, useEffect, useRef, useState, type RefObject } from "react";

import {
  deleteSession,
  getSessionDetail,
  listSessions,
  normalizeIpcError,
  renameSession,
} from "@/services/chat";
import type { RewindSessionResultDto, SessionSummaryDto } from "@/types/ipc-chat";
import type { IpcError } from "@/types/ipc-common";

import {
  clearMissingApiKeyError,
  deriveSessionTitle,
  mergeDetailWithTerminal,
  mergeInitialSessionsList,
  NEW_SESSION_DRAFT_KEY,
  omitRecordKey,
  sortSessionsByRecency,
  type RunRegistry,
  type SessionCoord,
  type SessionTranscriptState,
} from "./session-helpers";

export interface UseChatSessionsOptions {
  isDesktop: boolean;
  coordRef: RefObject<SessionCoord>;
  runsRef: RefObject<RunRegistry>;
  pruneStaleApprovals: (sessionId: string, preservedRunIds: ReadonlySet<string>) => void;
  clearSessionApprovals: (sessionId: string) => void;
}

interface ActiveSessionTarget {
  activeSessionId: string | null;
  newSessionViewId: number;
}

export function useChatSessions({
  isDesktop,
  coordRef,
  runsRef,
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

  useEffect(() => {
    mountedRef.current = true;
    const coord = coordRef.current;
    return () => {
      mountedRef.current = false;
      coord.loadSeq += 1;
      coord.listSeq += 1;
    };
  }, [coordRef]);

  const setSessionError = useCallback((sessionId: string, error: IpcError | null) => {
    setTranscripts((prev) => {
      const existing = prev[sessionId] ?? { messages: [], error: null };
      return {
        ...prev,
        [sessionId]: { ...existing, error },
      };
    });
  }, []);

  const refreshSessionsList = useCallback(() => {
    if (!isDesktop) return;
    const coord = coordRef.current;
    const runs = runsRef.current;
    const seq = ++coord.listSeq;
    listSessions()
      .then((list) => {
        if (!mountedRef.current || coord.listSeq !== seq) return;
        setSessions(
          list
            .filter((item) => !coord.deletedSessionIds.has(item.id))
            .map((item) => ({
              ...item,
              isActive: item.isActive || runs.activeRuns.has(item.id),
            })),
        );
      })
      .catch(() => undefined);
  }, [coordRef, isDesktop, runsRef]);

  // 冷启动拉取会话列表：无论期间用户是否已新建/发送，均合并落库历史并结束 loading；
  // 仅在用户尚未主动操作且库非空时自动加载 sessions[0]（T-018 规格）。
  useEffect(() => {
    if (!isDesktop) return;
    const coord = coordRef.current;
    const runs = runsRef.current;
    let cancelled = false;
    listSessions().then(
      (list) => {
        if (cancelled || !mountedRef.current) return;
        setSessionsLoading(false);
        setSidebarError(null);

        setSessions((prev) =>
          mergeInitialSessionsList(
            prev,
            list,
            coord.deletedSessionIds,
            coord.renamedTitles,
            runs.activeRuns,
          ),
        );

        const first = list.find((item) => !coord.deletedSessionIds.has(item.id));
        if (!first || coord.userActed) return;

        const detailSeq = ++coord.loadSeq;
        setLoadingSessionId(first.id);
        getSessionDetail({ sessionId: first.id }).then(
          (detail) => {
            if (
              cancelled ||
              !mountedRef.current ||
              coord.userActed ||
              coord.loadSeq !== detailSeq
            ) {
              return;
            }
            coord.loadedSessionIds.add(detail.session.id);
            coord.activeSessionId = detail.session.id;
            setActiveTarget((prev) => ({ ...prev, activeSessionId: detail.session.id }));
            setLoadingSessionId(null);
            setTranscripts((prev) => ({
              ...prev,
              [detail.session.id]: {
                messages: detail.messages,
                error: null,
              },
            }));
          },
          (error: unknown) => {
            if (cancelled || !mountedRef.current || coord.loadSeq !== detailSeq) return;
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
  }, [coordRef, isDesktop, runsRef]);

  const clearMissingApiKeyErrors = useCallback(() => {
    setNewSessionError((prev) => (prev?.code === "MISSING_API_KEY" ? null : prev));
    setTranscripts(clearMissingApiKeyError);
  }, []);

  const applyWorkspacePersisted = useCallback(
    (updated: SessionSummaryDto) => {
      const coord = coordRef.current;
      const runs = runsRef.current;
      coord.listSeq += 1;
      setSessions((prev) =>
        prev.map((item) =>
          item.id === updated.id
            ? { ...updated, isActive: updated.isActive || runs.activeRuns.has(updated.id) }
            : item,
        ),
      );
      setTranscripts((prev) => {
        const entry = prev[updated.id];
        if (!entry || entry.error?.code !== "INVALID_WORKSPACE") return prev;
        return {
          ...prev,
          [updated.id]: { ...entry, error: null },
        };
      });
    },
    [coordRef, runsRef],
  );

  const applyWorkspacePersistError = useCallback((sessionId: string, error: IpcError) => {
    setTranscripts((prev) => {
      const entry = prev[sessionId];
      if (!entry || entry.error?.code !== "INVALID_WORKSPACE") return prev;
      return {
        ...prev,
        [sessionId]: { ...entry, error },
      };
    });
  }, []);

  const clearNewSessionWorkspaceError = useCallback(() => {
    setNewSessionError((prev) => (prev?.code === "INVALID_WORKSPACE" ? null : prev));
  }, []);

  const focusAckSession = useCallback((sessionId: string) => {
    setActiveTarget((prev) => ({ ...prev, activeSessionId: sessionId }));
  }, []);

  function startNewSession() {
    const coord = coordRef.current;
    coord.userActed = true;
    coord.loadSeq += 1;
    const nextViewId = coord.newSessionViewId + 1;
    coord.newSessionViewId = nextViewId;
    coord.activeSessionId = null;
    setActiveTarget({ activeSessionId: null, newSessionViewId: nextViewId });
    setLoadingSessionId(null);
    setNewSessionError(null);
    setSidebarError(null);
    setDrafts((prev) => ({ ...prev, [NEW_SESSION_DRAFT_KEY]: "" }));
  }

  function selectSession(sessionId: string) {
    const coord = coordRef.current;
    const runs = runsRef.current;
    coord.userActed = true;
    setSidebarError(null);

    const seq = ++coord.loadSeq;
    coord.activeSessionId = sessionId;
    setActiveTarget((prev) => ({ ...prev, activeSessionId: sessionId }));

    // 后台仍在流式生成的会话保留内存实时转录，避免磁盘旧快照覆盖未落盘的增量输出。
    if (runs.activeRuns.has(sessionId) && coord.loadedSessionIds.has(sessionId)) {
      setLoadingSessionId(null);
      return;
    }

    setLoadingSessionId(sessionId);
    getSessionDetail({ sessionId }).then(
      (detail) => {
        if (!mountedRef.current || coord.loadSeq !== seq) return;
        setLoadingSessionId(null);
        coord.loadedSessionIds.add(detail.session.id);

        if (!runs.activeRuns.has(detail.session.id)) {
          const terminal = runs.lastTerminal.get(detail.session.id);
          const nextMessages = mergeDetailWithTerminal(detail.messages, terminal);
          const preservedRunIds = new Set(
            nextMessages
              .map((message) => message.runId)
              .filter((runId): runId is string => Boolean(runId)),
          );
          setTranscripts((prev) => {
            const existingError = prev[detail.session.id]?.error ?? null;
            return {
              ...prev,
              [detail.session.id]: {
                messages: nextMessages,
                error: terminal?.error ?? existingError,
              },
            };
          });
          pruneStaleApprovals(detail.session.id, preservedRunIds);
        }

        const mergedSummary: SessionSummaryDto = {
          ...detail.session,
          isActive: detail.isActive || runs.activeRuns.has(detail.session.id),
        };
        setSessions((prev) =>
          prev.some((item) => item.id === mergedSummary.id)
            ? prev.map((item) => (item.id === mergedSummary.id ? mergedSummary : item))
            : sortSessionsByRecency([mergedSummary, ...prev]),
        );
      },
      (error: unknown) => {
        if (!mountedRef.current || coord.loadSeq !== seq) return;
        setLoadingSessionId(null);
        setSidebarError(normalizeIpcError(error));
      },
    );
  }

  async function renameSessionById(sessionId: string, title: string): Promise<boolean> {
    const coord = coordRef.current;
    const runs = runsRef.current;
    coord.userActed = true;
    try {
      const updated = await renameSession({ sessionId, title });
      if (!mountedRef.current) return false;
      coord.listSeq += 1;
      coord.renamedTitles.set(updated.id, updated.title);
      setSidebarError(null);
      setSessions((prev) =>
        prev.map((item) =>
          item.id === updated.id
            ? { ...updated, isActive: updated.isActive || runs.activeRuns.has(updated.id) }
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
    const coord = coordRef.current;
    const runs = runsRef.current;
    coord.userActed = true;
    if (runs.activeRuns.has(sessionId)) {
      setSidebarError({
        code: "RUN_ALREADY_ACTIVE",
        message: "会话正在生成中，无法删除",
        retryable: false,
      });
      return { deleted: false, clearedActive: false };
    }
    try {
      await deleteSession({ sessionId });
      if (!mountedRef.current) return { deleted: false, clearedActive: false };
      coord.listSeq += 1;
      coord.deletedSessionIds.add(sessionId);
      coord.renamedTitles.delete(sessionId);
      coord.loadedSessionIds.delete(sessionId);
      runs.lastTerminal.delete(sessionId);
      setSidebarError(null);
      setSessions((prev) => prev.filter((item) => item.id !== sessionId));
      setTranscripts((prev) => omitRecordKey(prev, sessionId));
      setDrafts((prev) => omitRecordKey(prev, sessionId));
      clearSessionApprovals(sessionId);

      let clearedActive = false;
      if (coord.activeSessionId === sessionId) {
        clearedActive = true;
        coord.loadSeq += 1;
        const nextViewId = coord.newSessionViewId + 1;
        coord.newSessionViewId = nextViewId;
        coord.activeSessionId = null;
        setActiveTarget({ activeSessionId: null, newSessionViewId: nextViewId });
        setLoadingSessionId(null);
      }
      return { deleted: true, clearedActive };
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

  const clearSidebarError = useCallback(() => {
    setSidebarError(null);
  }, []);

  const applyRewindResult = useCallback(
    (result: RewindSessionResultDto) => {
      const coord = coordRef.current;
      const runs = runsRef.current;
      const sessionId = result.detail.session.id;

      coord.userActed = true;
      // 令在途 get_session_detail 与 list_sessions 失效，避免旧快照回灌已截断的消息或会话摘要。
      coord.loadSeq += 1;
      coord.listSeq += 1;
      coord.loadedSessionIds.add(sessionId);
      // 清理本会话进程内终态缓存，防止切离再切回后旧失败/取消快照覆盖回退结果（ADR-0023 第 5 节）。
      runs.lastTerminal.delete(sessionId);
      clearSessionApprovals(sessionId);

      setLoadingSessionId((prev) => (prev === sessionId ? null : prev));
      setSidebarError(null);
      setTranscripts((prev) => ({
        ...prev,
        [sessionId]: {
          messages: result.detail.messages,
          error: null,
        },
      }));
      setDrafts((prev) => ({
        ...prev,
        [sessionId]: result.restoredPrompt,
      }));

      // 回退第 1 条用户消息时保留当前 sessions 条目与 workspaceRoot 绑定。
      const updatedSummary: SessionSummaryDto = {
        ...result.detail.session,
        isActive: result.detail.isActive || runs.activeRuns.has(sessionId),
      };
      setSessions((prev) => {
        const next = prev.some((item) => item.id === sessionId)
          ? prev.map((item) => (item.id === sessionId ? updatedSummary : item))
          : [updatedSummary, ...prev];
        return sortSessionsByRecency(next);
      });
    },
    [clearSessionApprovals, coordRef, runsRef],
  );

  const currentTranscript = activeSessionId ? transcripts[activeSessionId] : undefined;
  const currentMessages = currentTranscript?.messages ?? [];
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
    transcripts,
    drafts,
    currentMessages,
    currentChatError,
    currentDraft,
    sessionTitle,
    isCurrentSessionLoading,
    setSessions,
    setTranscripts,
    setDrafts,
    setSidebarError,
    setNewSessionError,
    setLoadingSessionId,
    setSessionError,
    refreshSessionsList,
    clearMissingApiKeyErrors,
    applyWorkspacePersisted,
    applyWorkspacePersistError,
    clearNewSessionWorkspaceError,
    focusAckSession,
    startNewSession,
    selectSession,
    renameSessionById,
    deleteSessionById,
    handleDraftChange,
    clearSidebarError,
    applyRewindResult,
  };
}
