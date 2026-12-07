import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from "react";

import { AppInfoPanel } from "@/features/app-info/AppInfoPanel";
import { ChatWorkspace } from "@/features/chat/ChatWorkspace";
import { createFrameBatcher, type FrameBatcher } from "@/features/chat/frame-batcher";
import {
  applyStepEvent,
  closeRunningSteps,
  joinStepTexts,
  mergeTerminalSteps,
  stripLiveOutput,
  sumStepUsages,
} from "@/features/chat/trace-steps";
import { SettingsView } from "@/features/settings/SettingsView";
import { Sidebar } from "@/features/window-chrome/Sidebar";
import { TitleBar } from "@/features/window-chrome/TitleBar";
import { useStickToBottom } from "@/lib/ui/use-stick-to-bottom";
import {
  applyThemePreference,
  readThemePreference,
  saveThemePreference,
  type ThemePreference,
} from "@/lib/theme";
import {
  cancelRun,
  deleteProviderProfile,
  deleteSession,
  getRuntimeStatus,
  getSecurityPolicy,
  getSessionDetail,
  listSessions,
  normalizeIpcError,
  pickWorkspaceDirectory,
  renameSession,
  resolveApproval,
  saveProviderProfile,
  saveSecurityPolicy,
  sendMessage,
  setActiveModel,
  setMaxSteps,
  setModelReasoningEffort,
  setSessionWorkspace,
  syncProviderModels,
} from "@/services/chat";
import { isTauriDesktop } from "@/services/window";
import type {
  ChatStreamEnvelope,
  RunFinishedOutcome,
  SessionSummaryDto,
  TraceStepDto,
} from "@/types/ipc-chat";
import type { ApprovalDecision, IpcError, Platform } from "@/types/ipc-common";
import type { SaveSecurityPolicyInput, SecurityPolicyDto } from "@/types/ipc-policy";
import type {
  ReasoningEffort,
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SyncProviderModelsInput,
  SyncProviderModelsResult,
} from "@/types/ipc-provider";
import type { ApprovalCardItem, ChatMessage, TimelineStep } from "@/types/ui-chat";
import type { SettingsTabId, WorkbenchView } from "@/types/ui-navigation";

// 生产构建里 import.meta.env.DEV 被替换成 false，整个三元连同动态 import 一起作为死代码删除，
// 样板页不会进 dist。静态 import 能否被摇树取决于模块副作用判断，不可靠（T-006 设计要点）。
const DesignSpecimen = import.meta.env.DEV
  ? lazy(() => import("@/features/design-specimen/DesignSpecimen").then((m) => ({ default: m.DesignSpecimen })))
  : null;

const NEW_SESSION_DRAFT_KEY = "__new__";
const SESSION_TITLE_MAX_CHARS = 48;
const EMPTY_APPROVALS: readonly ApprovalCardItem[] = [];

function clearApprovalError(card: ApprovalCardItem): ApprovalCardItem {
  if (!("error" in card)) return card;
  const next: ApprovalCardItem = { ...card };
  delete next.error;
  return next;
}

interface SessionTranscriptState {
  messages: ChatMessage[];
  error: IpcError | null;
}

type ToolOutputDeltaEnvelope = Extract<ChatStreamEnvelope, { type: "tool_output_delta" }>;

interface SessionRunState {
  runId: string | null;
  assistantMessageId: string;
  userMessage: ChatMessage;
  expectedUserCount: number;
  streamedText: string;
  // 本轮实时归并的步骤时间轴（含视图层 liveOutput）；与转录状态同步，并在 run_finished 时随终态快照保留。
  steps: TimelineStep[];
  deltaBatcher: FrameBatcher<ToolOutputDeltaEnvelope>;
  controller: AbortController;
  cancelRequestedBeforeAck: boolean;
}

// 暂存本进程内刚结束且尚未写入 Schema v1 表的非 completed 终态（failed / cancelled / max_steps_exceeded），
// 切回后台已结束会话重新拉取 get_session_detail 时保留错误与终态，避免被 SQLite 静态 completed 覆盖。
interface SessionTerminalSnapshot {
  outcome: RunFinishedOutcome;
  error?: IpcError;
  assistantMessageId: string;
  userMessage: ChatMessage;
  expectedUserCount: number;
  content: string;
  runId: string;
  steps: TraceStepDto[];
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

function mergeDetailWithTerminal(
  detailMessages: readonly ChatMessage[],
  terminal: SessionTerminalSnapshot | undefined,
): ChatMessage[] {
  const merged = detailMessages.map((item) => ({ ...item }));
  if (!terminal) return merged;

  const diskUserCount = merged.filter((item) => item.role === "user").length;
  if (diskUserCount < terminal.expectedUserCount) {
    // 若报错发生在用户消息尚未落库前，补齐本轮提问与终态助手占位，绝不误改上一轮已完成回复的状态。
    const fallbackContent = joinStepTexts(terminal.steps) || terminal.content;
    const fallbackUsage = sumStepUsages(terminal.steps);
    merged.push(terminal.userMessage);
    merged.push({
      id: terminal.assistantMessageId,
      role: "assistant",
      content: fallbackContent,
      status: terminal.outcome,
      runId: terminal.runId,
      ...(fallbackUsage !== undefined ? { usage: fallbackUsage } : {}),
      ...(terminal.error ? { error: terminal.error } : {}),
      ...(terminal.steps.length > 0 ? { steps: terminal.steps } : {}),
    });
    return merged;
  }

  const last = merged[merged.length - 1];
  if (last && last.role === "assistant") {
    const mergedSteps = mergeTerminalSteps(last.steps ?? [], terminal.steps);
    const mergedContent = joinStepTexts(mergedSteps) || last.content || terminal.content;
    const diskUsageCount = (last.steps ?? []).filter((step) => step.usage !== undefined).length;
    const mergedUsageCount = mergedSteps.filter((step) => step.usage !== undefined).length;
    const mergedUsage =
      mergedUsageCount > diskUsageCount ? sumStepUsages(mergedSteps) : last.usage;
    merged[merged.length - 1] = {
      ...last,
      content: mergedContent,
      status: terminal.outcome,
      runId: terminal.runId,
      ...(mergedUsage !== undefined ? { usage: mergedUsage } : {}),
      ...(mergedSteps.length > 0 ? { steps: mergedSteps } : {}),
      ...(terminal.error ? { error: terminal.error } : {}),
    };
    return merged;
  }

  // 出错或取消发生在任何助手正文落盘之前时，project_session_detail 会略过空助手回合；补齐终态占位保留反馈与已收增量。
  const fallbackContent = joinStepTexts(terminal.steps) || terminal.content;
  const fallbackUsage = sumStepUsages(terminal.steps);
  merged.push({
    id: terminal.assistantMessageId,
    role: "assistant",
    content: fallbackContent,
    status: terminal.outcome,
    runId: terminal.runId,
    ...(fallbackUsage !== undefined ? { usage: fallbackUsage } : {}),
    ...(terminal.error ? { error: terminal.error } : {}),
    ...(terminal.steps.length > 0 ? { steps: terminal.steps } : {}),
  });
  return merged;
}

function WorkbenchShell() {
  const [isDesktop] = useState<boolean>(() => isTauriDesktop());
  const [theme, setTheme] = useState<ThemePreference>(() => readThemePreference());
  const [view, setView] = useState<WorkbenchView>("chat");
  const [settingsTab, setSettingsTab] = useState<SettingsTabId>("general");
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);

  const [runtimeStatus, setRuntimeStatus] = useState<RuntimeStatusDto | null>(null);
  const [runtimeLoading, setRuntimeLoading] = useState(isDesktop);
  const [runtimeError, setRuntimeError] = useState<IpcError | null>(null);

  const [securityPolicy, setSecurityPolicy] = useState<SecurityPolicyDto | null>(null);
  const [securityPolicyLoading, setSecurityPolicyLoading] = useState(isDesktop);
  const [securityPolicyError, setSecurityPolicyError] = useState<IpcError | null>(null);

  // 多会话列表、各会话独立转录与后台流均由顶层常驻持有：切换会话或切入设置均不中断后台运行（ADR-0011 第 5 节）。
  const [sessions, setSessions] = useState<SessionSummaryDto[]>([]);
  const [sessionsLoading, setSessionsLoading] = useState(isDesktop);
  const [sidebarError, setSidebarError] = useState<IpcError | null>(null);

  const [activeSessionId, setActiveSessionId] = useState<string | null>(null);
  // 每次进入全新空白会话递增值，解耦“当前空白会话”与后台尚未返回 ack 的旧新建请求。
  const [newSessionViewId, setNewSessionViewId] = useState(0);
  const [loadingSessionId, setLoadingSessionId] = useState<string | null>(null);
  const [transcripts, setTranscripts] = useState<Record<string, SessionTranscriptState>>({});
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [newSessionError, setNewSessionError] = useState<IpcError | null>(null);
  const [pendingNewWorkspace, setPendingNewWorkspace] = useState<string | null>(null);
  const [pickedWorkspaces, setPickedWorkspaces] = useState<string[]>([]);
  const [workspaceSaving, setWorkspaceSaving] = useState(false);
  const [workspaceError, setWorkspaceError] = useState<IpcError | null>(null);
  const [approvalsBySession, setApprovalsBySession] = useState<Record<string, ApprovalCardItem[]>>({});
  const [activeRunSessionIds, setActiveRunSessionIds] = useState<ReadonlySet<string>>(() => new Set());
  const [pendingNewViewIds, setPendingNewViewIds] = useState<ReadonlySet<number>>(() => new Set());
  // 对话流贴底跟随：切换会话或进入新的空白会话时重新贴底。
  const {
    scrollRef: chatScrollRef,
    contentRef: chatContentRef,
    pinToBottom: pinChatToBottom,
    isAtBottom: isChatAtBottom,
  } = useStickToBottom(activeSessionId ?? `new:${newSessionViewId}`);

  const mountedRef = useRef(true);
  const activeSessionIdRef = useRef<string | null>(activeSessionId);
  const newSessionViewIdRef = useRef(newSessionViewId);
  const pendingNewWorkspaceRef = useRef<string | null>(pendingNewWorkspace);
  const workspaceSavingRef = useRef(false);
  const activeRunsRef = useRef<Map<string, SessionRunState>>(new Map());
  const pendingNewRunsRef = useRef<Map<number, SessionRunState>>(new Map());
  const loadedSessionIdsRef = useRef<Set<string>>(new Set());
  const lastTerminalRef = useRef<Map<string, SessionTerminalSnapshot>>(new Map());
  const deletedSessionIdsRef = useRef<Set<string>>(new Set());
  const renamedTitlesRef = useRef<Map<string, string>>(new Map());
  const userActedRef = useRef(false);
  const loadSeqRef = useRef(0);
  const listSeqRef = useRef(0);
  const messageSeqRef = useRef(0);

  const syncActiveRunsState = useCallback(() => {
    setActiveRunSessionIds(new Set(activeRunsRef.current.keys()));
  }, []);

  const syncPendingNewState = useCallback(() => {
    setPendingNewViewIds(new Set(pendingNewRunsRef.current.keys()));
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
          list
            .filter((item) => !deletedSessionIdsRef.current.has(item.id))
            .map((item) => ({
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
    const pendingNewRuns = pendingNewRunsRef.current;
    return () => {
      mountedRef.current = false;
      loadSeqRef.current += 1;
      listSeqRef.current += 1;
      for (const run of pendingNewRuns.values()) {
        run.deltaBatcher.cancel();
        run.controller.abort();
      }
      pendingNewRuns.clear();
      for (const run of activeRuns.values()) {
        run.deltaBatcher.cancel();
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
    getSecurityPolicy().then(
      (policy) => {
        if (!active) return;
        setSecurityPolicy(policy);
        setSecurityPolicyError(null);
        setSecurityPolicyLoading(false);
      },
      (error: unknown) => {
        if (!active) return;
        setSecurityPolicyError(normalizeIpcError(error));
        setSecurityPolicyLoading(false);
      },
    );
    return () => {
      active = false;
    };
  }, [isDesktop]);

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

        setSessions((prev) => {
          const byId = new Map<string, SessionSummaryDto>();
          for (const item of list) {
            if (deletedSessionIdsRef.current.has(item.id)) continue;
            const localTitle = renamedTitlesRef.current.get(item.id);
            byId.set(item.id, {
              ...item,
              ...(localTitle !== undefined ? { title: localTitle } : {}),
              isActive: item.isActive || activeRunsRef.current.has(item.id),
            });
          }
          for (const existing of prev) {
            if (deletedSessionIdsRef.current.has(existing.id)) continue;
            const fromDisk = byId.get(existing.id);
            if (!fromDisk) {
              byId.set(existing.id, {
                ...existing,
                isActive: existing.isActive || activeRunsRef.current.has(existing.id),
              });
            } else {
              byId.set(existing.id, {
                ...fromDisk,
                updatedAtMs: Math.max(fromDisk.updatedAtMs, existing.updatedAtMs),
                isActive:
                  fromDisk.isActive || existing.isActive || activeRunsRef.current.has(existing.id),
              });
            }
          }
          return sortSessionsByRecency([...byId.values()]);
        });

        const first = list.find((item) => !deletedSessionIdsRef.current.has(item.id));
        if (!first || userActedRef.current) return;

        const detailSeq = ++loadSeqRef.current;
        setLoadingSessionId(first.id);
        getSessionDetail({ sessionId: first.id }).then(
          (detail) => {
            if (
              cancelled ||
              !mountedRef.current ||
              userActedRef.current ||
              loadSeqRef.current !== detailSeq
            ) {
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
            if (cancelled || !mountedRef.current || loadSeqRef.current !== detailSeq) return;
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
  }, [isDesktop]);

  const handleStop = useCallback(() => {
    const currentSessionId = activeSessionIdRef.current;
    if (currentSessionId === null) {
      const pending = pendingNewRunsRef.current.get(newSessionViewIdRef.current);
      if (pending) {
        pending.cancelRequestedBeforeAck = true;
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

  function handleThemeChange(next: ThemePreference) {
    saveThemePreference(next);
    setTheme(next);
  }

  function applyUpdatedRuntimeStatus(updated: RuntimeStatusDto) {
    setRuntimeStatus(updated);
    setRuntimeError(null);
    const activeProfile = updated.activeProfileId
      ? updated.profiles.find((p) => p.id === updated.activeProfileId)
      : undefined;
    if (activeProfile?.apiKeyConfigured) {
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

  async function handleSaveProfile(input: SaveProviderProfileInput): Promise<void> {
    const updated = await saveProviderProfile(input);
    applyUpdatedRuntimeStatus(updated);
  }

  async function handleDeleteProfile(profileId: string): Promise<void> {
    const updated = await deleteProviderProfile({ profileId });
    applyUpdatedRuntimeStatus(updated);
  }

  async function handleSelectActiveModel(profileId: string, model: string): Promise<void> {
    const updated = await setActiveModel({ profileId, model });
    applyUpdatedRuntimeStatus(updated);
  }

  async function handleSetModelReasoningEffort(
    profileId: string,
    model: string,
    effort: ReasoningEffort | null,
  ): Promise<void> {
    const updated = await setModelReasoningEffort({ profileId, model, effort });
    applyUpdatedRuntimeStatus(updated);
  }

  async function handleSetMaxSteps(maxSteps: number | null): Promise<void> {
    const updated = await setMaxSteps({ maxSteps });
    applyUpdatedRuntimeStatus(updated);
  }

  async function handleSyncModels(
    input: SyncProviderModelsInput,
  ): Promise<SyncProviderModelsResult> {
    return syncProviderModels(input);
  }

  async function handleSaveSecurityPolicy(input: SaveSecurityPolicyInput): Promise<void> {
    const updated = await saveSecurityPolicy(input);
    setSecurityPolicy(updated);
    setSecurityPolicyError(null);
  }

  function handleNewSession() {
    userActedRef.current = true;
    loadSeqRef.current += 1;
    const nextViewId = newSessionViewIdRef.current + 1;
    newSessionViewIdRef.current = nextViewId;
    activeSessionIdRef.current = null;
    pendingNewWorkspaceRef.current = null;
    setActiveSessionId(null);
    setNewSessionViewId(nextViewId);
    setPendingNewWorkspace(null);
    setWorkspaceError(null);
    setLoadingSessionId(null);
    setNewSessionError(null);
    setSidebarError(null);
    setDrafts((prev) => ({ ...prev, [NEW_SESSION_DRAFT_KEY]: "" }));
    setView("chat");
  }

  function handleSelectSession(sessionId: string) {
    userActedRef.current = true;
    setSidebarError(null);
    setWorkspaceError(null);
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
          const terminal = lastTerminalRef.current.get(detail.session.id);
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
          // get_session_detail 返回的持久化消息不含 runId；清理不再对应任何保留消息 runId 的已决/已中止历史审批卡，
          // 防止切回非运行态会话后落入 orphanApprovals 错位堆积在对话末尾。
          setApprovalsBySession((prev) => {
            const existing = prev[detail.session.id];
            if (!existing || existing.length === 0) return prev;
            const remaining = existing.filter(
              (card) =>
                card.status === "pending" ||
                card.status === "submitting" ||
                preservedRunIds.has(card.runId),
            );
            if (remaining.length === existing.length) return prev;
            if (remaining.length === 0) {
              return Object.fromEntries(
                Object.entries(prev).filter(([key]) => key !== detail.session.id),
              );
            }
            return { ...prev, [detail.session.id]: remaining };
          });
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
      renamedTitlesRef.current.set(updated.id, updated.title);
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
      deletedSessionIdsRef.current.add(sessionId);
      renamedTitlesRef.current.delete(sessionId);
      loadedSessionIdsRef.current.delete(sessionId);
      lastTerminalRef.current.delete(sessionId);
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
      setApprovalsBySession((prev) => {
        if (!(sessionId in prev)) return prev;
        return Object.fromEntries(Object.entries(prev).filter(([key]) => key !== sessionId));
      });
      if (activeSessionIdRef.current === sessionId) {
        loadSeqRef.current += 1;
        const nextViewId = newSessionViewIdRef.current + 1;
        newSessionViewIdRef.current = nextViewId;
        activeSessionIdRef.current = null;
        pendingNewWorkspaceRef.current = null;
        setActiveSessionId(null);
        setNewSessionViewId(nextViewId);
        setPendingNewWorkspace(null);
        setWorkspaceError(null);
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

  function rememberWorkspace(path: string) {
    setPickedWorkspaces((prev) => [path, ...prev.filter((item) => item !== path)]);
  }

  async function applyWorkspaceChange(nextPath: string | null): Promise<boolean> {
    if (!isDesktop || workspaceSavingRef.current) return false;
    userActedRef.current = true;
    const targetSessionId = activeSessionIdRef.current;

    if (targetSessionId === null) {
      if (pendingNewRunsRef.current.has(newSessionViewIdRef.current)) return false;
      pendingNewWorkspaceRef.current = nextPath;
      setPendingNewWorkspace(nextPath);
      if (nextPath !== null) {
        rememberWorkspace(nextPath);
      }
      setWorkspaceError(null);
      setNewSessionError((prev) => (prev?.code === "INVALID_WORKSPACE" ? null : prev));
      return true;
    }

    if (activeRunsRef.current.has(targetSessionId)) return false;
    workspaceSavingRef.current = true;
    setWorkspaceSaving(true);
    setWorkspaceError(null);
    try {
      const updated = await setSessionWorkspace({
        sessionId: targetSessionId,
        workspaceRoot: nextPath,
      });
      if (!mountedRef.current) return false;
      if (updated.workspaceRoot) {
        rememberWorkspace(updated.workspaceRoot);
      }
      listSeqRef.current += 1;
      setSessions((prev) =>
        prev.map((item) =>
          item.id === updated.id
            ? { ...updated, isActive: updated.isActive || activeRunsRef.current.has(updated.id) }
            : item,
        ),
      );
      setTranscripts((prev) => {
        const entry = prev[targetSessionId];
        if (!entry || entry.error?.code !== "INVALID_WORKSPACE") return prev;
        return {
          ...prev,
          [targetSessionId]: { ...entry, error: null },
        };
      });
      return true;
    } catch (error: unknown) {
      if (mountedRef.current) {
        const normalized = normalizeIpcError(error);
        if (activeSessionIdRef.current === targetSessionId) {
          setWorkspaceError(normalized);
        }
        setTranscripts((prev) => {
          const entry = prev[targetSessionId];
          if (!entry || entry.error?.code !== "INVALID_WORKSPACE") return prev;
          return {
            ...prev,
            [targetSessionId]: { ...entry, error: normalized },
          };
        });
      }
      return false;
    } finally {
      workspaceSavingRef.current = false;
      if (mountedRef.current) {
        setWorkspaceSaving(false);
      }
    }
  }

  async function handlePickWorkspace(): Promise<boolean> {
    if (!isDesktop || workspaceSavingRef.current) return false;
    setWorkspaceError(null);
    try {
      const selected = await pickWorkspaceDirectory();
      if (!mountedRef.current || selected === null) return false;
      return await applyWorkspaceChange(selected);
    } catch (error: unknown) {
      if (mountedRef.current) {
        setWorkspaceError(normalizeIpcError(error));
      }
      return false;
    }
  }

  async function handleSelectWorkspace(path: string): Promise<boolean> {
    const trimmed = path.trim();
    if (trimmed === "") return false;
    return applyWorkspaceChange(trimmed);
  }

  async function handleClearWorkspace(): Promise<boolean> {
    return applyWorkspaceChange(null);
  }

  function openSettings(tab: SettingsTabId = "general") {
    setSettingsTab(tab);
    setView("settings");
  }

  function handleResolveApproval(item: ApprovalCardItem, decision: ApprovalDecision) {
    if (!isDesktop) return;
    setApprovalsBySession((prev) => {
      const existing = prev[item.sessionId];
      if (!existing) return prev;
      return {
        ...prev,
        [item.sessionId]: existing.map((card) =>
          card.runId === item.runId && card.toolUseId === item.toolUseId && card.status === "pending"
            ? {
                ...clearApprovalError(card),
                status: "submitting" as const,
                submittedDecision: decision,
              }
            : card,
        ),
      };
    });

    void resolveApproval({
      sessionId: item.sessionId,
      runId: item.runId,
      toolUseId: item.toolUseId,
      decision,
    }).then(
      (ack) => {
        if (!mountedRef.current || ack.resolved) return;
        setApprovalsBySession((prev) => {
          const existing = prev[item.sessionId];
          if (!existing) return prev;
          return {
            ...prev,
            [item.sessionId]: existing.map((card) =>
              card.runId === item.runId &&
              card.toolUseId === item.toolUseId &&
              card.status === "submitting"
                ? { ...clearApprovalError(card), status: "aborted" as const }
                : card,
            ),
          };
        });
      },
      (error: unknown) => {
        if (!mountedRef.current) return;
        const normalized = normalizeIpcError(error);
        setApprovalsBySession((prev) => {
          const existing = prev[item.sessionId];
          if (!existing) return prev;
          return {
            ...prev,
            [item.sessionId]: existing.map((card) =>
              card.runId === item.runId &&
              card.toolUseId === item.toolUseId &&
              card.status === "submitting"
                ? { ...card, status: "pending" as const, error: normalized }
                : card,
            ),
          };
        });
      },
    );
  }

  function handleSend() {
    if (!isDesktop || workspaceSavingRef.current) return;
    const sessionIdForRequest = activeSessionIdRef.current;
    const capturedNewViewId = newSessionViewIdRef.current;
    const workspaceForNewSession = sessionIdForRequest === null ? pendingNewWorkspaceRef.current : null;
    const draftKey = sessionIdForRequest ?? NEW_SESSION_DRAFT_KEY;
    const rawDraft = drafts[draftKey] ?? "";
    const content = rawDraft.trim();
    if (content === "") return;

    if (sessionIdForRequest === null) {
      if (pendingNewRunsRef.current.has(capturedNewViewId)) return;
    } else if (activeRunsRef.current.has(sessionIdForRequest)) {
      return;
    }

    userActedRef.current = true;
    // 用户此前即便在翻看历史，发送后也回到底部并恢复跟随，看到自己的消息与本轮回复。
    pinChatToBottom();
    // 无论新会话还是重访旧会话，发送新消息时立即令任何在途 get_session_detail 失效，防止旧快照覆盖新轮次。
    const startViewSeq = ++loadSeqRef.current;
    setLoadingSessionId(null);

    const controller = new AbortController();
    const userMessageId = `msg-${++messageSeqRef.current}`;
    const assistantMessageId = `msg-${++messageSeqRef.current}`;
    const userMessage: ChatMessage = { id: userMessageId, role: "user", content };
    const existingUserCount =
      sessionIdForRequest === null
        ? 0
        : (transcripts[sessionIdForRequest]?.messages.filter((item) => item.role === "user").length ?? 0);
    const deltaBatcher = createFrameBatcher<ToolOutputDeltaEnvelope>((batch) => {
      if (!mountedRef.current || batch.length === 0) return;
      let steps = runState.steps;
      let targetSessionId: string | null = null;
      for (const item of batch) {
        const targetRun = activeRunsRef.current.get(item.sessionId);
        if (!targetRun || targetRun !== runState || targetRun.runId !== item.runId) continue;
        steps = applyStepEvent(steps, item.runId, item);
        targetSessionId = item.sessionId;
      }
      if (targetSessionId === null) return;
      runState.steps = steps;
      const sessionId = targetSessionId;
      setTranscripts((prev) => {
        const current = prev[sessionId];
        if (!current) return prev;
        return {
          ...prev,
          [sessionId]: {
            ...current,
            messages: current.messages.map((item) =>
              item.id === assistantMessageId ? { ...item, steps } : item,
            ),
          },
        };
      });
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
      pendingNewRunsRef.current.set(capturedNewViewId, runState);
      syncPendingNewState();
      setNewSessionError(null);
    } else {
      lastTerminalRef.current.delete(sessionIdForRequest);
      activeRunsRef.current.set(sessionIdForRequest, runState);
      syncActiveRunsState();
      setSessionError(sessionIdForRequest, null);
    }

    const handleStreamEvent = (envelope: ChatStreamEnvelope) => {
      if (!mountedRef.current) return;
      const targetRun = activeRunsRef.current.get(envelope.sessionId);
      if (!targetRun || targetRun.runId !== envelope.runId) return;

      // 高频 tool_output_delta 按帧合并提交；其他事件先同步刷新已排队增量，保证严格事件序（ADR-0015 第 6 节）。
      if (envelope.type === "tool_output_delta") {
        deltaBatcher.push(envelope);
        return;
      }
      deltaBatcher.flush();

      // 步骤相关事件先归并进 runState.steps，再随各分支一并写入转录，避免多次 setState 互相覆盖。
      runState.steps = applyStepEvent(runState.steps, envelope.runId, envelope);
      const syncSteps = () => {
        const steps = runState.steps;
        setTranscripts((prev) => {
          const current = prev[envelope.sessionId];
          if (!current) return prev;
          return {
            ...prev,
            [envelope.sessionId]: {
              ...current,
              messages: current.messages.map((item) =>
                item.id === assistantMessageId ? { ...item, steps } : item,
              ),
            },
          };
        });
      };

      switch (envelope.type) {
        case "thinking_delta": {
          const steps = runState.steps;
          setTranscripts((prev) => {
            const current = prev[envelope.sessionId];
            if (!current) return prev;
            return {
              ...prev,
              [envelope.sessionId]: {
                ...current,
                messages: current.messages.map((item) =>
                  item.id === assistantMessageId ? { ...item, steps, isThinking: true } : item,
                ),
              },
            };
          });
          break;
        }
        case "text_delta": {
          const steps = runState.steps;
          const nextContent = joinStepTexts(steps);
          runState.streamedText = nextContent;
          setTranscripts((prev) => {
            const current = prev[envelope.sessionId];
            if (!current) return prev;
            return {
              ...prev,
              [envelope.sessionId]: {
                ...current,
                messages: current.messages.map((item) =>
                  item.id === assistantMessageId
                    ? { ...item, steps, content: nextContent, isThinking: false }
                    : item,
                ),
              },
            };
          });
          break;
        }
        case "approval_requested":
          setApprovalsBySession((prev) => {
            const existing = prev[envelope.sessionId] ?? [];
            const nextCard: ApprovalCardItem = {
              sessionId: envelope.sessionId,
              runId: envelope.runId,
              stepIndex: envelope.stepIndex,
              toolUseId: envelope.toolUseId,
              toolName: envelope.toolName,
              arguments: envelope.arguments,
              reason: envelope.reason,
              riskLevel: envelope.riskLevel,
              status: "pending",
            };
            const idx = existing.findIndex(
              (card) => card.runId === envelope.runId && card.toolUseId === envelope.toolUseId,
            );
            const updated =
              idx === -1
                ? [...existing, nextCard]
                : existing.map((card, position) => (position === idx ? nextCard : card));
            return { ...prev, [envelope.sessionId]: updated };
          });
          if (runState.steps.length > 0) {
            syncSteps();
          }
          break;
        case "approval_resolved":
          setApprovalsBySession((prev) => {
            const existing = prev[envelope.sessionId];
            if (!existing) return prev;
            const updated = existing.map((card) =>
              card.runId === envelope.runId && card.toolUseId === envelope.toolUseId
                ? {
                    ...clearApprovalError(card),
                    status: envelope.approved ? ("approved" as const) : ("denied" as const),
                    ...(envelope.reason ? { resolvedReason: envelope.reason } : {}),
                  }
                : card,
            );
            return { ...prev, [envelope.sessionId]: updated };
          });
          if (runState.steps.length > 0) {
            syncSteps();
          }
          break;
        case "run_finished": {
          // 取消、失败或任意终态收敛该运行下所有未决审批卡为不可交互已中止态（ADR-0012 第 5 节）。
          setApprovalsBySession((prev) => {
            const existing = prev[envelope.sessionId];
            if (!existing) return prev;
            let changed = false;
            const updated = existing.map((card) => {
              if (
                card.runId === envelope.runId &&
                (card.status === "pending" || card.status === "submitting")
              ) {
                changed = true;
                return { ...clearApprovalError(card), status: "aborted" as const };
              }
              return card;
            });
            return changed ? { ...prev, [envelope.sessionId]: updated } : prev;
          });
          const terminalError =
            envelope.outcome === "failed"
              ? (envelope.error ?? {
                  code: "INTERNAL_ERROR" as const,
                  message: "生成失败，请重试",
                  retryable: false,
                })
              : undefined;
          // 取消/报错路径内核不补发 step_finished，这里统一闭合仍在 running 的步与工具。
          const closedSteps = closeRunningSteps(runState.steps, envelope.outcome, terminalError?.message);
          runState.steps = closedSteps;

          if (envelope.outcome === "completed") {
            lastTerminalRef.current.delete(envelope.sessionId);
          } else {
            lastTerminalRef.current.set(envelope.sessionId, {
              outcome: envelope.outcome,
              assistantMessageId,
              userMessage: runState.userMessage,
              expectedUserCount: runState.expectedUserCount,
              content: runState.streamedText,
              runId: envelope.runId,
              ...(terminalError ? { error: terminalError } : {}),
              // 切回会话后应显示历史投影（不含实时文本），回退快照剥离 liveOutput。
              steps: stripLiveOutput(closedSteps),
            });
          }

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
                        steps: closedSteps,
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
        onAck(ack) {
          if (!mountedRef.current) return;
          runState.runId = ack.runId;
          if (pendingNewRunsRef.current.get(capturedNewViewId) === runState) {
            pendingNewRunsRef.current.delete(capturedNewViewId);
            syncPendingNewState();
          }
          deletedSessionIdsRef.current.delete(ack.sessionId);
          lastTerminalRef.current.delete(ack.sessionId);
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
                    ? {
                        ...item,
                        ...(ack.workspaceRoot !== undefined
                          ? { workspaceRoot: ack.workspaceRoot }
                          : {}),
                        updatedAtMs: Math.max(item.updatedAtMs, now),
                        isActive: true,
                      }
                    : item,
                ),
              );
            }
            const created: SessionSummaryDto = {
              id: ack.sessionId,
              title: deriveTitleFromContent(content),
              ...(runtimeStatus?.activeModel ? { model: runtimeStatus.activeModel } : {}),
              ...(ack.workspaceRoot !== undefined ? { workspaceRoot: ack.workspaceRoot } : {}),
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
            // 仅在用户仍停留于发起该请求的空白新建会话时接管焦点与清草稿；若已切往其他空白或已有会话，新会话安静在后台运行。
            if (
              loadSeqRef.current === startViewSeq &&
              activeSessionIdRef.current === null &&
              newSessionViewIdRef.current === capturedNewViewId
            ) {
              activeSessionIdRef.current = ack.sessionId;
              pendingNewWorkspaceRef.current = null;
              setActiveSessionId(ack.sessionId);
              setPendingNewWorkspace(null);
              setWorkspaceError(null);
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
      deltaBatcher.cancel();
      if (!mountedRef.current) return;
      const normalized = normalizeIpcError(error);
      if (sessionIdForRequest === null) {
        if (pendingNewRunsRef.current.get(capturedNewViewId) === runState) {
          pendingNewRunsRef.current.delete(capturedNewViewId);
          syncPendingNewState();
        }
        if (
          activeSessionIdRef.current === null &&
          newSessionViewIdRef.current === capturedNewViewId
        ) {
          setNewSessionError(normalized);
        } else {
          setSidebarError(normalized);
        }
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
  const currentWorkspaceRoot =
    activeSessionId === null ? pendingNewWorkspace : (currentSessionSummary?.workspaceRoot ?? null);
  const recentWorkspaces = useMemo(() => {
    const seen = new Set<string>();
    const list: string[] = [];
    for (const path of pickedWorkspaces) {
      if (path && !seen.has(path)) {
        seen.add(path);
        list.push(path);
      }
    }
    for (const session of sessions) {
      const root = session.workspaceRoot;
      if (root && !seen.has(root)) {
        seen.add(root);
        list.push(root);
      }
    }
    return list;
  }, [pickedWorkspaces, sessions]);
  const currentApprovals =
    activeSessionId !== null ? (approvalsBySession[activeSessionId] ?? EMPTY_APPROVALS) : EMPTY_APPROVALS;
  const sessionTitle = currentSessionSummary?.title ?? deriveSessionTitle(currentMessages);
  const isCurrentSessionLoading =
    activeSessionId !== null && loadingSessionId === activeSessionId && currentMessages.length === 0;

  if (view === "settings") {
    return (
      <div className="h-screen overflow-hidden bg-surface-canvas text-fg">
        <SettingsView
          theme={theme}
          onThemeChange={handleThemeChange}
          isDesktop={isDesktop}
          platform={effectivePlatform}
          activeTab={settingsTab}
          onTabChange={setSettingsTab}
          onBack={() => setView("chat")}
          renderTopBar={(title) => (
            <TitleBar title={title} platform={effectivePlatform} isDesktop={isDesktop} />
          )}
          runtimeStatus={runtimeStatus}
          runtimeLoading={runtimeLoading}
          runtimeError={runtimeError}
          securityPolicy={securityPolicy}
          securityPolicyLoading={securityPolicyLoading}
          securityPolicyError={securityPolicyError}
          onSaveProfile={handleSaveProfile}
          onDeleteProfile={handleDeleteProfile}
          onSyncModels={handleSyncModels}
          onSelectActiveModel={handleSelectActiveModel}
          onSetMaxSteps={handleSetMaxSteps}
          onSaveSecurityPolicy={handleSaveSecurityPolicy}
          aboutSlot={<AppInfoPanel runtimeAvailable={isDesktop} />}
        />
      </div>
    );
  }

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
          onOpenSettings={() => openSettings("general")}
        />
      )}
      <div
        ref={chatScrollRef}
        className="relative flex min-w-0 flex-1 flex-col overflow-y-auto bg-surface-canvas"
      >
        <TitleBar
          title={sessionTitle}
          platform={effectivePlatform}
          isDesktop={isDesktop}
          sidebarCollapsed={sidebarCollapsed}
          onExpandSidebar={() => setSidebarCollapsed(false)}
        />
        <main ref={chatContentRef} className="flex flex-1 flex-col">
          <ChatWorkspace
            sessionKey={activeSessionId ?? `new:${newSessionViewId}`}
            isDesktop={isDesktop}
            runtimeStatus={runtimeStatus}
            runtimeLoading={runtimeLoading}
            runtimeError={runtimeError}
            sessionLoading={isCurrentSessionLoading}
            messages={currentMessages}
            draft={currentDraft}
            isStreaming={currentIsStreaming}
            chatError={currentChatError}
            workspaceRoot={currentWorkspaceRoot}
            recentWorkspaces={recentWorkspaces}
            workspaceSaving={workspaceSaving}
            workspaceError={workspaceError}
            approvals={currentApprovals}
            onDraftChange={handleDraftChange}
            onSend={handleSend}
            onStop={handleStop}
            onOpenSettings={openSettings}
            onSelectActiveModel={handleSelectActiveModel}
            onSetModelReasoningEffort={handleSetModelReasoningEffort}
            onPickWorkspace={handlePickWorkspace}
            onSelectWorkspace={handleSelectWorkspace}
            onClearWorkspace={handleClearWorkspace}
            onClearWorkspaceError={() => setWorkspaceError(null)}
            onResolveApproval={handleResolveApproval}
            showScrollToBottom={!isChatAtBottom}
            onScrollToBottom={pinChatToBottom}
          />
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
