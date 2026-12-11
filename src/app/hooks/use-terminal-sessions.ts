import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import {
  applyTerminalRegistryEvent,
  estimateInitialTerminalSize,
  hasActiveTerminalActivity,
  resolveActiveTerminalId,
  selectVisibleTerminals,
} from "@/features/terminal/terminal-view-model";
import { normalizeIpcError } from "@/services/chat";
import {
  attachTerminal,
  closeTerminal,
  createTerminal,
  listTerminalSessions,
  resizeTerminal,
  watchTerminalStatus,
  writeTerminalInput,
  type TerminalAttachOptions,
} from "@/services/terminal";
import type {
  TerminalAttachInput,
  TerminalSessionDto,
  TerminalSnapshotDto,
} from "@/types/ipc-terminal";

export interface UseTerminalSessionsOptions {
  isDesktop: boolean;
  activeSessionId: string | null;
  currentWorkspaceRoot: string | null;
  /** 仅当真实终端模块处于右栏展开前台时允许边沿自动创建首个 User 终端。 */
  terminalPaneForeground: boolean;
  /** 读取当前右栏视口尺寸以估算新终端初始行列数，未度量时回退后端默认值。 */
  getViewportRect?: () => { width: number; height: number } | null;
}

const GLOBAL_SCOPE_KEY = "__global__";

/**
 * 顶层内置终端状态编排 hook（T-090 / ADR-0026）：
 * - 桌面态挂载消费 terminal_watch_status 维护全量终端列表与顶栏呼吸点；
 * - 按当前会话隔离可见标签视角并记忆每会话选中标签；
 * - 冷启动右栏收起时不主动创建终端，仅首次从收起展开且当前视角为空时自动创建首个 User 终端；
 * - 浏览器预览态（!isDesktop）零 IPC 调用。
 */
export function useTerminalSessions({
  isDesktop,
  activeSessionId,
  currentWorkspaceRoot,
  terminalPaneForeground,
  getViewportRect,
}: UseTerminalSessionsOptions) {
  const [allTerminals, setAllTerminals] = useState<TerminalSessionDto[]>([]);
  const [statusReady, setStatusReady] = useState(false);
  const [selectedByScope, setSelectedByScope] = useState<Record<string, string>>({});
  const [clearSignals, setClearSignals] = useState<Record<string, number>>({});
  const [focusSignals, setFocusSignals] = useState<Record<string, number>>({});
  const [creating, setCreating] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const mountedRef = useRef(true);
  const creatingRef = useRef(false);
  const wasForegroundRef = useRef(false);
  const pendingAutoCreateRef = useRef(false);
  const activeSessionIdRef = useRef(activeSessionId);
  const workspaceRootRef = useRef(currentWorkspaceRoot);
  const getViewportRectRef = useRef(getViewportRect);

  useEffect(() => {
    activeSessionIdRef.current = activeSessionId;
    workspaceRootRef.current = currentWorkspaceRoot;
    getViewportRectRef.current = getViewportRect;
  });

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  // 桌面态挂载即订阅终端注册表状态流，驱动多标签与顶栏 6px 呼吸点。
  useEffect(() => {
    if (!isDesktop) return;
    const controller = new AbortController();
    void watchTerminalStatus({
      signal: controller.signal,
      onSnapshot: (initial) => {
        if (controller.signal.aborted || !mountedRef.current) return;
        setAllTerminals(initial);
        setStatusReady(true);
      },
      onEvent: (event) => {
        if (controller.signal.aborted || !mountedRef.current) return;
        setAllTerminals((prev) => applyTerminalRegistryEvent(prev, event));
      },
    }).catch((err: unknown) => {
      if (controller.signal.aborted || !mountedRef.current) return;
      setStatusReady(true);
      setError(normalizeIpcError(err).message);
    });
    return () => {
      controller.abort();
    };
  }, [isDesktop]);

  const scopeKey = activeSessionId ?? GLOBAL_SCOPE_KEY;
  const visibleTerminals = useMemo(
    () => selectVisibleTerminals(allTerminals, activeSessionId),
    [allTerminals, activeSessionId],
  );
  const visibleTerminalIds = useMemo(
    () => new Set(visibleTerminals.map((item) => item.terminalId)),
    [visibleTerminals],
  );
  const activeTerminalId = resolveActiveTerminalId(
    visibleTerminals,
    selectedByScope[scopeKey] ?? null,
  );
  const hasActivity = hasActiveTerminalActivity(visibleTerminals);

  const selectTerminal = useCallback(
    (terminalId: string) => {
      setSelectedByScope((prev) =>
        prev[scopeKey] === terminalId ? prev : { ...prev, [scopeKey]: terminalId },
      );
    },
    [scopeKey],
  );

  const focusTerminal = useCallback(
    (terminalId: string) => {
      setSelectedByScope((prev) =>
        prev[scopeKey] === terminalId ? prev : { ...prev, [scopeKey]: terminalId },
      );
      setFocusSignals((prev) => ({
        ...prev,
        [terminalId]: (prev[terminalId] ?? 0) + 1,
      }));
    },
    [scopeKey],
  );

  const createTerminalSession = useCallback(async () => {
    if (!isDesktop || creatingRef.current) return;
    creatingRef.current = true;
    setCreating(true);
    setError(null);
    const targetSessionId = activeSessionIdRef.current;
    const targetScopeKey = targetSessionId ?? GLOBAL_SCOPE_KEY;
    const initialSize = estimateInitialTerminalSize(getViewportRectRef.current?.());
    try {
      const created = await createTerminal({
        sessionId: targetSessionId,
        cwd: workspaceRootRef.current,
        ...(initialSize ?? {}),
      });
      if (!mountedRef.current) return;
      setAllTerminals((prev) =>
        applyTerminalRegistryEvent(prev, { kind: "created", session: created }),
      );
      setSelectedByScope((prev) => ({ ...prev, [targetScopeKey]: created.terminalId }));
    } catch (err: unknown) {
      if (!mountedRef.current) return;
      setError(normalizeIpcError(err).message);
    } finally {
      creatingRef.current = false;
      if (mountedRef.current) {
        setCreating(false);
      }
    }
  }, [isDesktop]);

  const closeTerminalSession = useCallback(
    async (terminalId: string) => {
      if (!isDesktop) return;
      setError(null);
      try {
        await closeTerminal({ terminalId });
        if (!mountedRef.current) return;
        setAllTerminals((prev) =>
          applyTerminalRegistryEvent(prev, { kind: "closed", terminalId }),
        );
        setClearSignals((prev) => {
          if (!(terminalId in prev)) return prev;
          return Object.fromEntries(
            Object.entries(prev).filter(([key]) => key !== terminalId),
          );
        });
        setFocusSignals((prev) => {
          if (!(terminalId in prev)) return prev;
          return Object.fromEntries(
            Object.entries(prev).filter(([key]) => key !== terminalId),
          );
        });
      } catch (err: unknown) {
        if (!mountedRef.current) return;
        setError(normalizeIpcError(err).message);
      }
    },
    [isDesktop],
  );

  const clearActiveTerminal = useCallback(() => {
    if (!activeTerminalId) return;
    setClearSignals((prev) => ({
      ...prev,
      [activeTerminalId]: (prev[activeTerminalId] ?? 0) + 1,
    }));
  }, [activeTerminalId]);

  const refreshTerminals = useCallback(async () => {
    if (!isDesktop) return;
    setError(null);
    try {
      const sessions = await listTerminalSessions({ sessionId: null });
      if (!mountedRef.current) return;
      setAllTerminals(sessions);
      setStatusReady(true);
    } catch (err: unknown) {
      if (!mountedRef.current) return;
      setError(normalizeIpcError(err).message);
    }
  }, [isDesktop]);

  const dismissError = useCallback(() => {
    setError(null);
  }, []);

  const reportViewportError = useCallback((message: string) => {
    setError(message);
  }, []);

  const handleAttach = useCallback(
    (input: TerminalAttachInput, options: TerminalAttachOptions): Promise<TerminalSnapshotDto> =>
      attachTerminal(input, options),
    [],
  );

  const handleWriteInput = useCallback(
    (terminalId: string, data: string): Promise<void> =>
      writeTerminalInput({ terminalId, data }),
    [],
  );

  const handleResize = useCallback(
    (terminalId: string, cols: number, rows: number): Promise<void> =>
      resizeTerminal({ terminalId, cols, rows }),
    [],
  );

  // 边沿检测：每次右栏终端面板从未展开切入前台时标记允许自动启动首个 User 终端；
  // 若初始状态快照就绪且当前视角为空，则自动启动一次；手动关闭最后一个标签时不自动重建。
  useEffect(() => {
    if (!isDesktop) return;
    if (terminalPaneForeground && !wasForegroundRef.current) {
      pendingAutoCreateRef.current = true;
    } else if (!terminalPaneForeground) {
      pendingAutoCreateRef.current = false;
    }
    wasForegroundRef.current = terminalPaneForeground;

    if (!terminalPaneForeground || !statusReady || !pendingAutoCreateRef.current) return;
    pendingAutoCreateRef.current = false;
    if (visibleTerminals.length === 0 && !creatingRef.current && error === null) {
      void createTerminalSession();
    }
  }, [createTerminalSession, error, isDesktop, statusReady, terminalPaneForeground, visibleTerminals.length]);

  return {
    allTerminals,
    visibleTerminals,
    visibleTerminalIds,
    activeTerminalId,
    clearSignals,
    focusSignals,
    creating,
    error,
    hasActivity,
    selectTerminal,
    focusTerminal,
    createTerminalSession,
    closeTerminalSession,
    clearActiveTerminal,
    refreshTerminals,
    dismissError,
    reportViewportError,
    handleAttach,
    handleWriteInput,
    handleResize,
  };
}
