import { FitAddon } from "@xterm/addon-fit";
import type { Terminal } from "@xterm/xterm";
import { act, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { TerminalSessionDto } from "@/types/ipc-terminal";

import { XtermViewport } from "./XtermViewport";

function makeSession(overrides: Partial<TerminalSessionDto> = {}): TerminalSessionDto {
  return {
    terminalId: "term-throttle",
    shellKind: "zsh",
    cwd: "/repo/zach-agent",
    cwdTrust: "verified",
    cols: 80,
    rows: 24,
    commandState: { kind: "idle" },
    alternateScreen: false,
    awaitingInput: false,
    ...overrides,
  };
}

interface MockResizeObserverControl {
  createdCount: number;
  disconnectedCount: number;
  trigger: () => void;
  restore: () => void;
}

function installMockResizeObserver(): MockResizeObserverControl {
  const original = globalThis.ResizeObserver;
  let lastCallback: ResizeObserverCallback | null = null;
  let createdCount = 0;
  let disconnectedCount = 0;

  class MockResizeObserver implements ResizeObserver {
    constructor(callback: ResizeObserverCallback) {
      createdCount += 1;
      lastCallback = callback;
    }

    observe(): void {}
    unobserve(): void {}
    disconnect(): void {
      disconnectedCount += 1;
    }
  }

  globalThis.ResizeObserver = MockResizeObserver;
  return {
    get createdCount() {
      return createdCount;
    },
    get disconnectedCount() {
      return disconnectedCount;
    },
    trigger() {
      lastCallback?.([], {} as ResizeObserver);
    },
    restore() {
      globalThis.ResizeObserver = original;
    },
  };
}

function setHostSize(container: HTMLElement, width: number, height: number): void {
  const host = container.querySelector(".terminal-xterm-host");
  if (!host) throw new Error("未找到 .terminal-xterm-host 容器");
  Object.defineProperty(host, "clientWidth", { value: width, configurable: true });
  Object.defineProperty(host, "clientHeight", { value: height, configurable: true });
}

describe("XtermViewport：leading + trailing 节流与 ResizeObserver 生命周期（H-059）", () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("持续拖拽 resize 期间按 80ms 周期同步最新尺寸并在结束后补齐尾缘对齐，且 viewportRect 变更不重建 ResizeObserver", () => {
    vi.useFakeTimers();
    const ro = installMockResizeObserver();
    let attachedTerm: Terminal | null = null;
    let targetSize = { cols: 80, rows: 24 };

    const origActivate = FitAddon.prototype.activate;
    vi.spyOn(FitAddon.prototype, "activate").mockImplementation(function (
      this: FitAddon,
      term: Terminal,
    ) {
      attachedTerm = term;
      origActivate.call(this, term);
    });
    vi.spyOn(FitAddon.prototype, "fit").mockImplementation(() => {
      attachedTerm?.resize(targetSize.cols, targetSize.rows);
    });

    const onAttach = vi.fn().mockResolvedValue({
      terminalId: "term-throttle",
      seq: 1,
      cols: 80,
      rows: 24,
      replayAnsi: "",
    });
    const onResizeFirst = vi.fn().mockResolvedValue(undefined);
    const onResizeSecond = vi.fn().mockResolvedValue(undefined);
    const session = makeSession();

    try {
      const { container, rerender } = render(
        <XtermViewport
          session={session}
          platform="windows"
          active
          viewportRect={{ width: 480, height: 600 }}
          clearSignal={0}
          onAttach={onAttach}
          onWriteInput={vi.fn().mockResolvedValue(undefined)}
          onResize={onResizeFirst}
        />,
      );
      setHostSize(container, 480, 600);
      expect(ro.createdCount).toBe(1);
      expect(ro.disconnectedCount).toBe(0);
      expect(onResizeFirst).not.toHaveBeenCalled();

      // t = 0ms：首次尺寸变更立即触发 leading 同步。
      targetSize = { cols: 90, rows: 24 };
      act(() => {
        ro.trigger();
      });
      expect(onResizeFirst).toHaveBeenCalledTimes(1);
      expect(onResizeFirst).toHaveBeenLastCalledWith("term-throttle", 90, 24);

      // t = 20ms / 40ms / 60ms：持续拖拽通过 ResizeObserver 与 viewportRect 交替触发，
      // 不得重置节流定时器，也不得卸载重建 ResizeObserver。
      act(() => {
        vi.advanceTimersByTime(20);
        targetSize = { cols: 95, rows: 24 };
        ro.trigger();
      });
      expect(onResizeFirst).toHaveBeenCalledTimes(1);

      act(() => {
        vi.advanceTimersByTime(20);
        targetSize = { cols: 100, rows: 25 };
      });
      rerender(
        <XtermViewport
          session={session}
          platform="windows"
          active
          viewportRect={{ width: 520, height: 620 }}
          clearSignal={0}
          onAttach={onAttach}
          onWriteInput={vi.fn().mockResolvedValue(undefined)}
          onResize={onResizeFirst}
        />,
      );
      expect(ro.createdCount).toBe(1);
      expect(ro.disconnectedCount).toBe(0);
      expect(onResizeFirst).toHaveBeenCalledTimes(1);

      act(() => {
        vi.advanceTimersByTime(20);
        targetSize = { cols: 105, rows: 26 };
        ro.trigger();
      });
      expect(onResizeFirst).toHaveBeenCalledTimes(1);

      // t = 80ms：第一个 80ms 节流窗口准时到期，立即以最新 105x26 同步（证明不是 debounce）。
      act(() => {
        vi.advanceTimersByTime(20);
      });
      expect(onResizeFirst).toHaveBeenCalledTimes(2);
      expect(onResizeFirst).toHaveBeenLastCalledWith("term-throttle", 105, 26);

      // t = 100ms 更换 onResize 回调并继续拖拽至 112x28，t = 120ms 停止至 116x29。
      act(() => {
        vi.advanceTimersByTime(20);
        targetSize = { cols: 112, rows: 28 };
      });
      rerender(
        <XtermViewport
          session={session}
          platform="windows"
          active
          viewportRect={{ width: 560, height: 640 }}
          clearSignal={0}
          onAttach={onAttach}
          onWriteInput={vi.fn().mockResolvedValue(undefined)}
          onResize={onResizeSecond}
        />,
      );
      expect(ro.createdCount).toBe(1);
      expect(ro.disconnectedCount).toBe(0);
      expect(onResizeSecond).not.toHaveBeenCalled();

      act(() => {
        vi.advanceTimersByTime(20);
        targetSize = { cols: 116, rows: 29 };
        ro.trigger();
      });
      expect(onResizeSecond).not.toHaveBeenCalled();

      // t = 160ms：拖拽结束后的尾缘对齐定时器到期，使用最新 onResizeSecond 同步最终尺寸 116x29。
      act(() => {
        vi.advanceTimersByTime(40);
      });
      expect(onResizeFirst).toHaveBeenCalledTimes(2);
      expect(onResizeSecond).toHaveBeenCalledTimes(1);
      expect(onResizeSecond).toHaveBeenLastCalledWith("term-throttle", 116, 29);
    } finally {
      ro.restore();
    }
  });

  it("在途尾缘节流未到期时失活或卸载会清理定时器，不再补发过期 onResize", () => {
    vi.useFakeTimers();
    const ro = installMockResizeObserver();
    let attachedTerm: Terminal | null = null;
    let targetSize = { cols: 80, rows: 24 };

    const origActivate = FitAddon.prototype.activate;
    vi.spyOn(FitAddon.prototype, "activate").mockImplementation(function (
      this: FitAddon,
      term: Terminal,
    ) {
      attachedTerm = term;
      origActivate.call(this, term);
    });
    vi.spyOn(FitAddon.prototype, "fit").mockImplementation(() => {
      attachedTerm?.resize(targetSize.cols, targetSize.rows);
    });

    const onResize = vi.fn().mockResolvedValue(undefined);
    const session = makeSession();

    try {
      const { container, rerender, unmount } = render(
        <XtermViewport
          session={session}
          platform="windows"
          active
          viewportRect={{ width: 480, height: 600 }}
          clearSignal={0}
          onAttach={vi.fn().mockResolvedValue({
            terminalId: "term-throttle",
            seq: 1,
            cols: 80,
            rows: 24,
            replayAnsi: "",
          })}
          onWriteInput={vi.fn().mockResolvedValue(undefined)}
          onResize={onResize}
        />,
      );
      setHostSize(container, 480, 600);

      // 触发一次 leading 同步后立即再变更尺寸排入尾缘定时器。
      targetSize = { cols: 92, rows: 24 };
      act(() => {
        ro.trigger();
      });
      expect(onResize).toHaveBeenCalledTimes(1);

      act(() => {
        vi.advanceTimersByTime(20);
        targetSize = { cols: 98, rows: 25 };
        ro.trigger();
      });

      // 切至非活跃态：清理尾缘定时器并断开 observer，推进时间不再发出 onResize。
      rerender(
        <XtermViewport
          session={session}
          platform="windows"
          active={false}
          viewportRect={{ width: 480, height: 600 }}
          clearSignal={0}
          onAttach={vi.fn().mockResolvedValue({
            terminalId: "term-throttle",
            seq: 1,
            cols: 80,
            rows: 24,
            replayAnsi: "",
          })}
          onWriteInput={vi.fn().mockResolvedValue(undefined)}
          onResize={onResize}
        />,
      );
      expect(ro.disconnectedCount).toBe(1);

      act(() => {
        vi.advanceTimersByTime(200);
      });
      expect(onResize).toHaveBeenCalledTimes(1);

      unmount();
    } finally {
      ro.restore();
    }
  });
});
