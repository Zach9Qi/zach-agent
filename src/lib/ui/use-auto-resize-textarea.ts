import { useCallback, useEffect, useLayoutEffect, type RefObject } from "react";

// 跨平台自适应多行文本框高度同步（兼容不支持 CSS field-sizing: content 的旧版 WKWebView）：
// 依据当前 scrollHeight 与计算态 maxHeight 动态设高，超出上限后由 overflow-y-auto 承接内部滚动；
// 同时通过 ResizeObserver 仅监听宽度变化，避免收折/展开侧栏重排文本后高度滞后。
export function useAutoResizeTextarea(
  textareaRef: RefObject<HTMLTextAreaElement | null>,
  value: string,
): void {
  const syncHeight = useCallback(() => {
    const el = textareaRef.current;
    if (!el) return;

    el.style.height = "auto";
    const scrollHeight = el.scrollHeight;
    if (scrollHeight <= 0) {
      el.style.height = "";
      return;
    }

    const computedMax = Number.parseFloat(window.getComputedStyle(el).maxHeight);
    const nextHeight =
      Number.isFinite(computedMax) && computedMax > 0
        ? Math.min(scrollHeight, computedMax)
        : scrollHeight;
    el.style.height = `${nextHeight}px`;
  }, [textareaRef]);

  useLayoutEffect(() => {
    syncHeight();
  }, [syncHeight, value]);

  useEffect(() => {
    window.addEventListener("resize", syncHeight);
    const el = textareaRef.current;
    let observer: ResizeObserver | null = null;

    if (el && typeof ResizeObserver !== "undefined") {
      let lastWidth: number | null = null;
      observer = new ResizeObserver((entries) => {
        const nextWidth = entries[0]?.contentRect.width;
        if (nextWidth === undefined) return;
        if (lastWidth === null) {
          lastWidth = nextWidth;
          return;
        }
        if (Math.abs(nextWidth - lastWidth) > 0.5) {
          lastWidth = nextWidth;
          syncHeight();
        }
      });
      observer.observe(el);
    }

    return () => {
      window.removeEventListener("resize", syncHeight);
      observer?.disconnect();
    };
  }, [syncHeight, textareaRef]);
}
