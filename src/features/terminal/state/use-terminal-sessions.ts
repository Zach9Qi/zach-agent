import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { normalizeIpcError } from "@/services/ipc-error";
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

import {
  applyTerminalRegistryEvent,
  estimateInitialTerminalSize,
  hasActiveTerminalActivity,
  resolveActiveTerminalId,
} from "../terminal-view-model";
import type { TerminalPaneActions, TerminalPaneState } from "../TerminalPane";

export interface UseTerminalSessionsOptions {
  isDesktop: boolean;
  currentWorkspaceRoot: string | null;
  /** 仅当真实终端模块处于右栏展开前台时允许边沿自动创建首个全局用户终端。 */
  terminalPaneForeground: boolean;
  /** 读取当前右栏视口尺寸以估算新终端初始行列数，未度量时回退后端默认值。 */
  getViewportRect?: () => { width: number; height: number } | null;
}

/**
 * 顶层内置全局用户终端状态编排 hook（T-090 / T-094 / ADR-0026）：
 * - 桌面态挂载消费 terminal_watch_status 维护全部人类交互终端列表与顶栏呼吸点；
 * - 终端跨对话会话全局可见，切换/删除/回退会话均保持标签与选中态不断开；
 * - 冷启动右栏收起时不主动创建终端，仅首次从收起展开且全局为空时自动创建首个终端（初始 cwd 跟随当前工作区）；
 * - 浏览器预览态（!isDesktop）零 IPC 调用。
 */
export function useTerminalSessions({
  isDesktop,
  currentWorkspaceRoot,
  terminalPaneForeground,
  getViewportRect,
}: UseTerminalSessionsOptions) {
  const [terminals, setTerminals] = useState<TerminalSessionDto[]>([]);
  const [statusReady, setStatusReady] = useState(false);
  const [selectedTerminalId, setSelectedTerminalId] = useState<string | null>(null);
  const [clearSignals, setClearSignals] = useState<Record<string, number>>({});
  const [creating, setCreating] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const mountedRef = useRef(true);
  const creatingRef = useRef(false);
  const wasForegroundRef = useRef(false);
  const pendingAutoCreateRef = useRef(false);
  const workspaceRootRef = useRef(currentWorkspaceRoot);
  const getViewportRectRef = useRef(getViewportRect);

  useEffect(() => {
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
        setTerminals(initial);
        setStatusReady(true);
      },
      onEvent: (event) => {
        if (controller.signal.aborted || !mountedRef.current) return;
        setTerminals((prev) => applyTerminalRegistryEvent(prev, event));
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

  const activeTerminalId = resolveActiveTerminalId(terminals, selectedTerminalId);
  const hasActivity = hasActiveTerminalActivity(terminals);

  const selectTerminal = useCallback((terminalId: string) => {
    setSelectedTerminalId(terminalId);
  }, []);

  const createTerminalSession = useCallback(async () => {
    if (!isDesktop || creatingRef.current) return;
    creatingRef.current = true;
    setCreating(true);
    setError(null);
    const initialSize = estimateInitialTerminalSize(getViewportRectRef.current?.());
    try {
      const created = await createTerminal({
        cwd: workspaceRootRef.current,
        ...(initialSize ?? {}),
      });
      if (!mountedRef.current) return;
      setTerminals((prev) =>
        applyTerminalRegistryEvent(prev, { kind: "created", session: created }),
      );
      setSelectedTerminalId(created.terminalId);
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
        setTerminals((prev) =>
          applyTerminalRegistryEvent(prev, { kind: "closed", terminalId }),
        );
        setClearSignals((prev) => {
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
      const sessions = await listTerminalSessions();
      if (!mountedRef.current) return;
      setTerminals(sessions);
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

  // 边沿检测：每次终端面板从未展开切入前台时标记允许自动启动首个全局终端；
  // 若初始状态快照就绪且全局为空，则自动启动一次；手动关闭最后一个标签时不自动重建。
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
    if (terminals.length === 0 && !creatingRef.current && error === null) {
      void createTerminalSession();
    }
  }, [createTerminalSession, error, isDesktop, statusReady, terminalPaneForeground, terminals.length]);

  const paneState = useMemo<TerminalPaneState>(
    () => ({
      terminals,
      activeTerminalId,
      clearSignals,
      creating,
      error,
    }),
    [activeTerminalId, clearSignals, creating, error, terminals],
  );

  const paneActions = useMemo<TerminalPaneActions>(
    () => ({
      onCreate: () => void createTerminalSession(),
      onDismissError: dismissError,
      onRefresh: () => void refreshTerminals(),
      onAttach: handleAttach,
      onWriteInput: handleWriteInput,
      onResize: handleResize,
      onViewportError: reportViewportError,
    }),
    [
      createTerminalSession,
      dismissError,
      handleAttach,
      handleResize,
      handleWriteInput,
      refreshTerminals,
      reportViewportError,
    ],
  );

  const header = useMemo(
    () => ({
      terminals,
      activeTerminalId,
      creating,
      onSelect: selectTerminal,
      onCreate: () => void createTerminalSession(),
      onClear: clearActiveTerminal,
      onClose: (id: string) => void closeTerminalSession(id),
    }),
    [
      activeTerminalId,
      clearActiveTerminal,
      closeTerminalSession,
      createTerminalSession,
      creating,
      selectTerminal,
      terminals,
    ],
  );

  return {
    hasActivity,
    header,
    paneState,
    paneActions,
  };
}
