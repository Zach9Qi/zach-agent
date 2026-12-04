// 帧级事件批处理器：按 requestAnimationFrame 合并高频 tool_output_delta，
// 页面不可见或宿主缺少 requestAnimationFrame 时退回 50 ms 定时器（ADR-0015 第 6 节）。

export const FRAME_BATCHER_FALLBACK_MS = 50;

export interface FrameBatcher<T> {
  push: (item: T) => void;
  flush: () => void;
  cancel: () => void;
}

type ScheduledHandle =
  | { kind: "raf"; id: number }
  | { kind: "timeout"; id: ReturnType<typeof setTimeout> };

function shouldUseAnimationFrame(): boolean {
  if (typeof globalThis.requestAnimationFrame !== "function") {
    return false;
  }
  if (typeof document !== "undefined" && document.visibilityState === "hidden") {
    return false;
  }
  return true;
}

export function createFrameBatcher<T>(onFlush: (items: T[]) => void): FrameBatcher<T> {
  let queue: T[] = [];
  let scheduled: ScheduledHandle | null = null;

  function clearScheduled(): void {
    if (scheduled === null) return;
    const handle = scheduled;
    scheduled = null;
    if (handle.kind === "raf") {
      if (typeof globalThis.cancelAnimationFrame === "function") {
        globalThis.cancelAnimationFrame(handle.id);
      }
    } else {
      globalThis.clearTimeout(handle.id);
    }
  }

  function drain(): void {
    if (queue.length === 0) return;
    const batch = queue;
    queue = [];
    onFlush(batch);
  }

  function schedule(): void {
    if (scheduled !== null) return;
    if (shouldUseAnimationFrame()) {
      const id = globalThis.requestAnimationFrame(() => {
        scheduled = null;
        drain();
      });
      scheduled = { kind: "raf", id };
    } else {
      const id = globalThis.setTimeout(() => {
        scheduled = null;
        drain();
      }, FRAME_BATCHER_FALLBACK_MS);
      scheduled = { kind: "timeout", id };
    }
  }

  return {
    push(item: T): void {
      queue.push(item);
      schedule();
    },
    flush(): void {
      clearScheduled();
      drain();
    },
    cancel(): void {
      clearScheduled();
      queue = [];
    },
  };
}
