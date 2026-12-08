import { useCallback, useEffect, useRef, useState } from "react";

import { isWindowMaximized, toggleMaximizeWindow } from "@/services/window";

export interface WindowMaximizedState {
  isMaximized: boolean;
  toggleMaximize: () => void;
}

/**
 * 同步无边框桌面窗口的最大化状态：覆盖初始挂载、点击最大化/还原键、
 * 双击标题栏拖拽区、Windows Aero Snap 及快捷键等全部路径。
 * 使用串行在途合并（inFlight + pending）避免连续拖拽缩放时并发 IPC 竞态或乱序回写，
 * 无需放开全局 core:event:* 权限。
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

    const syncMaximized = () => {
      if (cancelled) return;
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

    syncRef.current = syncMaximized;
    syncMaximized();
    window.addEventListener("resize", syncMaximized);

    return () => {
      cancelled = true;
      syncRef.current = () => undefined;
      window.removeEventListener("resize", syncMaximized);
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
