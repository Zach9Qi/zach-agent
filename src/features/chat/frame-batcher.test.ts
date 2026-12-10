import { afterEach, describe, expect, it, vi } from "vitest";

import { createFrameBatcher, FRAME_BATCHER_FALLBACK_MS } from "./timeline/frame-batcher";

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("createFrameBatcher", () => {
  it("同一帧内推送 500 个增量只触发 1 次刷新且保持顺序", () => {
    const callbacks = new Map<number, FrameRequestCallback>();
    let nextId = 1;
    const rafSpy = vi.spyOn(globalThis, "requestAnimationFrame").mockImplementation((cb) => {
      const id = nextId++;
      callbacks.set(id, cb);
      return id;
    });
    const cancelSpy = vi.spyOn(globalThis, "cancelAnimationFrame").mockImplementation((id) => {
      callbacks.delete(id);
    });

    const flushed: number[][] = [];
    const batcher = createFrameBatcher<number>((items) => flushed.push(items));

    for (let i = 0; i < 500; i += 1) {
      batcher.push(i);
    }

    expect(rafSpy).toHaveBeenCalledTimes(1);
    expect(flushed).toHaveLength(0);

    for (const cb of [...callbacks.values()]) {
      cb(16);
    }

    expect(flushed).toHaveLength(1);
    expect(flushed[0]).toHaveLength(500);
    expect(flushed[0]?.[0]).toBe(0);
    expect(flushed[0]?.[499]).toBe(499);
    expect(cancelSpy).not.toHaveBeenCalled();
  });

  it("run_finished 前调用 flush 立即同步交付并取消已排队帧回调", () => {
    const callbacks = new Map<number, FrameRequestCallback>();
    let nextId = 1;
    vi.spyOn(globalThis, "requestAnimationFrame").mockImplementation((cb) => {
      const id = nextId++;
      callbacks.set(id, cb);
      return id;
    });
    const cancelSpy = vi.spyOn(globalThis, "cancelAnimationFrame").mockImplementation((id) => {
      callbacks.delete(id);
    });

    const flushed: string[][] = [];
    const batcher = createFrameBatcher<string>((items) => flushed.push(items));
    batcher.push("line-1\n");
    batcher.push("line-2\n");

    // 同步刷新：在帧回调前就把全部缓冲交付给调用方，避免 run_finished 丢弃最后几行。
    batcher.flush();
    expect(flushed).toEqual([["line-1\n", "line-2\n"]]);
    expect(cancelSpy).toHaveBeenCalledTimes(1);
    expect(callbacks.size).toBe(0);

    // 空刷新不重复触发 onFlush。
    batcher.flush();
    expect(flushed).toHaveLength(1);
  });

  it("缺少 requestAnimationFrame 时退回 50 ms 定时器合并刷新", () => {
    vi.useFakeTimers();
    const originalRaf = globalThis.requestAnimationFrame;
    Object.defineProperty(globalThis, "requestAnimationFrame", {
      value: undefined,
      configurable: true,
      writable: true,
    });

    try {
      const flushed: string[][] = [];
      const batcher = createFrameBatcher<string>((items) => flushed.push(items));
      batcher.push("a\n");
      batcher.push("b\n");

      vi.advanceTimersByTime(FRAME_BATCHER_FALLBACK_MS - 1);
      expect(flushed).toHaveLength(0);

      vi.advanceTimersByTime(1);
      expect(flushed).toEqual([["a\n", "b\n"]]);
    } finally {
      Object.defineProperty(globalThis, "requestAnimationFrame", {
        value: originalRaf,
        configurable: true,
        writable: true,
      });
    }
  });

  it("页面处于 hidden 状态时同样退回 50 ms 定时器，不依赖暂停的 rAF", () => {
    vi.useFakeTimers();
    const rafSpy = vi.spyOn(globalThis, "requestAnimationFrame");
    const originalDescriptor = Object.getOwnPropertyDescriptor(document, "visibilityState");
    Object.defineProperty(document, "visibilityState", {
      value: "hidden",
      configurable: true,
    });

    try {
      const flushed: string[][] = [];
      const batcher = createFrameBatcher<string>((items) => flushed.push(items));
      batcher.push("bg-1\n");
      batcher.push("bg-2\n");

      expect(rafSpy).not.toHaveBeenCalled();
      vi.advanceTimersByTime(FRAME_BATCHER_FALLBACK_MS);
      expect(flushed).toEqual([["bg-1\n", "bg-2\n"]]);
    } finally {
      if (originalDescriptor) {
        Object.defineProperty(document, "visibilityState", originalDescriptor);
      } else {
        Object.defineProperty(document, "visibilityState", {
          value: "visible",
          configurable: true,
        });
      }
    }
  });

  it("cancel 丢弃队列并取消待执行回调", () => {
    vi.useFakeTimers();
    const originalRaf = globalThis.requestAnimationFrame;
    Object.defineProperty(globalThis, "requestAnimationFrame", {
      value: undefined,
      configurable: true,
      writable: true,
    });

    try {
      const flushed: string[][] = [];
      const batcher = createFrameBatcher<string>((items) => flushed.push(items));
      batcher.push("drop-me\n");
      batcher.cancel();

      vi.advanceTimersByTime(FRAME_BATCHER_FALLBACK_MS * 2);
      expect(flushed).toHaveLength(0);
    } finally {
      Object.defineProperty(globalThis, "requestAnimationFrame", {
        value: originalRaf,
        configurable: true,
        writable: true,
      });
    }
  });
});
