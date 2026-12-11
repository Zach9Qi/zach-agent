// 工作台可扩展面板（右侧 / 底部双停靠）几何钳位、1320px 窄屏互斥与偏好持久化（ADR-0026 第 1 节）。

import type { WorkbenchPaneDock } from "@/types/ui-navigation";

export const SIDEBAR_WIDTH_PX = 220;
export const TOP_BAR_HEIGHT_PX = 40;
export const OUTER_GUTTER_PX = 6;
export const PANE_GAP_PX = 8;

export const MIN_CHAT_COLUMN_WIDTH_PX = 420;
export const MIN_RIGHT_PANE_WIDTH_PX = 320;
export const DEFAULT_RIGHT_PANE_WIDTH_PX = 480;
export const MAX_RIGHT_PANE_RATIO = 0.65;
export const NARROW_WORKBENCH_BREAKPOINT_PX = 1320;

export const MIN_CHAT_HEIGHT_PX = 240;
export const MIN_BOTTOM_PANE_HEIGHT_PX = 160;
export const DEFAULT_BOTTOM_PANE_HEIGHT_PX = 260;
export const MAX_BOTTOM_PANE_RATIO = 0.6;

export const DEFAULT_RIGHT_PANE_DOCK: WorkbenchPaneDock = "right";

export const RIGHT_PANE_WIDTH_STORAGE_KEY = "zach-agent:right-pane-width";
export const RIGHT_PANE_HEIGHT_STORAGE_KEY = "zach-agent:right-pane-height";
export const RIGHT_PANE_DOCK_STORAGE_KEY = "zach-agent:right-pane-dock";

const MAX_PERSISTED_RIGHT_PANE_WIDTH_PX = 2400;
const MAX_PERSISTED_BOTTOM_PANE_HEIGHT_PX = 1600;

export interface RightPaneBounds {
  min: number;
  max: number;
}

/** 读取当前视口有效宽度（优先排除根滚动条后的 clientWidth，无布局环境回退 window.innerWidth）。 */
export function readViewportWidth(): number {
  if (typeof window === "undefined") return 1400;
  const docWidth = document.documentElement?.clientWidth ?? 0;
  return docWidth > 0 ? docWidth : window.innerWidth;
}

/** 读取当前视口有效高度（优先取 clientHeight，无布局环境回退 window.innerHeight）。 */
export function readViewportHeight(): number {
  if (typeof window === "undefined") return 860;
  const docHeight = document.documentElement?.clientHeight ?? 0;
  return docHeight > 0 ? docHeight : window.innerHeight;
}

/** 计算当前嵌面工作区可用宽 S：左栏展开时扣除左栏与右外缝，左栏收起时扣除左右外缝。 */
export function computeSheetWidth(viewportWidth: number, sidebarCollapsed: boolean): number {
  const safeViewport =
    Number.isFinite(viewportWidth) && viewportWidth > 0 ? Math.floor(viewportWidth) : 0;
  if (safeViewport <= 0) return 0;
  const occupied = sidebarCollapsed
    ? OUTER_GUTTER_PX * 2
    : SIDEBAR_WIDTH_PX + OUTER_GUTTER_PX;
  return Math.max(0, safeViewport - occupied);
}

/** 计算当前嵌面工作区可用高 H = V - 统一顶栏 - 底部外缝。 */
export function computeWorkspaceHeight(viewportHeight: number): number {
  const safeHeight =
    Number.isFinite(viewportHeight) && viewportHeight > 0 ? Math.floor(viewportHeight) : 0;
  if (safeHeight <= 0) return 0;
  return Math.max(0, safeHeight - TOP_BAR_HEIGHT_PX - OUTER_GUTTER_PX);
}

/** 判断窗口是否处于右停靠下左栏与右栏严格互斥的区间（W < 1320px）。 */
export function isNarrowWorkbench(viewportWidth: number): boolean {
  return (
    Number.isFinite(viewportWidth) &&
    viewportWidth > 0 &&
    viewportWidth < NARROW_WORKBENCH_BREAKPOINT_PX
  );
}

/** 计算右侧停靠在给定工作区宽 S 下的合法渲染区间 [min, max]，保证中栏不少于 420px 且整窗零横向溢出。 */
export function computeRightPaneBounds(sheetWidth: number): RightPaneBounds {
  const safeSheet = Number.isFinite(sheetWidth) && sheetWidth > 0 ? Math.floor(sheetWidth) : 0;
  if (safeSheet <= 0) {
    return { min: MIN_RIGHT_PANE_WIDTH_PX, max: MIN_RIGHT_PANE_WIDTH_PX };
  }
  const byRatio = Math.floor(safeSheet * MAX_RIGHT_PANE_RATIO);
  const byChatMin = safeSheet - MIN_CHAT_COLUMN_WIDTH_PX - PANE_GAP_PX;
  const upper = Math.max(0, Math.min(byRatio, byChatMin));
  const min = Math.min(MIN_RIGHT_PANE_WIDTH_PX, upper);
  return { min, max: upper };
}

/** 动态二次钳位右侧停靠宽度：clamp(preferred, min(320, upper), upper)，不覆盖已保存偏好宽。 */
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

/** 计算底部停靠在给定工作区高 H 下的合法渲染区间 [min, max]，保证上方对话区不少于 240px 且零纵向溢出。 */
export function computeBottomPaneBounds(workspaceHeight: number): RightPaneBounds {
  const safeHeight =
    Number.isFinite(workspaceHeight) && workspaceHeight > 0 ? Math.floor(workspaceHeight) : 0;
  if (safeHeight <= 0) {
    return { min: MIN_BOTTOM_PANE_HEIGHT_PX, max: MIN_BOTTOM_PANE_HEIGHT_PX };
  }
  const byRatio = Math.floor(safeHeight * MAX_BOTTOM_PANE_RATIO);
  const byChatMin = safeHeight - MIN_CHAT_HEIGHT_PX - PANE_GAP_PX;
  const upper = Math.max(0, Math.min(byRatio, byChatMin));
  const min = Math.min(MIN_BOTTOM_PANE_HEIGHT_PX, upper);
  return { min, max: upper };
}

/** 动态二次钳位底部停靠高度：clamp(preferred, min(160, upper), upper)，不覆盖已保存偏好高。 */
export function clampBottomPaneHeight(preferredHeight: number, workspaceHeight: number): number {
  const finitePref =
    Number.isFinite(preferredHeight) && preferredHeight > 0
      ? Math.round(preferredHeight)
      : DEFAULT_BOTTOM_PANE_HEIGHT_PX;
  if (!Number.isFinite(workspaceHeight) || workspaceHeight <= 0) {
    return Math.max(MIN_BOTTOM_PANE_HEIGHT_PX, finitePref);
  }
  const { min, max } = computeBottomPaneBounds(workspaceHeight);
  return Math.min(Math.max(finitePref, min), max);
}

/** 从 localStorage 读取上次保存的右停靠偏好宽；异常或未保存时回退 480px。 */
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

/** 持久化用户显式调整后的右停靠偏好宽；受限存储环境静默降级不阻断交互。 */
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

/** 从 localStorage 读取上次保存的底停靠偏好高；异常或未保存时回退 260px。 */
export function readRightPanePreferredHeight(): number {
  try {
    const raw = window.localStorage.getItem(RIGHT_PANE_HEIGHT_STORAGE_KEY);
    if (!raw || !/^\d+$/.test(raw)) return DEFAULT_BOTTOM_PANE_HEIGHT_PX;
    const parsed = Number.parseInt(raw, 10);
    if (
      !Number.isFinite(parsed) ||
      parsed < MIN_BOTTOM_PANE_HEIGHT_PX ||
      parsed > MAX_PERSISTED_BOTTOM_PANE_HEIGHT_PX
    ) {
      return DEFAULT_BOTTOM_PANE_HEIGHT_PX;
    }
    return parsed;
  } catch {
    return DEFAULT_BOTTOM_PANE_HEIGHT_PX;
  }
}

/** 持久化用户显式调整后的底停靠偏好高；受限存储环境静默降级不阻断交互。 */
export function saveRightPanePreferredHeight(height: number): void {
  if (!Number.isFinite(height)) return;
  const clamped = Math.min(
    MAX_PERSISTED_BOTTOM_PANE_HEIGHT_PX,
    Math.max(MIN_BOTTOM_PANE_HEIGHT_PX, Math.round(height)),
  );
  try {
    window.localStorage.setItem(RIGHT_PANE_HEIGHT_STORAGE_KEY, String(clamped));
  } catch {
    // 浏览器隐私模式或禁用存储时仅保留当前会话内存态。
  }
}

/** 从 localStorage 读取工作区面板停靠方位；非法值或未保存时回退 right。 */
export function readRightPaneDock(): WorkbenchPaneDock {
  try {
    const raw = window.localStorage.getItem(RIGHT_PANE_DOCK_STORAGE_KEY);
    if (raw === "right" || raw === "bottom") return raw;
    return DEFAULT_RIGHT_PANE_DOCK;
  } catch {
    return DEFAULT_RIGHT_PANE_DOCK;
  }
}

/** 持久化用户切换的工作区面板停靠方位。 */
export function saveRightPaneDock(dock: WorkbenchPaneDock): void {
  try {
    window.localStorage.setItem(RIGHT_PANE_DOCK_STORAGE_KEY, dock);
  } catch {
    // 浏览器隐私模式或禁用存储时仅保留当前会话内存态。
  }
}
