import type { SessionSummaryDto } from "@/types/ipc-chat";

import {
  mergeInitialSessionsList,
  type SessionRunState,
  type SessionTerminalSnapshot,
} from "./session-helpers";

export interface RewindGuardToken {
  readonly sessionId: string;
  readonly loadSeq: number;
}

export interface RunSetsSnapshot {
  readonly activeSessionIds: ReadonlySet<string>;
  readonly pendingNewViewIds: ReadonlySet<number>;
}

export interface RunStartTarget {
  readonly sessionIdForRequest: string | null;
  readonly capturedNewViewId: number;
}

export interface RunStartPlan extends RunStartTarget {
  readonly startViewSeq: number;
  readonly userMessageId: string;
  readonly assistantMessageId: string;
}

export type StopTarget =
  | { readonly kind: "pending"; readonly run: SessionRunState }
  | { readonly kind: "active"; readonly sessionId: string; readonly run: SessionRunState };

export interface PromoteRunOnAckParams {
  ackSessionId: string;
  runId: string;
  run: SessionRunState;
  sessionIdForRequest: string | null;
  capturedNewViewId: number;
  startViewSeq: number;
}

export interface PromoteRunOnAckOutcome {
  readonly shouldFocusNewSession: boolean;
  readonly shouldCancelImmediately: boolean;
}

/** 面向 useSessionWorkspace 与 useSessionApprovalMode 的最小权限同步协调端口。 */
export interface WorkspaceCoordPort {
  markUserActed(): void;
  getActiveSessionId(): string | null;
  isCurrentViewRunning(): boolean;
  isActiveSession(sessionId: string): boolean;
}

/** 面向 useSessionRewind 的最小权限同步协调端口。 */
export interface RewindCoordPort {
  captureRewindGuard(): RewindGuardToken | null;
  isRewindGuardValid(token: RewindGuardToken): boolean;
  isActiveSession(sessionId: string): boolean;
}

/** 面向 useSessionCompaction 的最小权限同步协调端口。 */
export interface CompactionCoordPort {
  tryBeginCompaction(sessionId: string): boolean;
  finishCompaction(sessionId: string, committed: boolean): void;
  isSessionCompacting(sessionId: string): boolean;
  isActiveSession(sessionId: string): boolean;
}

/** 面向 useChatSessions 的最小权限同步协调端口。 */
export interface SessionStoreCoordPort {
  invalidateInFlightLoads(): void;
  beginListRefresh(): number;
  isListRefreshCurrent(seq: number): boolean;
  filterAndHydrateSessions(list: readonly SessionSummaryDto[]): SessionSummaryDto[];
  mergeColdStartSessions(
    prev: readonly SessionSummaryDto[],
    diskList: readonly SessionSummaryDto[],
  ): SessionSummaryDto[];
  pickColdStartTarget(
    diskList: readonly SessionSummaryDto[],
  ): { readonly sessionId: string; readonly seq: number } | null;
  commitColdStartDetail(sessionId: string, seq: number): boolean;
  isLoadCurrent(seq: number): boolean;
  beginNewSessionView(): number;
  beginSelectSession(sessionId: string): {
    readonly seq: number;
    readonly reuseInMemoryTranscript: boolean;
  };
  commitSessionDetail(
    sessionId: string,
    seq: number,
  ):
    | { readonly applied: false }
    | {
        readonly applied: true;
        readonly isRunning: boolean;
        readonly terminal: SessionTerminalSnapshot | undefined;
      };
  isSessionRunning(sessionId: string): boolean;
  isSessionCompacting(sessionId: string): boolean;
  isSessionDeleted(sessionId: string): boolean;
  markUserActed(): void;
  recordWorkspacePersisted(sessionId: string): void;
  recordApprovalModePersisted(sessionId: string): void;
  recordPresetPersisted(sessionId: string): void;
  recordSessionRenamed(sessionId: string, title: string): void;
  recordSessionDeleted(sessionId: string): {
    readonly clearedActive: boolean;
    readonly nextNewSessionViewId?: number;
  };
  recordRewindApplied(sessionId: string): void;
}

/** 面向 useChatStreamRunner 的最小权限同步协调端口。 */
export interface StreamRunnerCoordPort {
  subscribeRunSets(listener: (snapshot: RunSetsSnapshot) => void): () => void;
  getStopTarget(): StopTarget | null;
  getSendTarget(): RunStartTarget;
  beginRunAttempt(target: RunStartTarget): RunStartPlan | null;
  registerPendingNewRun(viewId: number, run: SessionRunState): void;
  registerActiveRun(sessionId: string, run: SessionRunState): void;
  promoteRunOnAck(params: PromoteRunOnAckParams): PromoteRunOnAckOutcome;
  matchActiveRun(
    sessionId: string,
    runId: string,
    expectedRun?: SessionRunState,
  ): SessionRunState | null;
  completeRun(
    sessionId: string,
    run: SessionRunState,
    terminal: SessionTerminalSnapshot | null,
  ): void;
  failPendingNewRun(viewId: number, run: SessionRunState): { readonly isStillOnOriginView: boolean };
  failActiveRun(sessionId: string, run: SessionRunState): void;
  abortAllRuns(): void;
}

export interface ChatCoordinator
  extends WorkspaceCoordPort,
    RewindCoordPort,
    CompactionCoordPort,
    SessionStoreCoordPort,
    StreamRunnerCoordPort {
  getActiveRun(sessionId: string): SessionRunState | undefined;
  getTerminalSnapshot(sessionId: string): SessionTerminalSnapshot | undefined;
}

/**
 * 集中封装对话域跨 hook 同步并发协调状态（会话视图序号、列表版本、已加载/删除/重命名集合、
 * 活跃流注册表与进程内终态快照缓存），仅在事件回调与 effect 中调用，消除跨 hook 裸传可变 RefObject。
 */
export function createChatCoordinator(): ChatCoordinator {
  let activeSessionId: string | null = null;
  let newSessionViewId = 0;
  const loadedSessionIds = new Set<string>();
  const deletedSessionIds = new Set<string>();
  const renamedTitles = new Map<string, string>();
  let userActed = false;
  let loadSeq = 0;
  let listSeq = 0;

  const activeRuns = new Map<string, SessionRunState>();
  const pendingNewRuns = new Map<number, SessionRunState>();
  const compactingSessions = new Set<string>();
  const lastTerminal = new Map<string, SessionTerminalSnapshot>();
  let messageSeq = 0;

  const runSetListeners = new Set<(snapshot: RunSetsSnapshot) => void>();

  function notifyRunSets() {
    if (runSetListeners.size === 0) return;
    const snapshot: RunSetsSnapshot = {
      activeSessionIds: new Set(activeRuns.keys()),
      pendingNewViewIds: new Set(pendingNewRuns.keys()),
    };
    for (const listener of runSetListeners) {
      listener(snapshot);
    }
  }

  function invalidateSummarySync(sessionId: string) {
    listSeq += 1;
    if (activeSessionId === sessionId) {
      loadSeq += 1;
    }
  }

  return {
    // ---- 公共查询与标记 ----
    markUserActed() {
      userActed = true;
    },

    getActiveSessionId() {
      return activeSessionId;
    },

    isActiveSession(sessionId: string) {
      return activeSessionId === sessionId;
    },

    isSessionRunning(sessionId: string) {
      return activeRuns.has(sessionId);
    },

    isSessionCompacting(sessionId: string) {
      return compactingSessions.has(sessionId);
    },

    isSessionDeleted(sessionId: string) {
      return deletedSessionIds.has(sessionId);
    },

    isCurrentViewRunning() {
      if (activeSessionId === null) {
        return pendingNewRuns.has(newSessionViewId);
      }
      return activeRuns.has(activeSessionId) || compactingSessions.has(activeSessionId);
    },

    getActiveRun(sessionId: string) {
      return activeRuns.get(sessionId);
    },

    getTerminalSnapshot(sessionId: string) {
      return lastTerminal.get(sessionId);
    },

    // ---- 回退守卫 ----
    captureRewindGuard() {
      const sid = activeSessionId;
      if (!sid || activeRuns.has(sid) || compactingSessions.has(sid)) return null;
      return { sessionId: sid, loadSeq };
    },

    isRewindGuardValid(token: RewindGuardToken) {
      return (
        activeSessionId === token.sessionId &&
        loadSeq === token.loadSeq &&
        !deletedSessionIds.has(token.sessionId) &&
        !activeRuns.has(token.sessionId) &&
        !compactingSessions.has(token.sessionId)
      );
    },

    // ---- 手动压缩独占协调 ----
    tryBeginCompaction(sessionId: string) {
      if (
        deletedSessionIds.has(sessionId) ||
        activeRuns.has(sessionId) ||
        compactingSessions.has(sessionId)
      ) {
        return false;
      }
      userActed = true;
      compactingSessions.add(sessionId);
      return true;
    },

    finishCompaction(sessionId: string, committed: boolean) {
      compactingSessions.delete(sessionId);
      if (committed) {
        if (activeSessionId === sessionId) {
          loadSeq += 1;
        }
        loadedSessionIds.add(sessionId);
      }
    },

    // ---- 会话存储协调 ----
    invalidateInFlightLoads() {
      loadSeq += 1;
      listSeq += 1;
    },

    beginListRefresh() {
      listSeq += 1;
      return listSeq;
    },

    isListRefreshCurrent(seq: number) {
      return listSeq === seq;
    },

    filterAndHydrateSessions(list: readonly SessionSummaryDto[]) {
      return list
        .filter((item) => !deletedSessionIds.has(item.id))
        .map((item) => ({
          ...item,
          isActive: item.isActive || activeRuns.has(item.id),
        }));
    },

    mergeColdStartSessions(
      prev: readonly SessionSummaryDto[],
      diskList: readonly SessionSummaryDto[],
    ) {
      return mergeInitialSessionsList(prev, diskList, deletedSessionIds, renamedTitles, activeRuns);
    },

    pickColdStartTarget(diskList: readonly SessionSummaryDto[]) {
      const first = diskList.find((item) => !deletedSessionIds.has(item.id));
      if (!first || userActed) return null;
      loadSeq += 1;
      return { sessionId: first.id, seq: loadSeq };
    },

    commitColdStartDetail(sessionId: string, seq: number) {
      if (userActed || loadSeq !== seq) return false;
      loadedSessionIds.add(sessionId);
      activeSessionId = sessionId;
      return true;
    },

    isLoadCurrent(seq: number) {
      return loadSeq === seq;
    },

    beginNewSessionView() {
      userActed = true;
      loadSeq += 1;
      newSessionViewId += 1;
      activeSessionId = null;
      return newSessionViewId;
    },

    beginSelectSession(sessionId: string) {
      userActed = true;
      loadSeq += 1;
      activeSessionId = sessionId;
      const reuseInMemoryTranscript = activeRuns.has(sessionId) && loadedSessionIds.has(sessionId);
      return { seq: loadSeq, reuseInMemoryTranscript };
    },

    commitSessionDetail(sessionId: string, seq: number) {
      if (loadSeq !== seq) {
        return { applied: false } as const;
      }
      loadedSessionIds.add(sessionId);
      const isRunning = activeRuns.has(sessionId);
      return {
        applied: true,
        isRunning,
        terminal: isRunning ? undefined : lastTerminal.get(sessionId),
      } as const;
    },

    recordWorkspacePersisted(sessionId: string) {
      invalidateSummarySync(sessionId);
    },

    recordApprovalModePersisted(sessionId: string) {
      invalidateSummarySync(sessionId);
    },

    recordPresetPersisted(sessionId: string) {
      invalidateSummarySync(sessionId);
    },

    recordSessionRenamed(sessionId: string, title: string) {
      listSeq += 1;
      renamedTitles.set(sessionId, title);
    },

    recordSessionDeleted(sessionId: string) {
      listSeq += 1;
      deletedSessionIds.add(sessionId);
      compactingSessions.delete(sessionId);
      renamedTitles.delete(sessionId);
      loadedSessionIds.delete(sessionId);
      lastTerminal.delete(sessionId);

      if (activeSessionId === sessionId) {
        loadSeq += 1;
        newSessionViewId += 1;
        activeSessionId = null;
        return { clearedActive: true, nextNewSessionViewId: newSessionViewId };
      }
      return { clearedActive: false };
    },

    recordRewindApplied(sessionId: string) {
      userActed = true;
      loadSeq += 1;
      listSeq += 1;
      loadedSessionIds.add(sessionId);
      lastTerminal.delete(sessionId);
    },

    // ---- 流式运行协调 ----
    subscribeRunSets(listener: (snapshot: RunSetsSnapshot) => void) {
      runSetListeners.add(listener);
      return () => {
        runSetListeners.delete(listener);
      };
    },

    getStopTarget(): StopTarget | null {
      if (activeSessionId === null) {
        const pending = pendingNewRuns.get(newSessionViewId);
        return pending ? { kind: "pending", run: pending } : null;
      }
      const active = activeRuns.get(activeSessionId);
      return active ? { kind: "active", sessionId: activeSessionId, run: active } : null;
    },

    getSendTarget(): RunStartTarget {
      return {
        sessionIdForRequest: activeSessionId,
        capturedNewViewId: newSessionViewId,
      };
    },

    beginRunAttempt(target: RunStartTarget): RunStartPlan | null {
      if (target.sessionIdForRequest === null) {
        if (pendingNewRuns.has(target.capturedNewViewId)) return null;
      } else if (
        activeRuns.has(target.sessionIdForRequest) ||
        compactingSessions.has(target.sessionIdForRequest)
      ) {
        return null;
      }

      userActed = true;
      loadSeq += 1;
      const startViewSeq = loadSeq;
      const userMessageId = `msg-${++messageSeq}`;
      const assistantMessageId = `msg-${++messageSeq}`;
      return {
        sessionIdForRequest: target.sessionIdForRequest,
        capturedNewViewId: target.capturedNewViewId,
        startViewSeq,
        userMessageId,
        assistantMessageId,
      };
    },

    registerPendingNewRun(viewId: number, run: SessionRunState) {
      pendingNewRuns.set(viewId, run);
      notifyRunSets();
    },

    registerActiveRun(sessionId: string, run: SessionRunState) {
      lastTerminal.delete(sessionId);
      activeRuns.set(sessionId, run);
      notifyRunSets();
    },

    promoteRunOnAck({
      ackSessionId,
      runId,
      run,
      sessionIdForRequest,
      capturedNewViewId,
      startViewSeq,
    }: PromoteRunOnAckParams): PromoteRunOnAckOutcome {
      run.runId = runId;
      if (pendingNewRuns.get(capturedNewViewId) === run) {
        pendingNewRuns.delete(capturedNewViewId);
      }
      deletedSessionIds.delete(ackSessionId);
      lastTerminal.delete(ackSessionId);
      activeRuns.set(ackSessionId, run);
      loadedSessionIds.add(ackSessionId);
      listSeq += 1;

      const shouldFocusNewSession =
        sessionIdForRequest === null &&
        loadSeq === startViewSeq &&
        activeSessionId === null &&
        newSessionViewId === capturedNewViewId;
      if (shouldFocusNewSession) {
        activeSessionId = ackSessionId;
      }

      const shouldCancelImmediately = run.cancelRequestedBeforeAck;
      if (shouldCancelImmediately) {
        run.cancelRequestedBeforeAck = false;
      }

      notifyRunSets();
      return { shouldFocusNewSession, shouldCancelImmediately };
    },

    matchActiveRun(sessionId: string, runId: string, expectedRun?: SessionRunState) {
      const target = activeRuns.get(sessionId);
      if (!target || target.runId !== runId) return null;
      if (expectedRun !== undefined && target !== expectedRun) return null;
      return target;
    },

    completeRun(
      sessionId: string,
      run: SessionRunState,
      terminal: SessionTerminalSnapshot | null,
    ) {
      if (terminal === null) {
        lastTerminal.delete(sessionId);
      } else {
        lastTerminal.set(sessionId, terminal);
      }
      if (activeRuns.get(sessionId) === run) {
        activeRuns.delete(sessionId);
        notifyRunSets();
      }
    },

    failPendingNewRun(viewId: number, run: SessionRunState) {
      if (pendingNewRuns.get(viewId) === run) {
        pendingNewRuns.delete(viewId);
        notifyRunSets();
      }
      return {
        isStillOnOriginView: activeSessionId === null && newSessionViewId === viewId,
      };
    },

    failActiveRun(sessionId: string, run: SessionRunState) {
      if (activeRuns.get(sessionId) === run) {
        activeRuns.delete(sessionId);
        notifyRunSets();
      }
    },

    abortAllRuns() {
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
    },
  };
}
