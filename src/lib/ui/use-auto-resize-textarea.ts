import { useCallback, useEffect, useLayoutEffect, type RefObject } from "react";

// 跨平台自适应多行文本框高度同步（兼容不支持 CSS field-sizing: content 的旧版 WKWebView）：
// 依据当前 scrollHeight 与计算态 maxHeight 动态设高，超出上限后由 overflow-y-auto 承接内部滚动。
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
    return () => {
      window.removeEventListener("resize", syncHeight);
    };
  }, [syncHeight]);
}
