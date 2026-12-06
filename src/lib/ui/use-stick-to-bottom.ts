import { useCallback, useLayoutEffect, useRef, type RefCallback } from "react";

// 距底部不超过该像素仍视为“贴底”：吸收亚像素取整与最后一行行距，避免停在底部时被误判为离开。
const STICK_THRESHOLD_PX = 32;

// 从滚轮目标向上找到主画布为止：途中若有可滚元素还能继续上滚，这次上滚由它消费，主画布不动。
function innerCanConsumeScrollUp(target: EventTarget | null, scroller: HTMLElement): boolean {
  let node = target instanceof Element ? target : null;
  while (node && node !== scroller) {
    if (node instanceof HTMLElement && node.scrollTop > 0 && node.scrollHeight > node.clientHeight) {
      const { overflowY } = window.getComputedStyle(node);
      if (overflowY === "auto" || overflowY === "scroll") return true;
    }
    node = node.parentElement;
  }
  return false;
}

export interface StickToBottom {
  scrollRef: RefCallback<HTMLElement>;
  contentRef: RefCallback<HTMLElement>;
  pinToBottom: () => void;
}

// 对话流贴底跟随：用户停在底部时，内容长高（流式正文、步骤展开、审批卡出现）自动滚到新底部；
// 用户向上翻看历史即解除跟随，自己滚回底部再恢复。resetKey 变化（切换会话）时重新贴底。
// 监听挂在回调 ref 上（React 19 ref 清理函数）：滚动容器随视图切换卸载重挂时自动解绑、重绑并贴底。
export function useStickToBottom(resetKey: unknown): StickToBottom {
  const pinnedRef = useRef(true);
  const scrollElRef = useRef<HTMLElement | null>(null);
  // 最近一次已知的实际滚动位置。程序滚动后立即写入（钳制后的真实值），
  // “scrollTop 减小”只与它比较，迟到的 scroll 事件不会拿过期位置误判。
  const lastTopRef = useRef(0);

  const scrollToEnd = useCallback((el: HTMLElement) => {
    el.scrollTop = el.scrollHeight;
    lastTopRef.current = el.scrollTop;
  }, []);

  const pinToBottom = useCallback(() => {
    pinnedRef.current = true;
    const el = scrollElRef.current;
    if (el) scrollToEnd(el);
  }, [scrollToEnd]);

  useLayoutEffect(() => {
    pinToBottom();
  }, [pinToBottom, resetKey]);

  const scrollRef = useCallback<RefCallback<HTMLElement>>(
    (el) => {
      if (!el) return;
      scrollElRef.current = el;
      pinToBottom();

      // 只有 scrollTop 减小（滚轮、拖动滑块、键盘上翻）才算用户离开底部。浏览器在下一帧滚动步骤才派发
      // 程序滚动的 scroll 事件，那时新内容可能已排版、距底变大而 scrollTop 未变，不能据距离判为离开。
      const handleScroll = () => {
        const top = el.scrollTop;
        const distance = el.scrollHeight - top - el.clientHeight;
        if (distance <= STICK_THRESHOLD_PX) {
          pinnedRef.current = true;
        } else if (top < lastTopRef.current) {
          pinnedRef.current = false;
        }
        lastTopRef.current = top;
      };
      // 滚轮向上时立即解除：流式输出每帧都在长高，等 scroll 事件再判断会被下一次增长拉回底部。
      // 只在主画布真的会被这次上滚带动时解除：已在顶部（含尚未溢出）或内层可滚区还能上滚时，
      // 主画布不动也不派发 scroll 事件，若此时解除就再没有机会自动恢复。
      const handleWheel = (event: WheelEvent) => {
        if (event.deltaY >= 0 || el.scrollTop <= 0) return;
        if (innerCanConsumeScrollUp(event.target, el)) return;
        pinnedRef.current = false;
      };

      el.addEventListener("scroll", handleScroll, { passive: true });
      el.addEventListener("wheel", handleWheel, { passive: true });
      return () => {
        el.removeEventListener("scroll", handleScroll);
        el.removeEventListener("wheel", handleWheel);
        if (scrollElRef.current === el) scrollElRef.current = null;
      };
    },
    [pinToBottom],
  );

  const contentRef = useCallback<RefCallback<HTMLElement>>((el) => {
    if (!el || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      const scroller = scrollElRef.current;
      if (pinnedRef.current && scroller) scrollToEnd(scroller);
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, [scrollToEnd]);

  return { scrollRef, contentRef, pinToBottom };
}
