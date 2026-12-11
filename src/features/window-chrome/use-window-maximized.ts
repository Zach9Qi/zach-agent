import { useCallback, useEffect, useRef, useState } from "react";

import { isWindowMaximized, toggleMaximizeWindow } from "@/services/window";

const RESIZE_SYNC_DEBOUNCE_MS = 80;

export interface WindowMaximizedState {
  isMaximized: boolean;
  toggleMaximize: () => void;
}

/**
 * 同步无边框桌面窗口的最大化状态：覆盖初始挂载、点击最大化/还原键、
 * 双击标题栏拖拽区、Windows Aero Snap 及快捷键等全部路径。
 * 对 resize 事件做尾随防抖并配合串行在途合并（inFlight + pending），避免拖拽缩放期间高频打 IPC
 * 或并发乱序回写，同时无需放开全局 core:event:* 权限。
 */
export function useWindowMaximized(enabled: boolean): WindowMaximizedState {
  const [maximized, setMaximized] = useState(false);
  const syncRef = useRef<() => void>(() => undefined);

  useEffect(() => {
    if (!enabled) {
      syncRef.current = () => undefined;
      return;
    }

    let cancelled = false;
    let inFlight = false;
    let pending = false;
    let resizeTimer: ReturnType<typeof setTimeout> | null = null;

    const clearResizeTimer = () => {
      if (resizeTimer !== null) {
        clearTimeout(resizeTimer);
        resizeTimer = null;
      }
    };

    const syncMaximized = () => {
      if (cancelled) return;
      clearResizeTimer();
      if (inFlight) {
        pending = true;
        return;
      }
      inFlight = true;
      isWindowMaximized()
        .then((next) => {
          if (!cancelled) {
            setMaximized(next);
          }
        })
        .catch(() => undefined)
        .finally(() => {
          inFlight = false;
          if (pending && !cancelled) {
            pending = false;
            syncMaximized();
          }
        });
    };

    const scheduleResizeSync = () => {
      if (cancelled) return;
      clearResizeTimer();
      resizeTimer = setTimeout(() => {
        resizeTimer = null;
        syncMaximized();
      }, RESIZE_SYNC_DEBOUNCE_MS);
    };

    syncRef.current = syncMaximized;
    syncMaximized();
    window.addEventListener("resize", scheduleResizeSync);

    return () => {
      cancelled = true;
      clearResizeTimer();
      syncRef.current = () => undefined;
      window.removeEventListener("resize", scheduleResizeSync);
    };
  }, [enabled]);

  const toggleMaximize = useCallback(() => {
    toggleMaximizeWindow()
      .then(() => {
        syncRef.current();
      })
      .catch(() => undefined);
  }, []);

  return {
    isMaximized: enabled && maximized,
    toggleMaximize,
  };
}
