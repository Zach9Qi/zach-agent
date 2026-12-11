const POPOVER_GAP_PX = 8;
const POPOVER_TOP_MARGIN_PX = 8;
const POPOVER_HORIZONTAL_MARGIN_PX = 12;

export interface PopoverHorizontalBounds {
  width: number;
  left: number;
}

/** 计算触发按钮上方在当前画布（顶栏下方）内的可用高度，避免小窗口下向上弹层被顶边裁切。 */
export function computeAvailablePopoverHeightAbove(
  trigger: HTMLElement | null,
  minHeight: number,
  maxHeight: number,
): number | null {
  if (!trigger) return null;
  const rect = trigger.getBoundingClientRect();
  // jsdom 等无布局测试环境返回全 0 矩形，保持 CSS 默认高度不覆写。
  if (rect.width === 0 && rect.height === 0 && rect.top === 0) return null;
  const sheet = trigger.closest("[data-canvas-sheet]");
  let ceilingY = POPOVER_TOP_MARGIN_PX;
  if (sheet) {
    const banner = sheet.querySelector("header");
    ceilingY = banner
      ? banner.getBoundingClientRect().bottom + POPOVER_TOP_MARGIN_PX
      : sheet.getBoundingClientRect().top + POPOVER_TOP_MARGIN_PX;
  }
  const available = Math.floor(rect.top - ceilingY - POPOVER_GAP_PX);
  return Math.max(minHeight, Math.min(maxHeight, available));
}

/**
 * 计算向上浮层在当前对话滚动列（[data-canvas-scroll]）内的安全宽与相对锚点容器左偏移，
 * 避免右栏展开将中栏收窄至 420px 时弹层横向溢出滚动容器或裁切右侧操作键（ADR-0026）。
 */
export function computePopoverHorizontalBounds(
  anchor: HTMLElement | null,
  preferredWidth: number,
  options?: { align?: "start" | "center"; minWidth?: number },
): PopoverHorizontalBounds | null {
  if (!anchor) return null;
  const anchorRect = anchor.getBoundingClientRect();
  if (anchorRect.width === 0 && anchorRect.height === 0 && anchorRect.top === 0) return null;
  const container = anchor.closest("[data-canvas-scroll]") ?? anchor.closest("[data-canvas-sheet]");
  if (!container) return null;
  const containerRect = container.getBoundingClientRect();
  if (containerRect.width <= 0) return null;

  const availableWidth = Math.max(
    0,
    Math.floor(containerRect.width - POPOVER_HORIZONTAL_MARGIN_PX * 2),
  );
  const minWidth = Math.min(options?.minWidth ?? 240, availableWidth);
  const width = Math.max(minWidth, Math.min(preferredWidth, availableWidth));
  const align = options?.align ?? "start";
  const scrollLeft = container instanceof HTMLElement ? container.scrollLeft : 0;
  const anchorLeftUnshifted = anchorRect.left + scrollLeft;
  const desiredLeftViewport =
    align === "center"
      ? anchorLeftUnshifted + (anchorRect.width - width) / 2
      : anchorLeftUnshifted;
  const minLeftViewport = containerRect.left + POPOVER_HORIZONTAL_MARGIN_PX;
  const maxLeftViewport = Math.max(
    minLeftViewport,
    containerRect.right - POPOVER_HORIZONTAL_MARGIN_PX - width,
  );
  const clampedLeftViewport = Math.min(
    Math.max(desiredLeftViewport, minLeftViewport),
    maxLeftViewport,
  );
  return {
    width,
    left: Math.round(clampedLeftViewport - anchorLeftUnshifted),
  };
}

/** 监听窗口缩放与所在滚动列宽度变化（如拖拽右栏分隔线），实时重算弹层几何约束。 */
export function observePopoverBounds(anchor: HTMLElement | null, onUpdate: () => void): () => void {
  onUpdate();
  window.addEventListener("resize", onUpdate);
  const container =
    anchor?.closest("[data-canvas-scroll]") ?? anchor?.closest("[data-canvas-sheet]") ?? null;
  const observer =
    container && typeof ResizeObserver !== "undefined" ? new ResizeObserver(onUpdate) : null;
  if (container) observer?.observe(container);
  return () => {
    window.removeEventListener("resize", onUpdate);
    observer?.disconnect();
  };
}
