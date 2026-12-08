const POPOVER_GAP_PX = 8;
const POPOVER_TOP_MARGIN_PX = 8;

/** 计算触发按钮上方在当前画布（顶栏下方）内的可用高度，避免居中启动台或小窗口下向上弹层被顶边裁切。 */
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
