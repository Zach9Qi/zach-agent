import { useCallback, useLayoutEffect, useRef, useState, type RefCallback } from "react";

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
  // 当前是否位于底部（距底 ≤ 32px 或尚未确认离开底部）；仅在布尔边界翻转时触发渲染，连续滚动零多余重渲染。
  isAtBottom: boolean;
}

// 对话流贴底跟随：用户停在底部时，内容长高（流式正文、步骤展开、审批卡出现）自动滚到新底部；
// 用户向上翻看历史即解除跟随，自己滚回底部再恢复。resetKey 变化（切换会话）时重新贴底。
// 监听挂在回调 ref 上（React 19 ref 清理函数）：滚动容器随视图切换卸载重挂时自动解绑、重绑并贴底。
export function useStickToBottom(resetKey: unknown): StickToBottom {
  const [isAtBottom, setIsAtBottom] = useState(true);
  const atBottomRef = useRef(true);
  const pinnedRef = useRef(true);
  const scrollElRef = useRef<HTMLElement | null>(null);
  // 标记容器因祖先 hidden（display: none）进入 0×0 隐藏态，恢复可见时用于还原未贴底阅读位。
  const wasHiddenRef = useRef(false);
  // 最近一次已知的实际滚动位置。程序滚动后立即写入（钳制后的真实值），
  // “scrollTop 减小”只与它比较，迟到的 scroll 事件不会拿过期位置误判。
  const lastTopRef = useRef(0);
  // 滚轮暂停跟随后待确认的基线位置与确认定时器；scroll 事件见到 scrollTop 低于基线即确认为真实上翻。
  const wheelTopRef = useRef<number | null>(null);
  const wheelTimerRef = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

  const syncAtBottom = useCallback((next: boolean) => {
    if (atBottomRef.current === next) return;
    atBottomRef.current = next;
    setIsAtBottom(next);
  }, []);

  const clearPendingWheel = useCallback(() => {
    if (wheelTimerRef.current !== undefined) clearTimeout(wheelTimerRef.current);
    wheelTimerRef.current = undefined;
    wheelTopRef.current = null;
  }, []);

  const scrollToEnd = useCallback((el: HTMLElement) => {
    el.scrollTop = el.scrollHeight;
    lastTopRef.current = el.scrollTop;
  }, []);

  // 发送、点击回底或切换会话强制贴底时一并撤销待确认的暂停，旧基线不能留到之后的上翻里误判。
  const pinToBottom = useCallback(() => {
    pinnedRef.current = true;
    clearPendingWheel();
    const el = scrollElRef.current;
    if (el) scrollToEnd(el);
    syncAtBottom(true);
  }, [clearPendingWheel, scrollToEnd, syncAtBottom]);

  useLayoutEffect(() => {
    pinToBottom();
  }, [pinToBottom, resetKey]);

  const handleResize = useCallback(() => {
    const scroller = scrollElRef.current;
    if (!scroller) return;
    if (scroller.clientHeight === 0 && scroller.scrollHeight === 0) {
      wasHiddenRef.current = true;
      return;
    }
    if (wasHiddenRef.current) {
      wasHiddenRef.current = false;
      if (pinnedRef.current) {
        scrollToEnd(scroller);
        syncAtBottom(true);
        return;
      }
      const maxScrollTop = Math.max(0, scroller.scrollHeight - scroller.clientHeight);
      scroller.scrollTop = Math.min(lastTopRef.current, maxScrollTop);
      lastTopRef.current = scroller.scrollTop;
      const restoredDistance = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight;
      syncAtBottom(restoredDistance <= STICK_THRESHOLD_PX);
      return;
    }
    if (pinnedRef.current) {
      scrollToEnd(scroller);
      syncAtBottom(true);
      return;
    }
    const wheelTop = wheelTopRef.current;
    const top = scroller.scrollTop;
    const distance = scroller.scrollHeight - top - scroller.clientHeight;
    if (wheelTop !== null) {
      // 暂停窗口内内容收缩会把 scrollTop 钳到新底部，钳制的 scroll 事件迟一帧派发；若期间内容又长高，
      // 它会被当成上翻确认。RO 在布局后执行，此时停在最底部即是钳制结果，把基线下调到该位置。
      // 只认“恰在底部”：用户真实上翻的位置离底较远，其 scroll 事件在同帧 RO 之前派发，不受影响。
      if (distance <= 1) {
        wheelTopRef.current = Math.min(wheelTop, top);
      }
      return;
    }
    // 解除跟随后若步骤收折或窗口变高使距底落入阈值内，及时隐藏回底按钮；再度长高时再显出，且不改变未贴底阅读位。
    syncAtBottom(distance <= STICK_THRESHOLD_PX);
  }, [scrollToEnd, syncAtBottom]);

  const scrollRef = useCallback<RefCallback<HTMLElement>>(
    (el) => {
      if (!el) return;
      scrollElRef.current = el;
      pinToBottom();

      // 只有 scrollTop 减小（滚轮、拖动滑块、键盘上翻）才算用户离开底部。浏览器在下一帧滚动步骤才派发
      // 程序滚动的 scroll 事件，那时新内容可能已排版、距底变大而 scrollTop 未变，不能据距离判为离开。
      const handleScroll = () => {
        if (el.clientHeight === 0 && el.scrollHeight === 0) return;
        const top = el.scrollTop;
        const distance = el.scrollHeight - top - el.clientHeight;
        const wheelTop = wheelTopRef.current;
        if (wheelTop !== null && top < wheelTop) clearPendingWheel();
        if (distance <= STICK_THRESHOLD_PX) {
          pinnedRef.current = true;
          clearPendingWheel();
          syncAtBottom(true);
        } else if (top < lastTopRef.current) {
          pinnedRef.current = false;
          // 暂停窗口未确认（如收缩钳制下调基线，迟到的钳制 scroll 未低于新基线）时不提前切 false，避免按钮误闪。
          if (wheelTopRef.current === null) syncAtBottom(false);
        } else if (!pinnedRef.current && wheelTopRef.current === null) {
          syncAtBottom(false);
        }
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
          if (baseline === null || pinnedRef.current) return;
          if (
            el.scrollTop >= baseline ||
            el.scrollHeight - el.scrollTop - el.clientHeight <= STICK_THRESHOLD_PX
          ) {
            pinnedRef.current = true;
            scrollToEnd(el);
            syncAtBottom(true);
          } else {
            syncAtBottom(false);
          }
        }, WHEEL_SETTLE_MS);
      };

      // 同时观察滚动容器自身尺寸：窗口高度变化时，贴底态继续落底，未贴底态可随视口变高及时收起回底按钮。
      const scrollerObserver =
        typeof ResizeObserver !== "undefined" ? new ResizeObserver(handleResize) : null;
      scrollerObserver?.observe(el);

      el.addEventListener("scroll", handleScroll, { passive: true });
      el.addEventListener("wheel", handleWheel, { passive: true });
      return () => {
        clearPendingWheel();
        scrollerObserver?.disconnect();
        el.removeEventListener("scroll", handleScroll);
        el.removeEventListener("wheel", handleWheel);
        if (scrollElRef.current === el) scrollElRef.current = null;
      };
    },
    [clearPendingWheel, handleResize, pinToBottom, scrollToEnd, syncAtBottom],
  );

  const contentRef = useCallback<RefCallback<HTMLElement>>(
    (el) => {
      if (!el || typeof ResizeObserver === "undefined") return;
      const observer = new ResizeObserver(handleResize);
      observer.observe(el);
      return () => observer.disconnect();
    },
    [handleResize],
  );

  return { scrollRef, contentRef, pinToBottom, isAtBottom };
}
