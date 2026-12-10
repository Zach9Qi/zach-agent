import { useCallback, useEffect, useRef, useState } from "react";

const DEFAULT_COPY_RESET_MS = 1500;

export interface CopyFeedbackState {
  copied: boolean;
  copy: (text: string) => Promise<boolean>;
}

/**
 * 剪贴板复制与短暂“已复制”反馈态 Hook：
 * 自动防重入刷新计时、卸载清理定时器，并在剪贴板不可用或被拒时静默返回 false。
 */
export function useCopyFeedback(resetMs = DEFAULT_COPY_RESET_MS): CopyFeedbackState {
  const [copied, setCopied] = useState(false);
  const timerRef = useRef<number | null>(null);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
        timerRef.current = null;
      }
    };
  }, []);

  const copy = useCallback(
    async (text: string): Promise<boolean> => {
      if (typeof navigator === "undefined" || typeof navigator.clipboard?.writeText !== "function") {
        return false;
      }
      try {
        await navigator.clipboard.writeText(text);
      } catch {
        // 剪贴板不可用（非安全上下文或权限被拒）时保持原状态，不伪报“已复制”。
        return false;
      }
      if (!mountedRef.current) return false;
      setCopied(true);
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
      }
      timerRef.current = window.setTimeout(() => {
        timerRef.current = null;
        if (mountedRef.current) {
          setCopied(false);
        }
      }, resetMs);
      return true;
    },
    [resetMs],
  );

  return { copied, copy };
}
