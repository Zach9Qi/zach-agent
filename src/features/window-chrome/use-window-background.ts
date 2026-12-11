import { useEffect, useRef } from "react";

import { resolveShellBackgroundColor, type ThemePreference } from "@/lib/theme";
import { setWindowBackgroundColor } from "@/services/window";

/**
 * 桌面态下将原生窗口与 WebView 背景色持续同步为当前外框底座语义色（`--surface-sidebar`）：
 * - 响应显式亮/暗切换，并在 `system` 模式下订阅系统深浅色变化；
 * - 通过串行在途合并（inFlight + pendingColor）避免快速切换主题时并发 IPC 乱序覆写；
 * - 失败静默降级不阻断界面渲染，且不污染已同步缓存以便后续重试。
 */
export function useWindowBackground(enabled: boolean, theme: ThemePreference): void {
  const activeRef = useRef(false);
  const inFlightRef = useRef(false);
  const pendingColorRef = useRef<string | null>(null);
  const lastAppliedColorRef = useRef<string | null>(null);

  useEffect(() => {
    activeRef.current = enabled;
    if (!enabled) {
      pendingColorRef.current = null;
      return;
    }

    const flush = (color: string) => {
      if (!activeRef.current) return;
      if (inFlightRef.current) {
        pendingColorRef.current = color;
        return;
      }
      if (lastAppliedColorRef.current === color) return;

      inFlightRef.current = true;
      setWindowBackgroundColor(color)
        .then(() => {
          if (activeRef.current) {
            lastAppliedColorRef.current = color;
          }
        })
        .catch(() => {
          // 窗口与 WebView 两步同步半失败时清空已同步缓存，确保回切原主题时仍强制重新对齐两层底色。
          lastAppliedColorRef.current = null;
        })
        .finally(() => {
          inFlightRef.current = false;
          if (!activeRef.current) {
            pendingColorRef.current = null;
            return;
          }
          const next = pendingColorRef.current;
          pendingColorRef.current = null;
          if (next !== null && next !== lastAppliedColorRef.current) {
            flush(next);
          }
        });
    };

    const syncFromDom = () => {
      flush(resolveShellBackgroundColor(theme));
    };

    syncFromDom();

    const media =
      theme === "system" &&
      typeof window !== "undefined" &&
      typeof window.matchMedia === "function"
        ? window.matchMedia("(prefers-color-scheme: dark)")
        : null;
    if (media && typeof media.addEventListener === "function") {
      media.addEventListener("change", syncFromDom);
    }

    return () => {
      activeRef.current = false;
      pendingColorRef.current = null;
      if (media && typeof media.removeEventListener === "function") {
        media.removeEventListener("change", syncFromDom);
      }
    };
  }, [enabled, theme]);
}
