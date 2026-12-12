import "@xterm/xterm/css/xterm.css";

import { FitAddon } from "@xterm/addon-fit";
import { Terminal } from "@xterm/xterm";
import { useEffect, useLayoutEffect, useRef } from "react";

import type { TerminalAttachOptions } from "@/services/terminal";
import { isRightPaneToggleKey } from "@/shared/workbench-shortcuts";
import type { Platform } from "@/types/ipc-common";
import type {
  TerminalAttachInput,
  TerminalSessionDto,
  TerminalSnapshotDto,
} from "@/types/ipc-terminal";

import {
  installTerminalQueryBlocker,
  sanitizeTerminalUserInput,
  splitTerminalInputChunks,
} from "./terminal-input-filter";
import {
  readTerminalThemeFromCss,
  subscribeTerminalThemeChanges,
  TERMINAL_FONT_FAMILY,
  TERMINAL_FONT_SIZE,
  TERMINAL_LINE_HEIGHT,
} from "./terminal-theme";

const RESIZE_THROTTLE_MS = 80;

export interface TerminalViewportSize {
  width: number;
  height: number;
}

export interface XtermViewportProps {
  session: TerminalSessionDto;
  platform: Platform | null;
  active: boolean;
  viewportRect: TerminalViewportSize | null;
  clearSignal: number;
  onAttach: (
    input: TerminalAttachInput,
    options: TerminalAttachOptions,
  ) => Promise<TerminalSnapshotDto>;
  onWriteInput: (terminalId: string, data: string) => Promise<void>;
  onResize: (terminalId: string, cols: number, rows: number) => Promise<void>;
  onError?: (message: string) => void;
}

interface ViewportLatest {
  terminalId: string;
  platform: Platform | null;
  exited: boolean;
  viewportRect: TerminalViewportSize | null;
  onAttach: XtermViewportProps["onAttach"];
  onWriteInput: XtermViewportProps["onWriteInput"];
  onResize: XtermViewportProps["onResize"];
  onError: XtermViewportProps["onError"];
}

function formatTerminalError(error: unknown, fallback: string): string {
  if (error instanceof Error && error.message.trim().length > 0) {
    return error.message;
  }
  if (typeof error === "object" && error !== null && "message" in error) {
    const message = String((error as { message: unknown }).message).trim();
    if (message.length > 0) return message;
  }
  if (typeof error === "string" && error.trim().length > 0) {
    return error;
  }
  return fallback;
}

/**
 * 单个 PTY 会话的真实 xterm.js 视口（T-090 / ADR-0026 第 3、5 节）：
 * - 消费 terminal_attach 先重放 replayAnsi 再接续增量数据与退出提示；
 * - 拦截自动查询响应，仅透传真实用户输入与控制键；
 * - 原生 DOM 层隔离键盘焦点，避免 Escape / Ctrl+C 冒泡触发全局对话停止，同时放行 Ctrl/Cmd+J；
 * - 仅在前台可见且容器非零时通过 FitAddon 与 ResizeObserver 节流同步 cols/rows。
 */
export function XtermViewport({
  session,
  platform,
  active,
  viewportRect,
  clearSignal,
  onAttach,
  onWriteInput,
  onResize,
  onError,
}: XtermViewportProps) {
  const hostRef = useRef<HTMLDivElement | null>(null);
  const termRef = useRef<Terminal | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const syncedSizeRef = useRef<{ cols: number; rows: number }>({
    cols: session.cols,
    rows: session.rows,
  });
  const scheduleFitRef = useRef<(() => void) | null>(null);
  const lastClearRef = useRef(clearSignal);
  const latestRef = useRef<ViewportLatest>({
    terminalId: session.terminalId,
    platform,
    exited: session.commandState.kind === "exited",
    viewportRect,
    onAttach,
    onWriteInput,
    onResize,
    onError,
  });

  useLayoutEffect(() => {
    latestRef.current = {
      terminalId: session.terminalId,
      platform,
      exited:
        latestRef.current.terminalId === session.terminalId
          ? latestRef.current.exited || session.commandState.kind === "exited"
          : session.commandState.kind === "exited",
      viewportRect,
      onAttach,
      onWriteInput,
      onResize,
      onError,
    };
  });

  // 创建并挂载唯一 xterm 实例，生命周期与 terminalId 绑定（切标签/切设置页保持挂载不重连）。
  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;

    const terminalId = session.terminalId;
    syncedSizeRef.current = { cols: session.cols, rows: session.rows };
    const term = new Terminal({
      cols: Math.max(2, session.cols || 80),
      rows: Math.max(1, session.rows || 24),
      fontFamily: TERMINAL_FONT_FAMILY,
      fontSize: TERMINAL_FONT_SIZE,
      lineHeight: TERMINAL_LINE_HEIGHT,
      cursorBlink: true,
      cursorStyle: "bar",
      cursorInactiveStyle: "outline",
      scrollback: 4000,
      allowProposedApi: false,
      convertEol: false,
      theme: readTerminalThemeFromCss(),
      // OSC 8 超链接默认禁用，防止 xterm 默认回退调用浏览器 confirm 或越权打开 file://（ADR-0026 第 3 节）。
      linkHandler: { activate: () => undefined },
    });

    const fitAddon = new FitAddon();
    term.loadAddon(fitAddon);
    const queryDisposables = installTerminalQueryBlocker(term.parser);

    term.attachCustomKeyEventHandler((event) => {
      if (isRightPaneToggleKey(event, latestRef.current.platform)) {
        return false;
      }
      return true;
    });

    try {
      term.open(host);
    } catch {
      // jsdom 等无完整渲染上下文的测试环境保留实例但不阻断生命周期测试。
    }

    termRef.current = term;
    fitRef.current = fitAddon;

    // 原生 DOM 冒泡层拦截非 Ctrl/Cmd+J 按键，确保在到达 window 全局监听器前止步。
    const handleNativeKeyDown = (event: KeyboardEvent) => {
      if (isRightPaneToggleKey(event, latestRef.current.platform)) {
        return;
      }
      event.stopPropagation();
    };
    host.addEventListener("keydown", handleNativeKeyDown);

    const unsubscribeTheme = subscribeTerminalThemeChanges((nextTheme) => {
      term.options.theme = nextTheme;
    });

    const controller = new AbortController();
    let writeChain: Promise<void> = Promise.resolve();

    const dataDisposable = term.onData((raw) => {
      if (controller.signal.aborted || latestRef.current.exited) return;
      const sanitized = sanitizeTerminalUserInput(raw);
      if (sanitized.length === 0) return;
      const chunks = splitTerminalInputChunks(sanitized);
      writeChain = writeChain.then(async () => {
        for (const chunk of chunks) {
          if (controller.signal.aborted || latestRef.current.exited) return;
          try {
            await latestRef.current.onWriteInput(terminalId, chunk);
          } catch (error: unknown) {
            if (controller.signal.aborted || latestRef.current.exited) return;
            latestRef.current.onError?.(formatTerminalError(error, "终端输入写入失败"));
            break;
          }
        }
      });
    });

    let exitNoticePrinted = false;

    void latestRef.current
      .onAttach(
        { terminalId },
        {
          signal: controller.signal,
          onSnapshot: (snapshot) => {
            if (controller.signal.aborted) return;
            syncedSizeRef.current = { cols: snapshot.cols, rows: snapshot.rows };
            term.reset();
            if (snapshot.replayAnsi.length > 0) {
              term.write(snapshot.replayAnsi);
            }
          },
          onEvent: (event) => {
            if (controller.signal.aborted) return;
            if (event.kind === "data") {
              term.write(event.data);
            } else if (event.kind === "exited") {
              latestRef.current.exited = true;
              if (!exitNoticePrinted) {
                exitNoticePrinted = true;
                term.write(`\r\n\x1b[90m[进程已退出，退出码 ${event.exitCode}]\x1b[0m\r\n`);
              }
            }
          },
        },
      )
      .catch((error: unknown) => {
        if (controller.signal.aborted) return;
        latestRef.current.onError?.(formatTerminalError(error, "终端输出流连接失败"));
      });

    return () => {
      controller.abort();
      host.removeEventListener("keydown", handleNativeKeyDown);
      unsubscribeTheme();
      dataDisposable.dispose();
      for (const item of queryDisposables) {
        item.dispose();
      }
      fitRef.current = null;
      termRef.current = null;
      term.dispose();
    };
    // 仅随 terminalId 重建终端实例，其余回调与状态经 latestRef 读取。
    // eslint-disable-next-line react-hooks/exhaustive-deps -- cols/rows 仅作初始尺寸，后续变化由 FitAddon 同步
  }, [session.terminalId]);

  // 清屏命令响应。
  useEffect(() => {
    if (clearSignal === lastClearRef.current) return;
    lastClearRef.current = clearSignal;
    termRef.current?.clear();
  }, [clearSignal]);

  // 仅前台可见且容器具有有效宽高时执行 fit 与 leading + trailing 节流 resize；
  // 仅随 active / terminalId 生命周期建立 ResizeObserver，避免拖拽期间 viewportRect 变化导致反复卸载重建。
  useEffect(() => {
    if (!active) {
      scheduleFitRef.current = null;
      return;
    }
    const host = hostRef.current;
    if (!host) return;

    let trailingTimer: ReturnType<typeof setTimeout> | null = null;
    let lastSyncAt: number | null = null;
    let disposed = false;

    const sendResizeNow = () => {
      if (disposed) return;
      const currentTerm = termRef.current;
      if (!currentTerm || currentTerm.cols <= 0 || currentTerm.rows <= 0) return;
      const latest = syncedSizeRef.current;
      if (currentTerm.cols === latest.cols && currentTerm.rows === latest.rows) return;
      const nextCols = currentTerm.cols;
      const nextRows = currentTerm.rows;
      syncedSizeRef.current = { cols: nextCols, rows: nextRows };
      lastSyncAt = Date.now();
      void latestRef.current.onResize(session.terminalId, nextCols, nextRows).catch(() => {
        // 终端在节流期间已关闭时静默忽略 resize 报错。
      });
    };

    const fitAndSync = () => {
      if (disposed) return;
      const rect = latestRef.current.viewportRect;
      if (rect === null || rect.width <= 0 || rect.height <= 0) return;
      const term = termRef.current;
      const fitAddon = fitRef.current;
      if (!term || !fitAddon) return;
      if (host.clientWidth <= 0 || host.clientHeight <= 0) return;

      try {
        fitAddon.fit();
      } catch {
        return;
      }

      const { cols, rows } = term;
      if (cols <= 0 || rows <= 0) return;
      const prev = syncedSizeRef.current;
      if (cols === prev.cols && rows === prev.rows) return;

      const now = Date.now();
      const elapsed = lastSyncAt === null ? RESIZE_THROTTLE_MS : now - lastSyncAt;
      if (elapsed >= RESIZE_THROTTLE_MS) {
        if (trailingTimer !== null) {
          clearTimeout(trailingTimer);
          trailingTimer = null;
        }
        sendResizeNow();
        return;
      }

      if (trailingTimer === null) {
        const remaining = RESIZE_THROTTLE_MS - elapsed;
        trailingTimer = setTimeout(() => {
          trailingTimer = null;
          sendResizeNow();
        }, remaining);
      }
    };

    scheduleFitRef.current = fitAndSync;
    const rafId = window.requestAnimationFrame(fitAndSync);
    const observer = typeof ResizeObserver !== "undefined" ? new ResizeObserver(fitAndSync) : null;
    observer?.observe(host);

    return () => {
      disposed = true;
      scheduleFitRef.current = null;
      window.cancelAnimationFrame(rafId);
      observer?.disconnect();
      if (trailingTimer !== null) clearTimeout(trailingTimer);
    };
  }, [active, session.terminalId]);

  const viewportWidth = viewportRect?.width ?? 0;
  const viewportHeight = viewportRect?.height ?? 0;
  useEffect(() => {
    if (!active || viewportWidth <= 0 || viewportHeight <= 0) return;
    scheduleFitRef.current?.();
  }, [active, viewportWidth, viewportHeight]);

  return (
    <div
      data-terminal-viewport={session.terminalId}
      data-terminal-active={String(active)}
      className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-terminal-bg py-3 pl-3.5 pr-0 text-terminal-fg"
      onMouseDown={() => {
        termRef.current?.focus();
      }}
    >
      <div
        ref={hostRef}
        className="terminal-xterm-host min-h-0 min-w-0 flex-1 overflow-hidden"
      />
    </div>
  );
}
