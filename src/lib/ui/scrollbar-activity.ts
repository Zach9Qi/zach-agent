const DEFAULT_IDLE_MS = 800;

// 全站滚动条活跃状态追踪（配合 src/styles.css 的 [data-scrolling="true"] 规则）：
// 在捕获阶段监听全站任意可滚容器的 scroll 事件，滚动期间显示细滑块，停滚 idleMs 后自动隐藏。
export function attachScrollbarActivity(
  target: Document = document,
  idleMs: number = DEFAULT_IDLE_MS,
): () => void {
  const timers = new Map<HTMLElement, ReturnType<typeof setTimeout>>();

  const handleScroll = (event: Event) => {
    const raw = event.target;
    const element =
      raw instanceof HTMLElement
        ? raw
        : raw === target
          ? target.documentElement
          : null;
    if (!element) return;

    if (element.getAttribute("data-scrolling") !== "true") {
      element.setAttribute("data-scrolling", "true");
    }
    const existing = timers.get(element);
    if (existing !== undefined) {
      clearTimeout(existing);
    }
    const timer = setTimeout(() => {
      timers.delete(element);
      element.removeAttribute("data-scrolling");
    }, idleMs);
    timers.set(element, timer);
  };

  target.addEventListener("scroll", handleScroll, { capture: true, passive: true });

  return () => {
    target.removeEventListener("scroll", handleScroll, { capture: true });
    for (const [element, timer] of timers) {
      clearTimeout(timer);
      element.removeAttribute("data-scrolling");
    }
    timers.clear();
  };
}
