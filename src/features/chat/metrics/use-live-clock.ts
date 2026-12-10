import { useCallback, useLayoutEffect, useState, useSyncExternalStore } from "react";

interface LiveClockStore {
  nowMs: number;
  listeners: Set<() => void>;
}

function syncStoreNow(store: LiveClockStore): void {
  const fresh = Math.max(store.nowMs, Date.now());
  if (fresh !== store.nowMs) {
    store.nowMs = fresh;
    for (const listener of store.listeners) {
      listener();
    }
  }
}

/**
 * 受控高频实时秒表时钟（ADR-0019 第 2 节）：
 * - 仅在 `active` 为真时按 `intervalMs` 刷新时间戳；空闲、审批暂停或卸载时零后台定时器；
 * - 当 `active` 由 `false` 切回 `true`（如审批恢复）时在绘制前（`useLayoutEffect`）立即同步
 *   当前时间戳且单调不回退，防止恢复首帧沿用暂停前旧时间戳导致秒表闪现 `0.0s`。
 */
export function useLiveClock(active: boolean, intervalMs = 100): number {
  const [store] = useState<LiveClockStore>(() => ({
    nowMs: Date.now(),
    listeners: new Set(),
  }));

  const subscribe = useCallback(
    (onStoreChange: () => void) => {
      store.listeners.add(onStoreChange);
      if (!active) {
        return () => {
          store.listeners.delete(onStoreChange);
        };
      }
      syncStoreNow(store);
      const timer = window.setInterval(() => {
        syncStoreNow(store);
      }, intervalMs);
      return () => {
        window.clearInterval(timer);
        store.listeners.delete(onStoreChange);
      };
    },
    [store, active, intervalMs],
  );

  const getSnapshot = useCallback(() => store.nowMs, [store]);

  useLayoutEffect(() => {
    if (active) {
      syncStoreNow(store);
    }
  }, [store, active]);

  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}
