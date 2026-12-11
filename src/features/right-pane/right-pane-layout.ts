// 右侧工作面板几何钳位、窄屏互斥与宽度持久化（ADR-0026 第 1 节）。

export const SIDEBAR_WIDTH_PX = 248;
export const MIN_CHAT_COLUMN_WIDTH_PX = 420;
export const MIN_RIGHT_PANE_WIDTH_PX = 320;
export const DEFAULT_RIGHT_PANE_WIDTH_PX = 460;
export const DIVIDER_WIDTH_PX = 1;
export const MAX_RIGHT_PANE_RATIO = 0.65;
export const NARROW_WORKBENCH_BREAKPOINT_PX = 1080;
export const RIGHT_PANE_WIDTH_STORAGE_KEY = "zach-agent:right-pane-width";

const MAX_PERSISTED_RIGHT_PANE_WIDTH_PX = 2400;

export interface RightPaneBounds {
  min: number;
  max: number;
}

/** 读取当前视口有效宽度（优先排除根滚动条后的 clientWidth，无布局环境回退 window.innerWidth）。 */
export function readViewportWidth(): number {
  if (typeof window === "undefined") return 1280;
  const docWidth = document.documentElement?.clientWidth ?? 0;
  return docWidth > 0 ? docWidth : window.innerWidth;
}

/** 计算当前主工作面（[data-canvas-sheet]）可用宽 S = W - L。 */
export function computeSheetWidth(viewportWidth: number, sidebarCollapsed: boolean): number {
  const safeViewport =
    Number.isFinite(viewportWidth) && viewportWidth > 0 ? Math.floor(viewportWidth) : 0;
  const sidebarWidth = sidebarCollapsed ? 0 : SIDEBAR_WIDTH_PX;
  return Math.max(0, safeViewport - sidebarWidth);
}

/** 判断窗口是否处于左栏与右栏严格互斥的窄屏区间（W < 1080px）。 */
export function isNarrowWorkbench(viewportWidth: number): boolean {
  return (
    Number.isFinite(viewportWidth) &&
    viewportWidth > 0 &&
    viewportWidth < NARROW_WORKBENCH_BREAKPOINT_PX
  );
}

/** 计算右栏在给定主工作面宽 S 下的合法渲染区间 [min, max]，保证中栏不少于 420px 且整窗零横向溢出。 */
export function computeRightPaneBounds(sheetWidth: number): RightPaneBounds {
  const safeSheet = Number.isFinite(sheetWidth) && sheetWidth > 0 ? Math.floor(sheetWidth) : 0;
  if (safeSheet <= 0) {
    return { min: MIN_RIGHT_PANE_WIDTH_PX, max: MIN_RIGHT_PANE_WIDTH_PX };
  }
  const byRatio = Math.floor(safeSheet * MAX_RIGHT_PANE_RATIO);
  const byChatMin = safeSheet - MIN_CHAT_COLUMN_WIDTH_PX - DIVIDER_WIDTH_PX;
  const upper = Math.max(0, Math.min(byRatio, byChatMin));
  const min = Math.min(MIN_RIGHT_PANE_WIDTH_PX, upper);
  return { min, max: upper };
}

/** 动态二次钳位右栏宽度：clamp(preferred, min(320, upper), upper)，不覆盖已保存偏好宽。 */
export function clampRightPaneWidth(preferredWidth: number, sheetWidth: number): number {
  const finitePref =
    Number.isFinite(preferredWidth) && preferredWidth > 0
      ? Math.round(preferredWidth)
      : DEFAULT_RIGHT_PANE_WIDTH_PX;
  if (!Number.isFinite(sheetWidth) || sheetWidth <= 0) {
    return Math.max(MIN_RIGHT_PANE_WIDTH_PX, finitePref);
  }
  const { min, max } = computeRightPaneBounds(sheetWidth);
  return Math.min(Math.max(finitePref, min), max);
}

/** 从 localStorage 读取上次保存的右栏偏好宽；异常或未保存时回退 460px。 */
export function readRightPanePreferredWidth(): number {
  try {
    const raw = window.localStorage.getItem(RIGHT_PANE_WIDTH_STORAGE_KEY);
    if (!raw || !/^\d+$/.test(raw)) return DEFAULT_RIGHT_PANE_WIDTH_PX;
    const parsed = Number.parseInt(raw, 10);
    if (
      !Number.isFinite(parsed) ||
      parsed < MIN_RIGHT_PANE_WIDTH_PX ||
      parsed > MAX_PERSISTED_RIGHT_PANE_WIDTH_PX
    ) {
      return DEFAULT_RIGHT_PANE_WIDTH_PX;
    }
    return parsed;
  } catch {
    return DEFAULT_RIGHT_PANE_WIDTH_PX;
  }
}

/** 持久化用户显式调整后的右栏偏好宽；受限存储环境静默降级不阻断交互。 */
export function saveRightPanePreferredWidth(width: number): void {
  if (!Number.isFinite(width)) return;
  const clamped = Math.min(
    MAX_PERSISTED_RIGHT_PANE_WIDTH_PX,
    Math.max(MIN_RIGHT_PANE_WIDTH_PX, Math.round(width)),
  );
  try {
    window.localStorage.setItem(RIGHT_PANE_WIDTH_STORAGE_KEY, String(clamped));
  } catch {
    // 浏览器隐私模式或禁用存储时仅保留当前会话内存态。
  }
}
