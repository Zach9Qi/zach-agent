export interface MenuPlacement {
  top?: number;
  bottom?: number;
  left: number;
  minWidth: number;
  maxHeight: number;
}

export interface ComputeMenuPlacementOptions {
  minWidthFloor?: number;
  maxHeight?: number;
}

const VIEWPORT_MARGIN = 8;
const MENU_GAP = 4;
const DEFAULT_MAX_MENU_HEIGHT = 260;

/** 计算触发器锚定弹层的视口定位，自动在上下翻转并防止左右溢出视口。 */
export function computeMenuPlacement(
  triggerRect: DOMRect,
  menuWidth = 0,
  options?: ComputeMenuPlacementOptions,
): MenuPlacement {
  const viewportWidth = window.innerWidth;
  const viewportHeight = window.innerHeight;
  const minWidthFloor = options?.minWidthFloor ?? 120;
  const maxMenuHeight = options?.maxHeight ?? DEFAULT_MAX_MENU_HEIGHT;
  const minWidth = Math.max(triggerRect.width, minWidthFloor);
  const effectiveWidth = Math.max(minWidth, menuWidth);
  // 触发器位于视口右半区且弹层更宽时优先右对齐触发器，避免突出设置卡片右边界。
  const preferRightAlign =
    effectiveWidth > triggerRect.width && triggerRect.left + triggerRect.width / 2 > viewportWidth / 2;
  const preferredLeft = preferRightAlign ? triggerRect.right - effectiveWidth : triggerRect.left;
  const maxLeft = Math.max(VIEWPORT_MARGIN, viewportWidth - VIEWPORT_MARGIN - effectiveWidth);
  const left = Math.min(Math.max(VIEWPORT_MARGIN, preferredLeft), maxLeft);

  const spaceBelow = viewportHeight - triggerRect.bottom - VIEWPORT_MARGIN;
  const spaceAbove = triggerRect.top - VIEWPORT_MARGIN;
  const openUpward = spaceBelow < 180 && spaceAbove > spaceBelow;

  if (openUpward) {
    return {
      bottom: Math.max(VIEWPORT_MARGIN, viewportHeight - triggerRect.top + MENU_GAP),
      left,
      minWidth,
      maxHeight: Math.min(maxMenuHeight, Math.max(120, spaceAbove - MENU_GAP)),
    };
  }

  return {
    top: triggerRect.bottom + MENU_GAP,
    left,
    minWidth,
    maxHeight: Math.min(maxMenuHeight, Math.max(120, spaceBelow - MENU_GAP)),
  };
}
