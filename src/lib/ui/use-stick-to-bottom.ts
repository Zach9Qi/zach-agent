import { useCallback, useLayoutEffect, useRef, type RefCallback } from "react";

// 距底部不超过该像素仍视为“贴底”：吸收亚像素取整与最后一行行距，避免停在底部时被误判为离开。
const STICK_THRESHOLD_PX = 32;

// 最后一次上滚滚轮之后等待多久确认主画布是否真的上移：覆盖平滑滚动起步的几帧与触控板惯性事件间隔。
export const WHEEL_SETTLE_MS = 150;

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
  // 滚轮暂停跟随后待确认的基线位置与确认定时器；scroll 事件见到 scrollTop 低于基线即确认为真实上翻。
  const wheelTopRef = useRef<number | null>(null);
  const wheelTimerRef = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

  const clearPendingWheel = useCallback(() => {
    if (wheelTimerRef.current !== undefined) clearTimeout(wheelTimerRef.current);
    wheelTimerRef.current = undefined;
    wheelTopRef.current = null;
  }, []);

  const scrollToEnd = useCallback((el: HTMLElement) => {
    el.scrollTop = el.scrollHeight;
    lastTopRef.current = el.scrollTop;
  }, []);

  // 发送或切换会话强制贴底时一并撤销待确认的暂停，旧基线不能留到之后的上翻里误判。
  const pinToBottom = useCallback(() => {
    pinnedRef.current = true;
    clearPendingWheel();
    const el = scrollElRef.current;
    if (el) scrollToEnd(el);
  }, [clearPendingWheel, scrollToEnd]);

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
        const wheelTop = wheelTopRef.current;
        if (wheelTop !== null && top < wheelTop) clearPendingWheel();
        lastTopRef.current = top;
      };
      // 滚轮向上时先暂停跟随：流式输出每帧都在长高，等 scroll 事件再判断会被下一次增长拉回底部。
      // 已在顶部（含尚未溢出）或内层可滚区还能上滚时，主画布不会动，直接忽略。
      // 其余情况只是暂停，不是最终解除：浏览器在一次手势内把滚动锁定在起始的内层区域（wheel scroll
      // latching、触控板惯性），内层到顶后的后续事件仍不带动主画布。最后一次上滚后 WHEEL_SETTLE_MS
      // 内主画布始终没低于基线，就恢复贴底并补滚到底部。
      const handleWheel = (event: WheelEvent) => {
        if (event.deltaY >= 0 || el.scrollTop <= 0) return;
        if (innerCanConsumeScrollUp(event.target, el)) return;
        // 合成器线程可能先完成滚动，scroll 事件早于 wheel 到达并已确认离开底部；此时没有需要撤销的暂停，
        // 若再以已移动后的位置为基线开窗口，定时器会误判“主画布未动”而把用户拉回底部。
        if (!pinnedRef.current && wheelTopRef.current === null) return;
        pinnedRef.current = false;
        // 基线取最近已知位置而非当前 scrollTop：合成器可能已更新 scrollTop、scroll 事件却还没派发，
        // 以移动后的值为基线会让随后的 scroll 无法确认上翻。
        if (wheelTopRef.current === null) wheelTopRef.current = lastTopRef.current;
        if (wheelTimerRef.current !== undefined) clearTimeout(wheelTimerRef.current);
        wheelTimerRef.current = setTimeout(() => {
          const baseline = wheelTopRef.current;
          wheelTimerRef.current = undefined;
          wheelTopRef.current = null;
          if (baseline !== null && !pinnedRef.current && el.scrollTop >= baseline) {
            pinnedRef.current = true;
            scrollToEnd(el);
          }
        }, WHEEL_SETTLE_MS);
      };

      el.addEventListener("scroll", handleScroll, { passive: true });
      el.addEventListener("wheel", handleWheel, { passive: true });
      return () => {
        clearPendingWheel();
        el.removeEventListener("scroll", handleScroll);
        el.removeEventListener("wheel", handleWheel);
        if (scrollElRef.current === el) scrollElRef.current = null;
      };
    },
    [clearPendingWheel, pinToBottom, scrollToEnd],
  );

  const contentRef = useCallback<RefCallback<HTMLElement>>((el) => {
    if (!el || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      const scroller = scrollElRef.current;
      if (!scroller) return;
      if (pinnedRef.current) {
        scrollToEnd(scroller);
        return;
      }
      // 暂停窗口内内容收缩会把 scrollTop 钳到新底部，钳制的 scroll 事件迟一帧派发；若期间内容又长高，
      // 它会被当成上翻确认。RO 在布局后执行，此时停在最底部即是钳制结果，把基线下调到该位置。
      // 只认“恰在底部”：用户真实上翻的位置离底较远，其 scroll 事件在同帧 RO 之前派发，不受影响。
      const wheelTop = wheelTopRef.current;
      const top = scroller.scrollTop;
      if (wheelTop !== null && scroller.scrollHeight - top - scroller.clientHeight <= 1) {
        wheelTopRef.current = Math.min(wheelTop, top);
      }
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, [scrollToEnd]);

  return { scrollRef, contentRef, pinToBottom };
}
