import { useCallback, useLayoutEffect, useState, useSyncExternalStore } from "react";

const DEFAULT_DURATION_MS = 400;

function prefersReducedMotion(): boolean {
  return typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

// 与 --ease-apple 同向的缓出曲线：起步快、收尾慢，数值接近目标时变化放缓。
function easeOutCubic(t: number): number {
  return 1 - (1 - t) ** 3;
}

class SmoothedCountStore {
  value: number | undefined;
  private target: number | undefined;
  private from = 0;
  private startMs: number | null = null;
  private frameId: number | null = null;
  private readonly listeners = new Set<() => void>();

  constructor(initial: number | undefined) {
    this.value = initial;
    this.target = initial;
  }

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  getSnapshot = () => this.value;

  retarget(target: number | undefined, enabled: boolean, durationMs: number) {
    // 先处理 enabled=false：即便目标值未变（如权威用量恰等于流中最后一次累计），进行中的过渡也须立即落定。
    if (!enabled) {
      this.target = target;
      this.cancel();
      this.set(target);
      return;
    }
    if (target === this.target) return;
    this.target = target;
    const current = this.value;
    const canAnimate =
      target !== undefined &&
      current !== undefined &&
      target > current &&
      typeof globalThis.requestAnimationFrame === "function" &&
      !prefersReducedMotion();
    if (!canAnimate) {
      this.cancel();
      this.set(target);
      return;
    }
    // 从当前显示值续接，过渡途中目标再次增长也不回跳。
    this.from = current;
    this.startMs = null;
    if (this.frameId === null) {
      this.frameId = globalThis.requestAnimationFrame((timestamp) => this.tick(timestamp, durationMs));
    }
  }

  cancel() {
    if (this.frameId !== null) {
      globalThis.cancelAnimationFrame(this.frameId);
      this.frameId = null;
    }
  }

  private tick(timestamp: number, durationMs: number) {
    this.frameId = null;
    const target = this.target;
    if (target === undefined) return;
    if (this.startMs === null) this.startMs = timestamp;
    const progress = durationMs <= 0 ? 1 : Math.min(1, (timestamp - this.startMs) / durationMs);
    if (progress >= 1) {
      this.set(target);
      return;
    }
    const next = Math.round(this.from + (target - this.from) * easeOutCubic(progress));
    this.set(Math.min(target, Math.max(this.value ?? next, next)));
    this.frameId = globalThis.requestAnimationFrame((ts) => this.tick(ts, durationMs));
  }

  private set(value: number | undefined) {
    if (value === this.value) return;
    this.value = value;
    for (const listener of this.listeners) listener();
  }
}

/**
 * 把高频跳动的计数平滑为逐帧缓出过渡（T-041）：
 * - 首次出现的数值直接显示，不从 0 计数（流首不虚构 0，历史加载不闪动）；
 * - 增长时在 `durationMs` 内按缓出曲线逐帧逼近，过渡中目标再次增长则从当前显示值续接；
 * - `enabled` 为假（如回合已收口，终态值应立即精确落定）、下降、变为缺失、系统开启减少动态效果
 *   或宿主缺少 `requestAnimationFrame` 时直接显示新值；
 * - 到达目标即停止排帧，卸载时取消未完成的帧。
 */
export function useSmoothedCount(
  target: number | undefined,
  enabled = true,
  durationMs = DEFAULT_DURATION_MS,
): number | undefined {
  const [store] = useState(() => new SmoothedCountStore(target));

  useLayoutEffect(() => {
    store.retarget(target, enabled, durationMs);
  }, [store, target, enabled, durationMs]);

  useLayoutEffect(() => () => store.cancel(), [store]);

  const subscribe = useCallback((listener: () => void) => store.subscribe(listener), [store]);
  const getSnapshot = useCallback(() => store.getSnapshot(), [store]);
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}
