import { useEffect, useRef } from "react";

import { resolveCanvasBackgroundColor, type ThemePreference } from "@/lib/theme";
import { setWindowBackgroundColor } from "@/services/window";

/**
 * 桌面态下将原生窗口与 WebView 背景色持续同步为当前画布语义色（`--surface-canvas`）：
 * - 响应显式亮/暗切换，并在 `system` 模式下订阅系统深浅色变化；
 * - 通过串行在途合并（inFlight + pendingColor）避免快速切换主题时并发 IPC 乱序覆写；
 * - 失败静默降级不阻断界面渲染，且不污染已同步缓存以便后续重试。
 */
export function useWindowBackground(enabled: boolean, theme: ThemePreference): void {
  const unmountedRef = useRef(false);
  const inFlightRef = useRef(false);
  const pendingColorRef = useRef<string | null>(null);
  const lastAppliedColorRef = useRef<string | null>(null);

  useEffect(() => {
    unmountedRef.current = false;
    return () => {
      unmountedRef.current = true;
      pendingColorRef.current = null;
    };
  }, []);

  useEffect(() => {
    if (!enabled) return;

    const flush = (color: string) => {
      if (unmountedRef.current) return;
      if (inFlightRef.current) {
        pendingColorRef.current = color;
        return;
      }
      if (lastAppliedColorRef.current === color) return;

      inFlightRef.current = true;
      setWindowBackgroundColor(color)
        .then(() => {
          if (!unmountedRef.current) {
            lastAppliedColorRef.current = color;
          }
        })
        .catch(() => undefined)
        .finally(() => {
          inFlightRef.current = false;
          if (unmountedRef.current) return;
          const next = pendingColorRef.current;
          pendingColorRef.current = null;
          if (next !== null && next !== lastAppliedColorRef.current) {
            flush(next);
          }
        });
    };

    const syncFromDom = () => {
      flush(resolveCanvasBackgroundColor(theme));
    };

    syncFromDom();

    if (
      theme !== "system" ||
      typeof window === "undefined" ||
      typeof window.matchMedia !== "function"
    ) {
      return;
    }

    const media = window.matchMedia("(prefers-color-scheme: dark)");
    if (typeof media.addEventListener !== "function") {
      return;
    }

    media.addEventListener("change", syncFromDom);
    return () => {
      media.removeEventListener("change", syncFromDom);
    };
  }, [enabled, theme]);
}
