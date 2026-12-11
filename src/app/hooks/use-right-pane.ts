import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";

import {
  clampRightPaneWidth,
  computeRightPaneBounds,
  computeSheetWidth,
  DEFAULT_RIGHT_PANE_WIDTH_PX,
  isNarrowWorkbench,
  readRightPanePreferredWidth,
  readViewportWidth,
  saveRightPanePreferredWidth,
  type RightPaneBounds,
} from "@/features/right-pane/right-pane-layout";
import type { RightPaneViewportRect } from "@/features/right-pane/RightPane";
import type { Platform } from "@/types/ipc-common";
import type { RightPaneModuleId, WorkbenchView } from "@/types/ui-navigation";

export interface UseRightPaneOptions {
  view: WorkbenchView;
  platform: Platform | null;
  moduleIds: readonly RightPaneModuleId[];
  sidebarCollapsed: boolean;
  setSidebarCollapsed: (collapsed: boolean) => void;
  /** 存在模态对话框等阻塞层时暂停 Ctrl/Cmd+J 快捷键。 */
  shortcutDisabled?: boolean;
}

export interface RightPaneController {
  hasModules: boolean;
  open: boolean;
  activeModuleId: RightPaneModuleId;
  visitedModuleIds: ReadonlySet<RightPaneModuleId>;
  renderedWidth: number;
  bounds: RightPaneBounds;
  toggle: () => void;
  close: () => void;
  openModule: (moduleId: RightPaneModuleId) => void;
  selectModule: (moduleId: RightPaneModuleId) => void;
  previewWidth: (nextWidth: number | null) => void;
  commitWidth: (nextWidth: number) => void;
  resetWidth: () => void;
  handleExpandSidebar: () => void;
  handleViewportRectChange: (rect: RightPaneViewportRect | null) => void;
  getViewportRect: () => RightPaneViewportRect | null;
}

function matchesRightPaneShortcut(event: KeyboardEvent, platform: Platform | null): boolean {
  if (event.defaultPrevented || event.isComposing || event.repeat) return false;
  if (event.altKey || event.shiftKey) return false;
  if (event.key.toLowerCase() !== "j") return false;
  if (platform === "macos") return event.metaKey && !event.ctrlKey;
  if (platform === null) return event.ctrlKey !== event.metaKey;
  return event.ctrlKey && !event.metaKey;
}

/**
 * 顶层右侧工作面板编排 hook（ADR-0026 第 1 节）：
 * 管理冷启动默认收起、Ctrl/Cmd+J 快捷键、宽度二次钳位与持久化、1080px 双向窄屏互斥及视口 DOMRect 引用。
 */
export function useRightPane({
  view,
  platform,
  moduleIds,
  sidebarCollapsed,
  setSidebarCollapsed,
  shortcutDisabled = false,
}: UseRightPaneOptions): RightPaneController {
  const hasModules = moduleIds.length > 0;
  const fallbackModuleId: RightPaneModuleId = moduleIds[0] ?? "terminal";

  const [viewportWidth, setViewportWidth] = useState<number>(() => readViewportWidth());
  const [open, setOpen] = useState(false);
  const [preferredWidth, setPreferredWidth] = useState<number>(() => readRightPanePreferredWidth());
  const [dragWidth, setDragWidth] = useState<number | null>(null);
  const [requestedModuleId, setRequestedModuleId] = useState<RightPaneModuleId>(fallbackModuleId);
  const [visitedModuleIds, setVisitedModuleIds] = useState<ReadonlySet<RightPaneModuleId>>(
    () => new Set(),
  );

  const viewportRectRef = useRef<RightPaneViewportRect | null>(null);
  const openRef = useRef(open);
  const sidebarCollapsedRef = useRef(sidebarCollapsed);
  const setSidebarCollapsedRef = useRef(setSidebarCollapsed);

  const activeModuleId = moduleIds.includes(requestedModuleId)
    ? requestedModuleId
    : fallbackModuleId;
  const effectiveOpen = hasModules && open;

  useLayoutEffect(() => {
    openRef.current = effectiveOpen;
    sidebarCollapsedRef.current = sidebarCollapsed;
    setSidebarCollapsedRef.current = setSidebarCollapsed;
  });

  const markVisited = useCallback((id: RightPaneModuleId) => {
    setVisitedModuleIds((prev) => {
      if (prev.has(id)) return prev;
      const next = new Set(prev);
      next.add(id);
      return next;
    });
  }, []);

  // 规则 ②：右栏已展开且窗口拖窄跨过 1080px 时自动收折左栏，切设置页期间同样生效防返回溢出。
  // 右栏收起时跳过 viewportWidth 回写，避免快速拖拽缩放窗体期间每像素触发顶层工作台整树重渲染。
  useEffect(() => {
    const handleResize = () => {
      if (!openRef.current) return;
      const nextWidth = readViewportWidth();
      setViewportWidth(nextWidth);
      if (isNarrowWorkbench(nextWidth) && !sidebarCollapsedRef.current) {
        setSidebarCollapsedRef.current(true);
      }
    };
    window.addEventListener("resize", handleResize);
    return () => {
      window.removeEventListener("resize", handleResize);
    };
  }, []);

  // 规则 ①：手动展开右栏时，若当前窗宽 < 1080px 则自动收折左栏。
  const toggle = useCallback(() => {
    if (!hasModules) return;
    if (openRef.current) {
      setOpen(false);
      return;
    }
    const currentWidth = readViewportWidth();
    setViewportWidth(currentWidth);
    if (isNarrowWorkbench(currentWidth) && !sidebarCollapsedRef.current) {
      setSidebarCollapsedRef.current(true);
    }
    markVisited(activeModuleId);
    setOpen(true);
  }, [activeModuleId, hasModules, markVisited]);

  const close = useCallback(() => {
    setOpen(false);
  }, []);

  // 显式展开并切换至指定模块（供时间轴「在终端中查看/接管」一键直达），同样遵守 < 1080px 窄屏左栏互斥。
  const openModule = useCallback(
    (moduleId: RightPaneModuleId) => {
      if (!hasModules || !moduleIds.includes(moduleId)) return;
      if (!openRef.current) {
        const currentWidth = readViewportWidth();
        setViewportWidth(currentWidth);
        if (isNarrowWorkbench(currentWidth) && !sidebarCollapsedRef.current) {
          setSidebarCollapsedRef.current(true);
        }
      }
      setRequestedModuleId(moduleId);
      markVisited(moduleId);
      setOpen(true);
    },
    [hasModules, markVisited, moduleIds],
  );

  const selectModule = useCallback(
    (moduleId: RightPaneModuleId) => {
      if (!moduleIds.includes(moduleId)) return;
      setRequestedModuleId(moduleId);
      markVisited(moduleId);
    },
    [markVisited, moduleIds],
  );

  // 规则 ③：窗宽 < 1080px 且右栏展开态下点击 TitleBar「展开侧栏」时自动互斥收起右栏。
  const handleExpandSidebar = useCallback(() => {
    const currentWidth = readViewportWidth();
    setViewportWidth(currentWidth);
    if (isNarrowWorkbench(currentWidth) && openRef.current) {
      setOpen(false);
    }
    setSidebarCollapsedRef.current(false);
  }, []);

  // 对话视图下监听 Ctrl/Cmd + J 切换右栏，无注册模块、设置页或模态弹窗开启时不触发。
  useEffect(() => {
    if (view !== "chat" || !hasModules || shortcutDisabled) return;
    const handleKeyDown = (event: KeyboardEvent) => {
      if (!matchesRightPaneShortcut(event, platform)) return;
      event.preventDefault();
      toggle();
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => {
      window.removeEventListener("keydown", handleKeyDown);
    };
  }, [hasModules, platform, shortcutDisabled, toggle, view]);

  const sheetWidth = computeSheetWidth(viewportWidth, sidebarCollapsed);
  const bounds = computeRightPaneBounds(sheetWidth);
  const renderedWidth = clampRightPaneWidth(dragWidth ?? preferredWidth, sheetWidth);

  const previewWidth = useCallback(
    (nextWidth: number | null) => {
      setDragWidth(nextWidth === null ? null : clampRightPaneWidth(nextWidth, sheetWidth));
    },
    [sheetWidth],
  );

  const commitWidth = useCallback(
    (nextWidth: number) => {
      const clamped = clampRightPaneWidth(nextWidth, sheetWidth);
      setDragWidth(null);
      setPreferredWidth(clamped);
      saveRightPanePreferredWidth(clamped);
    },
    [sheetWidth],
  );

  const resetWidth = useCallback(() => {
    setDragWidth(null);
    setPreferredWidth(DEFAULT_RIGHT_PANE_WIDTH_PX);
    saveRightPanePreferredWidth(DEFAULT_RIGHT_PANE_WIDTH_PX);
  }, []);

  const handleViewportRectChange = useCallback((rect: RightPaneViewportRect | null) => {
    viewportRectRef.current = rect;
  }, []);

  const getViewportRect = useCallback(() => viewportRectRef.current, []);

  return {
    hasModules,
    open: effectiveOpen,
    activeModuleId,
    visitedModuleIds,
    renderedWidth,
    bounds,
    toggle,
    close,
    openModule,
    selectModule,
    previewWidth,
    commitWidth,
    resetWidth,
    handleExpandSidebar,
    handleViewportRectChange,
    getViewportRect,
  };
}
