import { ArrowLeft } from "lucide-react";
import { lazy, Suspense, useCallback, useEffect, useRef, useState } from "react";

import { AppInfoPanel } from "@/features/app-info/AppInfoPanel";
import { ChatWorkspace } from "@/features/chat/ChatWorkspace";
import { SettingsView } from "@/features/settings/SettingsView";
import { Sidebar } from "@/features/window-chrome/Sidebar";
import { TitleBar } from "@/features/window-chrome/TitleBar";
import {
  applyThemePreference,
  readThemePreference,
  saveThemePreference,
  type ThemePreference,
} from "@/lib/theme";
import { Button } from "@/lib/ui/button";
import {
  cancelRun,
  deleteSession,
  getRuntimeStatus,
  getSessionDetail,
  listSessions,
  normalizeIpcError,
  renameSession,
  saveConnectionConfig,
  sendMessage,
} from "@/services/chat";
import { isTauriDesktop } from "@/services/window";
import type {
  ChatMessage,
  ChatStreamEnvelope,
  IpcError,
  Platform,
  RuntimeStatusDto,
  SaveConnectionConfigInput,
  SessionSummaryDto,
  WorkbenchView,
} from "@/types/chat";

// 生产构建里 import.meta.env.DEV 被替换成 false，整个三元连同动态 import 一起作为死代码删除，
// 样板页不会进 dist。静态 import 能否被摇树取决于模块副作用判断，不可靠（T-006 设计要点）。
const DesignSpecimen = import.meta.env.DEV
  ? lazy(() => import("@/features/design-specimen/DesignSpecimen").then((m) => ({ default: m.DesignSpecimen })))
  : null;

const NEW_SESSION_DRAFT_KEY = "__new__";
const SESSION_TITLE_MAX_CHARS = 48;

interface SessionTranscriptState {
  messages: ChatMessage[];
  error: IpcError | null;
}

interface SessionRunState {
  runId: string | null;
  assistantMessageId: string;
  controller: AbortController;
  cancelRequestedBeforeAck: boolean;
}

function specimenRequested(): boolean {
  return new URLSearchParams(window.location.search).get("specimen") === "1";
}

function detectFallbackPlatform(): Platform {
  if (typeof navigator !== "undefined" && /Mac/i.test(navigator.userAgent)) {
    return "macos";
  }
  return "windows";
}

function deriveTitleFromContent(content: string): string {
  const firstLine = content.trim().split(/\r?\n/)[0]?.trim() ?? "";
  const clipped = Array.from(firstLine).slice(0, SESSION_TITLE_MAX_CHARS).join("");
  return clipped.length > 0 ? clipped : "新对话";
}

function deriveSessionTitle(messages: ChatMessage[]): string {
  const firstUser = messages.find((item) => item.role === "user");
  if (!firstUser) return "新对话";
  return deriveTitleFromContent(firstUser.content);
}

function sortSessionsByRecency(list: readonly SessionSummaryDto[]): SessionSummaryDto[] {
  return [...list].sort((a, b) => {
    if (b.updatedAtMs !== a.updatedAtMs) return b.updatedAtMs - a.updatedAtMs;
    if (b.createdAtMs !== a.createdAtMs) return b.createdAtMs - a.createdAtMs;
    return a.id.localeCompare(b.id);
  });
}

function WorkbenchShell() {
  const [isDesktop] = useState<boolean>(() => isTauriDesktop());
  const [theme, setTheme] = useState<ThemePreference>(() => readThemePreference());
  const [view, setView] = useState<WorkbenchView>("chat");
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);

  const [runtimeStatus, setRuntimeStatus] = useState<RuntimeStatusDto | null>(null);
  const [runtimeLoading, setRuntimeLoading] = useState(isDesktop);
  const [runtimeError, setRuntimeError] = useState<IpcError | null>(null);

  // 多会话列表、各会话独立转录与后台流均由顶层常驻持有：切换会话或切入设置均不中断后台运行（ADR-0011 第 5 节）。
  const [sessions, setSessions] = useState<SessionSummaryDto[]>([]);
  const [sessionsLoading, setSessionsLoading] = useState(isDesktop);
  const [sidebarError, setSidebarError] = useState<IpcError | null>(null);

  const [activeSessionId, setActiveSessionId] = useState<string | null>(null);
  const [loadingSessionId, setLoadingSessionId] = useState<string | null>(null);
  const [transcripts, setTranscripts] = useState<Record<string, SessionTranscriptState>>({});
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [newSessionError, setNewSessionError] = useState<IpcError | null>(null);
  const [activeRunSessionIds, setActiveRunSessionIds] = useState<ReadonlySet<string>>(() => new Set());
  const [isPendingNewSend, setIsPendingNewSend] = useState(false);

  const mountedRef = useRef(true);
  const activeSessionIdRef = useRef<string | null>(activeSessionId);
  const activeRunsRef = useRef<Map<string, SessionRunState>>(new Map());
  const pendingNewRunRef = useRef<SessionRunState | null>(null);
  const loadedSessionIdsRef = useRef<Set<string>>(new Set());
  const userActedRef = useRef(false);
  const loadSeqRef = useRef(0);
  const listSeqRef = useRef(0);
  const messageSeqRef = useRef(0);

  const syncActiveRunsState = useCallback(() => {
    setActiveRunSessionIds(new Set(activeRunsRef.current.keys()));
  }, []);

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
    const seq = ++listSeqRef.current;
    listSessions()
      .then((list) => {
        if (!mountedRef.current || listSeqRef.current !== seq) return;
        setSessions(
          list.map((item) => ({
            ...item,
            isActive: item.isActive || activeRunsRef.current.has(item.id),
          })),
        );
      })
      .catch(() => undefined);
  }, [isDesktop]);

  useEffect(() => {
    applyThemePreference(theme);
  }, [theme]);

  useEffect(() => {
    mountedRef.current = true;
    const activeRuns = activeRunsRef.current;
    return () => {
      mountedRef.current = false;
      loadSeqRef.current += 1;
      listSeqRef.current += 1;
      pendingNewRunRef.current?.controller.abort();
      pendingNewRunRef.current = null;
      for (const run of activeRuns.values()) {
        run.controller.abort();
      }
      activeRuns.clear();
    };
  }, []);

  useEffect(() => {
    if (!isDesktop) return;
    let active = true;
    getRuntimeStatus().then(
      (status) => {
        if (!active) return;
        setRuntimeStatus(status);
        setRuntimeError(null);
        setRuntimeLoading(false);
      },
      (error: unknown) => {
        if (!active) return;
        setRuntimeError(normalizeIpcError(error));
        setRuntimeLoading(false);
      },
    );
    return () => {
      active = false;
    };
  }, [isDesktop]);

  // 冷启动拉取会话列表；仅在用户尚未主动操作且库非空时自动加载 sessions[0]（T-018 规格）。
  useEffect(() => {
    if (!isDesktop) return;
    const listSeq = ++listSeqRef.current;
    listSessions().then(
      (list) => {
        if (!mountedRef.current || listSeqRef.current !== listSeq) return;
        const normalized = list.map((item) => ({
          ...item,
          isActive: item.isActive || activeRunsRef.current.has(item.id),
        }));
        setSessions(normalized);
        setSessionsLoading(false);
        setSidebarError(null);

        const first = normalized[0];
        if (!first || userActedRef.current) return;

        const detailSeq = ++loadSeqRef.current;
        setLoadingSessionId(first.id);
        getSessionDetail({ sessionId: first.id }).then(
          (detail) => {
            if (!mountedRef.current || userActedRef.current || loadSeqRef.current !== detailSeq) {
              return;
            }
            loadedSessionIdsRef.current.add(detail.session.id);
            activeSessionIdRef.current = detail.session.id;
            setActiveSessionId(detail.session.id);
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
            if (!mountedRef.current || loadSeqRef.current !== detailSeq) return;
            setLoadingSessionId(null);
            setSidebarError(normalizeIpcError(error));
          },
        );
      },
      (error: unknown) => {
        if (!mountedRef.current || listSeqRef.current !== listSeq) return;
        setSessionsLoading(false);
        setSidebarError(normalizeIpcError(error));
      },
    );
  }, [isDesktop]);

  const handleStop = useCallback(() => {
    const currentSessionId = activeSessionIdRef.current;
    if (currentSessionId === null) {
      if (pendingNewRunRef.current) {
        pendingNewRunRef.current.cancelRequestedBeforeAck = true;
      }
      return;
    }
    const run = activeRunsRef.current.get(currentSessionId);
    if (!run) return;
    // send_message 尚未返回 ack（runId 为空）时先登记延迟取消，待 onAck 拿到真实 runId 后按精确 ID 取消。
    if (!run.runId) {
      run.cancelRequestedBeforeAck = true;
      return;
    }
    cancelRun({ sessionId: currentSessionId, runId: run.runId }).catch((error: unknown) => {
      setSessionError(currentSessionId, normalizeIpcError(error));
    });
  }, [setSessionError]);

  const currentIsStreaming =
    activeSessionId === null ? isPendingNewSend : activeRunSessionIds.has(activeSessionId);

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

  function handleThemeChange(next: ThemePreference) {
    saveThemePreference(next);
    setTheme(next);
  }

  async function handleSaveConfig(input: SaveConnectionConfigInput): Promise<void> {
    const updated = await saveConnectionConfig(input);
    setRuntimeStatus(updated);
    setRuntimeError(null);
    if (updated.apiKeyConfigured) {
      setNewSessionError((prev) => (prev?.code === "MISSING_API_KEY" ? null : prev));
      setTranscripts((prev) => {
        const next: Record<string, SessionTranscriptState> = {};
        let changed = false;
        for (const [sid, entry] of Object.entries(prev)) {
          if (entry.error?.code === "MISSING_API_KEY") {
            next[sid] = { ...entry, error: null };
            changed = true;
          } else {
            next[sid] = entry;
          }
        }
        return changed ? next : prev;
      });
    }
  }

  function handleNewSession() {
    userActedRef.current = true;
    loadSeqRef.current += 1;
    activeSessionIdRef.current = null;
    setActiveSessionId(null);
    setLoadingSessionId(null);
    setNewSessionError(null);
    setSidebarError(null);
    setDrafts((prev) => ({ ...prev, [NEW_SESSION_DRAFT_KEY]: "" }));
    setView("chat");
  }

  function handleSelectSession(sessionId: string) {
    userActedRef.current = true;
    setSidebarError(null);
    setView("chat");

    const seq = ++loadSeqRef.current;
    activeSessionIdRef.current = sessionId;
    setActiveSessionId(sessionId);

    // 后台仍在流式生成的会话保留内存实时转录，避免磁盘旧快照覆盖未落盘的增量输出。
    if (activeRunsRef.current.has(sessionId) && loadedSessionIdsRef.current.has(sessionId)) {
      setLoadingSessionId(null);
      return;
    }

    setLoadingSessionId(sessionId);
    getSessionDetail({ sessionId }).then(
      (detail) => {
        if (!mountedRef.current || loadSeqRef.current !== seq) return;
        setLoadingSessionId(null);
        loadedSessionIdsRef.current.add(detail.session.id);

        if (!activeRunsRef.current.has(detail.session.id)) {
          setTranscripts((prev) => ({
            ...prev,
            [detail.session.id]: {
              messages: detail.messages,
              error: null,
            },
          }));
        }

        const mergedSummary: SessionSummaryDto = {
          ...detail.session,
          isActive: detail.isActive || activeRunsRef.current.has(detail.session.id),
        };
        setSessions((prev) =>
          prev.some((item) => item.id === mergedSummary.id)
            ? prev.map((item) => (item.id === mergedSummary.id ? mergedSummary : item))
            : sortSessionsByRecency([mergedSummary, ...prev]),
        );
      },
      (error: unknown) => {
        if (!mountedRef.current || loadSeqRef.current !== seq) return;
        setLoadingSessionId(null);
        setSidebarError(normalizeIpcError(error));
      },
    );
  }

  async function handleRenameSession(sessionId: string, title: string): Promise<boolean> {
    userActedRef.current = true;
    try {
      const updated = await renameSession({ sessionId, title });
      if (!mountedRef.current) return false;
      listSeqRef.current += 1;
      setSidebarError(null);
      setSessions((prev) =>
        prev.map((item) =>
          item.id === updated.id
            ? { ...updated, isActive: updated.isActive || activeRunsRef.current.has(updated.id) }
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

  async function handleDeleteSession(sessionId: string): Promise<boolean> {
    userActedRef.current = true;
    if (activeRunsRef.current.has(sessionId)) {
      setSidebarError({
        code: "RUN_ALREADY_ACTIVE",
        message: "会话正在生成中，无法删除",
        retryable: false,
      });
      return false;
    }
    try {
      await deleteSession({ sessionId });
      if (!mountedRef.current) return false;
      listSeqRef.current += 1;
      loadedSessionIdsRef.current.delete(sessionId);
      setSidebarError(null);
      setSessions((prev) => prev.filter((item) => item.id !== sessionId));
      setTranscripts((prev) => {
        if (!(sessionId in prev)) return prev;
        return Object.fromEntries(Object.entries(prev).filter(([key]) => key !== sessionId));
      });
      setDrafts((prev) => {
        if (!(sessionId in prev)) return prev;
        return Object.fromEntries(Object.entries(prev).filter(([key]) => key !== sessionId));
      });
      if (activeSessionIdRef.current === sessionId) {
        loadSeqRef.current += 1;
        activeSessionIdRef.current = null;
        setActiveSessionId(null);
        setLoadingSessionId(null);
      }
      return true;
    } catch (error: unknown) {
      if (mountedRef.current) {
        setSidebarError(normalizeIpcError(error));
      }
      return false;
    }
  }

  function handleDraftChange(value: string) {
    const key = activeSessionId ?? NEW_SESSION_DRAFT_KEY;
    setDrafts((prev) => ({ ...prev, [key]: value }));
  }

  function handleSend() {
    if (!isDesktop) return;
    const sessionIdForRequest = activeSessionIdRef.current;
    const draftKey = sessionIdForRequest ?? NEW_SESSION_DRAFT_KEY;
    const rawDraft = drafts[draftKey] ?? "";
    const content = rawDraft.trim();
    if (content === "") return;

    if (sessionIdForRequest === null) {
      if (pendingNewRunRef.current !== null) return;
    } else if (activeRunsRef.current.has(sessionIdForRequest)) {
      return;
    }

    userActedRef.current = true;
    const startViewSeq = sessionIdForRequest === null ? ++loadSeqRef.current : loadSeqRef.current;
    const controller = new AbortController();
    const userMessageId = `msg-${++messageSeqRef.current}`;
    const assistantMessageId = `msg-${++messageSeqRef.current}`;
    const runState: SessionRunState = {
      runId: null,
      assistantMessageId,
      controller,
      cancelRequestedBeforeAck: false,
    };

    if (sessionIdForRequest === null) {
      pendingNewRunRef.current = runState;
      setIsPendingNewSend(true);
      setNewSessionError(null);
    } else {
      activeRunsRef.current.set(sessionIdForRequest, runState);
      syncActiveRunsState();
      setSessionError(sessionIdForRequest, null);
    }

    const handleStreamEvent = (envelope: ChatStreamEnvelope) => {
      if (!mountedRef.current) return;
      const targetRun = activeRunsRef.current.get(envelope.sessionId);
      if (!targetRun || targetRun.runId !== envelope.runId) return;

      switch (envelope.type) {
        case "thinking_delta":
          setTranscripts((prev) => {
            const current = prev[envelope.sessionId];
            if (!current) return prev;
            return {
              ...prev,
              [envelope.sessionId]: {
                ...current,
                messages: current.messages.map((item) =>
                  item.id === assistantMessageId ? { ...item, isThinking: true } : item,
                ),
              },
            };
          });
          break;
        case "text_delta":
          setTranscripts((prev) => {
            const current = prev[envelope.sessionId];
            if (!current) return prev;
            return {
              ...prev,
              [envelope.sessionId]: {
                ...current,
                messages: current.messages.map((item) =>
                  item.id === assistantMessageId
                    ? { ...item, content: item.content + envelope.delta, isThinking: false }
                    : item,
                ),
              },
            };
          });
          break;
        case "run_finished": {
          const terminalError =
            envelope.outcome === "failed"
              ? (envelope.error ?? {
                  code: "INTERNAL_ERROR" as const,
                  message: "生成失败，请重试",
                  retryable: false,
                })
              : undefined;

          setTranscripts((prev) => {
            const current = prev[envelope.sessionId];
            if (!current) return prev;
            return {
              ...prev,
              [envelope.sessionId]: {
                error: terminalError ?? current.error,
                messages: current.messages.map((item) =>
                  item.id === assistantMessageId
                    ? {
                        ...item,
                        status: envelope.outcome,
                        isThinking: false,
                        usage: envelope.usage,
                        ...(terminalError ? { error: terminalError } : {}),
                      }
                    : item,
                ),
              },
            };
          });

          if (activeRunsRef.current.get(envelope.sessionId) === runState) {
            activeRunsRef.current.delete(envelope.sessionId);
            syncActiveRunsState();
          }
          setSessions((prev) =>
            prev.map((item) =>
              item.id === envelope.sessionId ? { ...item, isActive: false } : item,
            ),
          );
          refreshSessionsList();
          break;
        }
        case "run_started":
        case "step_started":
        case "step_finished":
          break;
      }
    };

    void sendMessage(
      { sessionId: sessionIdForRequest, content },
      {
        signal: controller.signal,
        onAck(ack) {
          if (!mountedRef.current) return;
          runState.runId = ack.runId;
          if (pendingNewRunRef.current === runState) {
            pendingNewRunRef.current = null;
            setIsPendingNewSend(false);
          }
          activeRunsRef.current.set(ack.sessionId, runState);
          loadedSessionIdsRef.current.add(ack.sessionId);
          syncActiveRunsState();

          const now = Date.now();
          listSeqRef.current += 1;
          setSessions((prev) => {
            const existing = prev.find((item) => item.id === ack.sessionId);
            if (existing) {
              return sortSessionsByRecency(
                prev.map((item) =>
                  item.id === ack.sessionId
                    ? { ...item, updatedAtMs: Math.max(item.updatedAtMs, now), isActive: true }
                    : item,
                ),
              );
            }
            const created: SessionSummaryDto = {
              id: ack.sessionId,
              title: deriveTitleFromContent(content),
              ...(runtimeStatus?.model ? { model: runtimeStatus.model } : {}),
              createdAtMs: now,
              updatedAtMs: now,
              isActive: true,
            };
            return sortSessionsByRecency([created, ...prev]);
          });

          setTranscripts((prev) => {
            const existing = prev[ack.sessionId] ?? { messages: [], error: null };
            return {
              ...prev,
              [ack.sessionId]: {
                error: null,
                messages: [
                  ...existing.messages,
                  { id: userMessageId, role: "user", content },
                  {
                    id: assistantMessageId,
                    role: "assistant",
                    content: "",
                    status: "streaming",
                    runId: ack.runId,
                  },
                ],
              },
            };
          });

          if (sessionIdForRequest === null) {
            // 仅在用户仍停留于当前新建会话画面时接管焦点；若发送未决期间已切换至其他会话，新会话在后台安静落盘。
            if (loadSeqRef.current === startViewSeq && activeSessionIdRef.current === null) {
              activeSessionIdRef.current = ack.sessionId;
              setActiveSessionId(ack.sessionId);
              setDrafts((prev) => ({ ...prev, [NEW_SESSION_DRAFT_KEY]: "" }));
            }
          } else {
            setDrafts((prev) => ({ ...prev, [sessionIdForRequest]: "" }));
          }

          if (runState.cancelRequestedBeforeAck) {
            runState.cancelRequestedBeforeAck = false;
            cancelRun({ sessionId: ack.sessionId, runId: ack.runId }).catch((error: unknown) => {
              setSessionError(ack.sessionId, normalizeIpcError(error));
            });
          }
        },
        onEvent: handleStreamEvent,
      },
    ).catch((error: unknown) => {
      if (!mountedRef.current) return;
      const normalized = normalizeIpcError(error);
      if (sessionIdForRequest === null) {
        if (pendingNewRunRef.current === runState) {
          pendingNewRunRef.current = null;
          setIsPendingNewSend(false);
        }
        setNewSessionError(normalized);
      } else {
        if (activeRunsRef.current.get(sessionIdForRequest) === runState) {
          activeRunsRef.current.delete(sessionIdForRequest);
          syncActiveRunsState();
        }
        setSessionError(sessionIdForRequest, normalized);
      }
    });
  }

  const effectivePlatform: Platform | null = runtimeStatus
    ? runtimeStatus.platform
    : isDesktop && runtimeError
      ? detectFallbackPlatform()
      : null;

  const currentTranscript = activeSessionId ? transcripts[activeSessionId] : undefined;
  const currentMessages = currentTranscript?.messages ?? [];
  const currentChatError = activeSessionId ? (currentTranscript?.error ?? null) : newSessionError;
  const currentDraft = drafts[activeSessionId ?? NEW_SESSION_DRAFT_KEY] ?? "";
  const currentSessionSummary = activeSessionId
    ? sessions.find((item) => item.id === activeSessionId)
    : undefined;
  const sessionTitle = currentSessionSummary?.title ?? deriveSessionTitle(currentMessages);
  const headerTitle = view === "settings" ? "设置" : sessionTitle;
  const isCurrentSessionLoading =
    activeSessionId !== null && loadingSessionId === activeSessionId && currentMessages.length === 0;

  return (
    <div className="flex h-screen overflow-hidden bg-surface-canvas text-fg">
      {!sidebarCollapsed && (
        <Sidebar
          platform={effectivePlatform}
          view={view}
          sessions={sessions}
          selectedSessionId={activeSessionId}
          activeSessionIds={activeRunSessionIds}
          sessionsLoading={sessionsLoading}
          sidebarError={sidebarError}
          onCollapse={() => setSidebarCollapsed(true)}
          onNewSession={handleNewSession}
          onSelectSession={handleSelectSession}
          onRenameSession={handleRenameSession}
          onDeleteSession={handleDeleteSession}
          onClearSidebarError={() => setSidebarError(null)}
          onOpenSettings={() => setView("settings")}
        />
      )}
      <div className="relative flex min-w-0 flex-1 flex-col overflow-y-auto bg-surface-canvas">
        <TitleBar
          title={headerTitle}
          platform={effectivePlatform}
          isDesktop={isDesktop}
          sidebarCollapsed={sidebarCollapsed}
          onExpandSidebar={() => setSidebarCollapsed(false)}
          leadingAction={
            view === "settings" ? (
              <Button
                aria-label="返回对话"
                className="h-7 shrink-0 gap-1 px-2"
                onClick={() => setView("chat")}
              >
                <ArrowLeft size={14} strokeWidth={1.6} aria-hidden />
                <span>返回对话</span>
              </Button>
            ) : undefined
          }
        />
        <main className="flex flex-1 flex-col">
          {view === "chat" ? (
            <ChatWorkspace
              isDesktop={isDesktop}
              runtimeStatus={runtimeStatus}
              runtimeLoading={runtimeLoading}
              runtimeError={runtimeError}
              sessionLoading={isCurrentSessionLoading}
              messages={currentMessages}
              draft={currentDraft}
              isStreaming={currentIsStreaming}
              chatError={currentChatError}
              onDraftChange={handleDraftChange}
              onSend={handleSend}
              onStop={handleStop}
              onOpenSettings={() => setView("settings")}
            />
          ) : (
            <SettingsView
              theme={theme}
              onThemeChange={handleThemeChange}
              isDesktop={isDesktop}
              runtimeStatus={runtimeStatus}
              runtimeLoading={runtimeLoading}
              runtimeError={runtimeError}
              onSaveConfig={handleSaveConfig}
              aboutSlot={<AppInfoPanel runtimeAvailable={isDesktop} />}
            />
          )}
        </main>
      </div>
    </div>
  );
}

export function App() {
  if (DesignSpecimen && specimenRequested()) {
    return (
      <Suspense fallback={null}>
        <DesignSpecimen />
      </Suspense>
    );
  }

  return <WorkbenchShell />;
}
