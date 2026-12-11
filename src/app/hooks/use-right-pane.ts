import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";

import {
  clampBottomPaneHeight,
  clampRightPaneWidth,
  computeBottomPaneBounds,
  computeRightPaneBounds,
  computeSheetWidth,
  computeWorkspaceHeight,
  DEFAULT_BOTTOM_PANE_HEIGHT_PX,
  DEFAULT_RIGHT_PANE_WIDTH_PX,
  isNarrowWorkbench,
  readRightPaneDock,
  readRightPanePreferredHeight,
  readRightPanePreferredWidth,
  readViewportHeight,
  readViewportWidth,
  saveRightPaneDock,
  saveRightPanePreferredHeight,
  saveRightPanePreferredWidth,
  type RightPaneBounds,
} from "@/features/right-pane/right-pane-layout";
import type { RightPaneViewportRect } from "@/features/right-pane/RightPane";
import type { Platform } from "@/types/ipc-common";
import type { RightPaneModuleId, WorkbenchPaneDock, WorkbenchView } from "@/types/ui-navigation";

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
  dock: WorkbenchPaneDock;
  activeModuleId: RightPaneModuleId;
  visitedModuleIds: ReadonlySet<RightPaneModuleId>;
  renderedSize: number;
  bounds: RightPaneBounds;
  toggle: () => void;
  close: () => void;
  toggleDock: () => void;
  openModule: (moduleId: RightPaneModuleId) => void;
  selectModule: (moduleId: RightPaneModuleId) => void;
  previewSize: (nextSize: number | null) => void;
  commitSize: (nextSize: number) => void;
  resetSize: () => void;
  handleToggleSidebar: () => void;
  handleViewportRectChange: (rect: RightPaneViewportRect | null) => void;
  getViewportRect: () => RightPaneViewportRect | null;
}

interface ViewportSize {
  width: number;
  height: number;
}

function readViewportSize(): ViewportSize {
  return {
    width: readViewportWidth(),
    height: readViewportHeight(),
  };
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
 * 顶层可扩展工作面板编排 hook（ADR-0026 第 1 节）：
 * 管理冷启动默认收起、右侧/底部双停靠切换与持久化、Ctrl/Cmd+J 快捷键、
 * 宽高二次钳位、右停靠 < 1320px 双向窄屏互斥（底停靠与左栏无冲突并存）及视口 DOMRect 引用。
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

  const [viewportSize, setViewportSize] = useState<ViewportSize>(() => readViewportSize());
  const [open, setOpen] = useState(false);
  const [dock, setDock] = useState<WorkbenchPaneDock>(() => readRightPaneDock());
  const [preferredWidth, setPreferredWidth] = useState<number>(() => readRightPanePreferredWidth());
  const [preferredHeight, setPreferredHeight] = useState<number>(() =>
    readRightPanePreferredHeight(),
  );
  const [dragSize, setDragSize] = useState<number | null>(null);
  const [requestedModuleId, setRequestedModuleId] = useState<RightPaneModuleId>(fallbackModuleId);
  const [visitedModuleIds, setVisitedModuleIds] = useState<ReadonlySet<RightPaneModuleId>>(
    () => new Set(),
  );

  const viewportRectRef = useRef<RightPaneViewportRect | null>(null);
  const openRef = useRef(open);
  const dockRef = useRef(dock);
  const sidebarCollapsedRef = useRef(sidebarCollapsed);
  const setSidebarCollapsedRef = useRef(setSidebarCollapsed);
  // 仅记录因右停靠 < 1320px 被动收折的左栏，收起右栏、切底停靠或拉宽回 >= 1320px 时自动恢复，不覆盖用户手动收折。
  const autoCollapsedSidebarRef = useRef(false);

  const activeModuleId = moduleIds.includes(requestedModuleId)
    ? requestedModuleId
    : fallbackModuleId;
  const effectiveOpen = hasModules && open;

  useLayoutEffect(() => {
    openRef.current = effectiveOpen;
    dockRef.current = dock;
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

  // 规则 ②：右停靠已展开且窗口拖窄跨过 1320px 时自动收折左栏；拉宽回 >= 1320px 时自动恢复此前被动收折的左栏。
  // 面板收起时跳过 viewportSize 回写，避免快速拖拽缩放窗体期间每像素触发顶层工作台整树重渲染。
  useEffect(() => {
    const handleResize = () => {
      if (!openRef.current) return;
      const next = readViewportSize();
      setViewportSize(next);
      if (dockRef.current === "right") {
        if (isNarrowWorkbench(next.width) && !sidebarCollapsedRef.current) {
          autoCollapsedSidebarRef.current = true;
          setSidebarCollapsedRef.current(true);
        } else if (
          !isNarrowWorkbench(next.width) &&
          autoCollapsedSidebarRef.current &&
          sidebarCollapsedRef.current
        ) {
          autoCollapsedSidebarRef.current = false;
          setSidebarCollapsedRef.current(false);
        }
      }
    };
    window.addEventListener("resize", handleResize);
    return () => {
      window.removeEventListener("resize", handleResize);
    };
  }, []);

  // 规则 ①：手动展开工作面板时，若当前为右停靠且窗宽 < 1320px 则自动收折左栏；收起时恢复被动收折的左栏。
  const toggle = useCallback(() => {
    if (!hasModules) return;
    if (openRef.current) {
      setOpen(false);
      if (autoCollapsedSidebarRef.current && sidebarCollapsedRef.current) {
        autoCollapsedSidebarRef.current = false;
        setSidebarCollapsedRef.current(false);
      }
      return;
    }
    const current = readViewportSize();
    setViewportSize(current);
    if (
      dockRef.current === "right" &&
      isNarrowWorkbench(current.width) &&
      !sidebarCollapsedRef.current
    ) {
      autoCollapsedSidebarRef.current = true;
      setSidebarCollapsedRef.current(true);
    }
    markVisited(activeModuleId);
    setOpen(true);
  }, [activeModuleId, hasModules, markVisited]);

  const close = useCallback(() => {
    setOpen(false);
    if (autoCollapsedSidebarRef.current && sidebarCollapsedRef.current) {
      autoCollapsedSidebarRef.current = false;
      setSidebarCollapsedRef.current(false);
    }
  }, []);

  // 在右侧并排与底部宽幅间一键切换停靠方位并持久化；切入右停靠且窗宽 < 1320px 自动收折左栏，切入底停靠自动恢复。
  const toggleDock = useCallback(() => {
    const nextDock: WorkbenchPaneDock = dockRef.current === "right" ? "bottom" : "right";
    const current = readViewportSize();
    setDragSize(null);
    setViewportSize(current);
    if (
      nextDock === "right" &&
      openRef.current &&
      isNarrowWorkbench(current.width) &&
      !sidebarCollapsedRef.current
    ) {
      autoCollapsedSidebarRef.current = true;
      setSidebarCollapsedRef.current(true);
    } else if (
      nextDock === "bottom" &&
      autoCollapsedSidebarRef.current &&
      sidebarCollapsedRef.current
    ) {
      autoCollapsedSidebarRef.current = false;
      setSidebarCollapsedRef.current(false);
    }
    setDock(nextDock);
    saveRightPaneDock(nextDock);
  }, []);

  // 显式展开并切换至指定模块（供时间轴「在终端中查看/接管」一键直达），右停靠同样遵守 < 1320px 互斥。
  const openModule = useCallback(
    (moduleId: RightPaneModuleId) => {
      if (!hasModules || !moduleIds.includes(moduleId)) return;
      if (!openRef.current) {
        const current = readViewportSize();
        setViewportSize(current);
        if (
          dockRef.current === "right" &&
          isNarrowWorkbench(current.width) &&
          !sidebarCollapsedRef.current
        ) {
          autoCollapsedSidebarRef.current = true;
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

  // 规则 ③：统一顶栏的侧栏开关；手动切换即清除被动收折标记；窗宽 < 1320px 且右停靠展开态下展开侧栏自动互斥收起右栏。
  const handleToggleSidebar = useCallback(() => {
    autoCollapsedSidebarRef.current = false;
    if (!sidebarCollapsedRef.current) {
      setSidebarCollapsedRef.current(true);
      return;
    }
    const current = readViewportSize();
    setViewportSize(current);
    if (dockRef.current === "right" && isNarrowWorkbench(current.width) && openRef.current) {
      setOpen(false);
    }
    setSidebarCollapsedRef.current(false);
  }, []);

  // 对话视图下监听 Ctrl/Cmd + J 切换工作面板，无注册模块、设置页或模态弹窗开启时不触发。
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

  const sheetWidth = computeSheetWidth(viewportSize.width, sidebarCollapsed);
  const workspaceHeight = computeWorkspaceHeight(viewportSize.height);
  const bounds =
    dock === "right"
      ? computeRightPaneBounds(sheetWidth)
      : computeBottomPaneBounds(workspaceHeight);
  const renderedSize =
    dock === "right"
      ? clampRightPaneWidth(dragSize ?? preferredWidth, sheetWidth)
      : clampBottomPaneHeight(dragSize ?? preferredHeight, workspaceHeight);

  const previewSize = useCallback(
    (nextSize: number | null) => {
      if (nextSize === null) {
        setDragSize(null);
        return;
      }
      setDragSize(
        dock === "right"
          ? clampRightPaneWidth(nextSize, sheetWidth)
          : clampBottomPaneHeight(nextSize, workspaceHeight),
      );
    },
    [dock, sheetWidth, workspaceHeight],
  );

  const commitSize = useCallback(
    (nextSize: number) => {
      setDragSize(null);
      if (dock === "right") {
        const clamped = clampRightPaneWidth(nextSize, sheetWidth);
        setPreferredWidth(clamped);
        saveRightPanePreferredWidth(clamped);
      } else {
        const clamped = clampBottomPaneHeight(nextSize, workspaceHeight);
        setPreferredHeight(clamped);
        saveRightPanePreferredHeight(clamped);
      }
    },
    [dock, sheetWidth, workspaceHeight],
  );

  const resetSize = useCallback(() => {
    setDragSize(null);
    if (dock === "right") {
      setPreferredWidth(DEFAULT_RIGHT_PANE_WIDTH_PX);
      saveRightPanePreferredWidth(DEFAULT_RIGHT_PANE_WIDTH_PX);
    } else {
      setPreferredHeight(DEFAULT_BOTTOM_PANE_HEIGHT_PX);
      saveRightPanePreferredHeight(DEFAULT_BOTTOM_PANE_HEIGHT_PX);
    }
  }, [dock]);

  const handleViewportRectChange = useCallback((rect: RightPaneViewportRect | null) => {
    viewportRectRef.current = rect;
  }, []);

  const getViewportRect = useCallback(() => viewportRectRef.current, []);

  return {
    hasModules,
    open: effectiveOpen,
    dock,
    activeModuleId,
    visitedModuleIds,
    renderedSize,
    bounds,
    toggle,
    close,
    toggleDock,
    openModule,
    selectModule,
    previewSize,
    commitSize,
    resetSize,
    handleToggleSidebar,
    handleViewportRectChange,
    getViewportRect,
  };
}
