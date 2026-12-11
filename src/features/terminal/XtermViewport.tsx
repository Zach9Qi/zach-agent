import "@xterm/xterm/css/xterm.css";

import { FitAddon } from "@xterm/addon-fit";
import { Terminal } from "@xterm/xterm";
import { useEffect, useRef } from "react";

import type { TerminalAttachOptions } from "@/services/terminal";
import type { Platform } from "@/types/ipc-common";
import type {
  TerminalAttachInput,
  TerminalSessionDto,
  TerminalSnapshotDto,
} from "@/types/ipc-terminal";

import {
  installTerminalQueryBlocker,
  isRightPaneToggleKey,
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
  focusSignal?: number;
  onAttach: (
    input: TerminalAttachInput,
    options: TerminalAttachOptions,
  ) => Promise<TerminalSnapshotDto>;
  onWriteInput: (terminalId: string, data: string) => Promise<void>;
  onResize: (terminalId: string, cols: number, rows: number) => Promise<void>;
  onError?: (message: string) => void;
}

interface ViewportCallbacks {
  platform: Platform | null;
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
  focusSignal = 0,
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
  const exitedRef = useRef(session.commandState.kind === "exited");
  const lastClearRef = useRef(clearSignal);
  const lastFocusRef = useRef(0);
  const callbacksRef = useRef<ViewportCallbacks>({
    platform,
    onAttach,
    onWriteInput,
    onResize,
    onError,
  });

  useEffect(() => {
    callbacksRef.current = { platform, onAttach, onWriteInput, onResize, onError };
  });

  useEffect(() => {
    exitedRef.current = session.commandState.kind === "exited";
  }, [session.commandState.kind]);

  // 创建并挂载唯一 xterm 实例，生命周期与 terminalId 绑定（切标签/切设置页保持挂载不重连）。
  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;

    const terminalId = session.terminalId;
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
      if (isRightPaneToggleKey(event, callbacksRef.current.platform)) {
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
      if (isRightPaneToggleKey(event, callbacksRef.current.platform)) {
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
      if (controller.signal.aborted || exitedRef.current) return;
      const sanitized = sanitizeTerminalUserInput(raw);
      if (sanitized.length === 0) return;
      const chunks = splitTerminalInputChunks(sanitized);
      writeChain = writeChain.then(async () => {
        for (const chunk of chunks) {
          if (controller.signal.aborted || exitedRef.current) return;
          try {
            await callbacksRef.current.onWriteInput(terminalId, chunk);
          } catch (error: unknown) {
            if (controller.signal.aborted || exitedRef.current) return;
            callbacksRef.current.onError?.(formatTerminalError(error, "终端输入写入失败"));
            break;
          }
        }
      });
    });

    let exitNoticePrinted = false;

    void callbacksRef.current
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
              exitedRef.current = true;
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
        callbacksRef.current.onError?.(formatTerminalError(error, "终端输出流连接失败"));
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
    // 仅随 terminalId 重建终端实例，其余回调经 callbacksRef 读取。
    // eslint-disable-next-line react-hooks/exhaustive-deps -- cols/rows 仅作初始尺寸，后续变化由 FitAddon 同步
  }, [session.terminalId]);

  // 清屏命令响应。
  useEffect(() => {
    if (clearSignal === lastClearRef.current) return;
    lastClearRef.current = clearSignal;
    termRef.current?.clear();
  }, [clearSignal]);

  // 时间轴「在终端中查看/接管」触发的显式聚焦：仅当本标签切到前台后执行一次 focus，便于人类直接键入；
  // lastFocusRef 在 rAF 真正执行聚焦时更新，避免 StrictMode 首次清理取消 rAF 后吞掉聚焦信号。
  useEffect(() => {
    if (!active || focusSignal <= lastFocusRef.current) return;
    const rafId = window.requestAnimationFrame(() => {
      const term = termRef.current;
      if (!term) return;
      lastFocusRef.current = focusSignal;
      term.focus();
    });
    return () => {
      window.cancelAnimationFrame(rafId);
    };
  }, [active, focusSignal]);

  // 仅前台可见且容器具有有效宽高时执行 fit 与节流 resize。
  useEffect(() => {
    if (!active || viewportRect === null || viewportRect.width <= 0 || viewportRect.height <= 0) {
      return;
    }
    const host = hostRef.current;
    if (!host) return;

    let timer: ReturnType<typeof setTimeout> | null = null;
    let disposed = false;

    const fitAndSync = () => {
      if (disposed) return;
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

      if (timer !== null) clearTimeout(timer);
      timer = setTimeout(() => {
        timer = null;
        if (disposed) return;
        const currentTerm = termRef.current;
        if (!currentTerm || currentTerm.cols <= 0 || currentTerm.rows <= 0) return;
        const latest = syncedSizeRef.current;
        if (currentTerm.cols === latest.cols && currentTerm.rows === latest.rows) return;
        const nextCols = currentTerm.cols;
        const nextRows = currentTerm.rows;
        syncedSizeRef.current = { cols: nextCols, rows: nextRows };
        void callbacksRef.current.onResize(session.terminalId, nextCols, nextRows).catch(() => {
          // 终端在节流期间已关闭时静默忽略 resize 报错。
        });
      }, RESIZE_THROTTLE_MS);
    };

    const rafId = window.requestAnimationFrame(fitAndSync);
    const observer = typeof ResizeObserver !== "undefined" ? new ResizeObserver(fitAndSync) : null;
    observer?.observe(host);

    return () => {
      disposed = true;
      window.cancelAnimationFrame(rafId);
      observer?.disconnect();
      if (timer !== null) clearTimeout(timer);
    };
  }, [active, session.terminalId, viewportRect]);

  return (
    <div
      data-terminal-viewport={session.terminalId}
      data-terminal-role={session.role}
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
