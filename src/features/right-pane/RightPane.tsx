import PanelBottom from "~icons/lucide/panel-bottom";
import PanelRight from "~icons/lucide/panel-right";
import { useId, useLayoutEffect, useRef, useState } from "react";
import type { KeyboardEvent, ReactNode } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import type { RightPaneModuleId, WorkbenchPaneDock } from "@/types/ui-navigation";

import { RightPaneResizer } from "./RightPaneResizer";

export interface RightPaneViewportRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface RightPaneModuleRenderContext {
  active: boolean;
  viewportRect: RightPaneViewportRect | null;
}

export interface RightPaneModuleDescriptor {
  id: RightPaneModuleId;
  label: string;
  /** 面板底面材质：终端模块使用 terminal 统一顶栏与主体底色，其余模块使用 canvas。 */
  surface?: "canvas" | "terminal";
  /** 可选模块自定义顶栏内容（如终端标签栏与新建/清屏操作），由 36px 面板头直接承载。 */
  headerContent?: ReactNode;
  /** 模块视口渲染函数，接收前台活跃态与稳定视口矩形。 */
  renderContent: (context: RightPaneModuleRenderContext) => ReactNode;
}

export interface RightPaneLayoutProps {
  dock: WorkbenchPaneDock;
  size: number;
  minSize: number;
  maxSize: number;
  onToggleDock: () => void;
  onPreviewSize: (nextSize: number | null) => void;
  onCommitSize: (nextSize: number) => void;
  onResetSize: () => void;
}

export interface RightPaneProps {
  open: boolean;
  /** 工作台当前是否处于可见前台（切入设置页时为 false，保持挂载但挂起视口矩形）。 */
  visible: boolean;
  modules: readonly RightPaneModuleDescriptor[];
  activeModuleId: RightPaneModuleId;
  visitedModuleIds: ReadonlySet<RightPaneModuleId>;
  layout: RightPaneLayoutProps;
  onSelectModule: (moduleId: RightPaneModuleId) => void;
  onViewportRectChange?: (rect: RightPaneViewportRect | null) => void;
}

function sameRect(a: RightPaneViewportRect | null, b: RightPaneViewportRect | null): boolean {
  if (a === b) return true;
  if (a === null || b === null) return false;
  return a.x === b.x && a.y === b.y && a.width === b.width && a.height === b.height;
}

// 可扩展嵌面工作面板壳层（支持右侧并排与底部宽幅切换，ADR-0026 第 1、5 节）：
// - 独立圆角嵌面（rounded-sm shadow-sheet），底色与模块主体统一，收起入口收敛至全局顶栏避免重复图标；
// - 36px 面板头仅在模块数 >= 2 时渲染切换段，最右提供一键切换右侧/底部停靠按钮；
// - 多模块与收起态维持 hidden + inert 后台保活与视口 DOMRect 观测。
export function RightPane({
  open,
  visible,
  modules,
  activeModuleId,
  visitedModuleIds,
  layout,
  onSelectModule,
  onViewportRectChange,
}: RightPaneProps) {
  const baseId = useId();
  const [viewportRect, setViewportRect] = useState<RightPaneViewportRect | null>(null);
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const lastRectRef = useRef<RightPaneViewportRect | null>(null);
  const onViewportRectChangeRef = useRef(onViewportRectChange);
  const tabRefs = useRef<Array<HTMLButtonElement | null>>([]);

  useLayoutEffect(() => {
    onViewportRectChangeRef.current = onViewportRectChange;
  });

  const activeModule = modules.find((mod) => mod.id === activeModuleId) ?? modules[0] ?? null;
  const hasMountedOnce = open || visitedModuleIds.size > 0;
  const isPaneForeground = open && visible && activeModule !== null;
  const isBottom = layout.dock === "bottom";

  useLayoutEffect(() => {
    const commitRect = (next: RightPaneViewportRect | null) => {
      if (sameRect(lastRectRef.current, next)) return;
      lastRectRef.current = next;
      setViewportRect(next);
      onViewportRectChangeRef.current?.(next);
    };

    if (!isPaneForeground) {
      commitRect(null);
      return;
    }

    const el = viewportRef.current;
    if (!el) return;

    const measure = () => {
      const rect = el.getBoundingClientRect();
      commitRect({
        x: Math.round(rect.x),
        y: Math.round(rect.y),
        width: Math.round(rect.width),
        height: Math.round(rect.height),
      });
    };

    measure();
    const observer = typeof ResizeObserver !== "undefined" ? new ResizeObserver(measure) : null;
    observer?.observe(el);
    window.addEventListener("resize", measure);
    return () => {
      observer?.disconnect();
      window.removeEventListener("resize", measure);
    };
  }, [isPaneForeground, layout.dock, layout.size, activeModule?.id]);

  if (activeModule === null || !hasMountedOnce) {
    return null;
  }

  const showModuleSwitcher = modules.length >= 2;
  const surfaceClass =
    activeModule.surface === "terminal" ? "bg-terminal-bg" : "bg-surface-canvas";
  const dockToggleLabel = isBottom ? "停靠到右侧" : "停靠到底部";

  function handleTabKeyDown(event: KeyboardEvent<HTMLButtonElement>, index: number) {
    let nextIndex: number | null = null;
    if (event.key === "ArrowRight") nextIndex = (index + 1) % modules.length;
    else if (event.key === "ArrowLeft") nextIndex = (index - 1 + modules.length) % modules.length;
    else if (event.key === "Home") nextIndex = 0;
    else if (event.key === "End") nextIndex = modules.length - 1;
    if (nextIndex === null) return;
    event.preventDefault();
    const nextModule = modules[nextIndex];
    if (!nextModule) return;
    onSelectModule(nextModule.id);
    tabRefs.current[nextIndex]?.focus();
  }

  return (
    <>
      {open && (
        <RightPaneResizer
          orientation={isBottom ? "horizontal" : "vertical"}
          currentSize={layout.size}
          minSize={layout.minSize}
          maxSize={layout.maxSize}
          onPreviewSize={layout.onPreviewSize}
          onCommitSize={layout.onCommitSize}
          onResetSize={layout.onResetSize}
        />
      )}
      <aside
        data-right-pane
        data-right-pane-dock={layout.dock}
        aria-label={isBottom ? "底部工作面板" : "右侧工作面板"}
        hidden={!open}
        inert={!open || undefined}
        style={{
          width: isBottom ? undefined : `${layout.size}px`,
          height: isBottom ? `${layout.size}px` : undefined,
        }}
        className={cn(
          "min-h-0 min-w-0 shrink-0 flex-col overflow-hidden rounded-sm shadow-sheet",
          surfaceClass,
          open ? "flex" : "hidden",
        )}
      >
        <div
          data-right-pane-header
          className="flex h-9 shrink-0 items-center gap-1.5 border-b border-hairline px-2.5 select-none"
        >
          {showModuleSwitcher ? (
            <div
              role="tablist"
              aria-label="工作面板模块"
              className="flex shrink-0 items-center gap-0.5 rounded-sm bg-control-track p-0.5 control-track-inset"
            >
              {modules.map((mod, index) => {
                const selected = mod.id === activeModule.id;
                return (
                  <button
                    key={mod.id}
                    ref={(el) => {
                      tabRefs.current[index] = el;
                    }}
                    id={`${baseId}-tab-${mod.id}`}
                    type="button"
                    role="tab"
                    aria-selected={selected}
                    aria-controls={`${baseId}-panel-${mod.id}`}
                    tabIndex={selected ? 0 : -1}
                    onClick={() => onSelectModule(mod.id)}
                    onKeyDown={(event) => handleTabKeyDown(event, index)}
                    className={cn(
                      "inline-flex h-6 items-center rounded-xs px-2 text-meta font-medium transition-colors duration-140 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent",
                      selected
                        ? "bg-control-active text-fg control-thumb-raised"
                        : "text-fg-secondary hover:text-fg",
                    )}
                  >
                    {mod.label}
                  </button>
                );
              })}
            </div>
          ) : null}

          <div className="flex min-w-0 flex-1 items-center overflow-hidden">
            {activeModule.headerContent ??
              (!showModuleSwitcher ? (
                <span className="truncate px-1 text-meta font-medium text-fg-secondary">
                  {activeModule.label}
                </span>
              ) : null)}
          </div>

          <span aria-hidden className="h-3.5 w-px shrink-0 bg-hairline" />

          <Button
            size="icon-sm"
            aria-label={dockToggleLabel}
            title={dockToggleLabel}
            className="shrink-0"
            onClick={layout.onToggleDock}
          >
            {isBottom ? (
              <PanelRight size={14} strokeWidth={1.6} aria-hidden />
            ) : (
              <PanelBottom size={14} strokeWidth={1.6} aria-hidden />
            )}
          </Button>
        </div>

        <div
          ref={viewportRef}
          data-right-pane-viewport
          data-viewport-width={viewportRect?.width}
          data-viewport-height={viewportRect?.height}
          className="relative flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden"
        >
          {modules.map((mod) => {
            const isActive = mod.id === activeModule.id;
            if (!isActive && !visitedModuleIds.has(mod.id)) {
              return null;
            }
            const isForeground = isPaneForeground && isActive;
            return (
              <div
                key={mod.id}
                id={`${baseId}-panel-${mod.id}`}
                data-right-pane-module={mod.id}
                role={showModuleSwitcher ? "tabpanel" : undefined}
                aria-labelledby={showModuleSwitcher ? `${baseId}-tab-${mod.id}` : undefined}
                hidden={!isActive}
                inert={!isActive || undefined}
                className={cn(
                  "min-h-0 min-w-0 flex-1 flex-col overflow-hidden",
                  isActive ? "flex" : "hidden",
                )}
              >
                {mod.renderContent({
                  active: isForeground,
                  viewportRect: isForeground ? viewportRect : null,
                })}
              </div>
            );
          })}
        </div>
      </aside>
    </>
  );
}
