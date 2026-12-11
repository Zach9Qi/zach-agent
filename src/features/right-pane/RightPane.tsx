import { PanelRightClose } from "lucide-react";
import { useId, useLayoutEffect, useRef, useState } from "react";
import type { KeyboardEvent, ReactNode } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import type { RightPaneModuleId } from "@/types/ui-navigation";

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
  /** 可选模块自定义顶栏内容（如终端标签栏与新建/清屏操作），由 36px 面板头直接承载。 */
  headerContent?: ReactNode;
  /** 模块视口渲染函数，接收前台活跃态与稳定视口矩形。 */
  renderContent: (context: RightPaneModuleRenderContext) => ReactNode;
}

export interface RightPaneLayoutProps {
  width: number;
  minWidth: number;
  maxWidth: number;
  onPreviewWidth: (nextWidth: number | null) => void;
  onCommitWidth: (nextWidth: number) => void;
  onResetWidth: () => void;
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
  onClose: () => void;
  onViewportRectChange?: (rect: RightPaneViewportRect | null) => void;
}

function sameRect(a: RightPaneViewportRect | null, b: RightPaneViewportRect | null): boolean {
  if (a === b) return true;
  if (a === null || b === null) return false;
  return a.x === b.x && a.y === b.y && a.width === b.width && a.height === b.height;
}

// 右侧按需可扩展工作面板壳层（ADR-0026 第 1、5 节）：
// 含 36px 独立面板头（仅模块数 >= 2 时渲染模块切换段）、多模块 hidden + inert 后台保活与视口 DOMRect 观测。
export function RightPane({
  open,
  visible,
  modules,
  activeModuleId,
  visitedModuleIds,
  layout,
  onSelectModule,
  onClose,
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
  }, [isPaneForeground, layout.width, activeModule?.id]);

  if (activeModule === null || !hasMountedOnce) {
    return null;
  }

  const showModuleSwitcher = modules.length >= 2;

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
          currentWidth={layout.width}
          minWidth={layout.minWidth}
          maxWidth={layout.maxWidth}
          onPreviewWidth={layout.onPreviewWidth}
          onCommitWidth={layout.onCommitWidth}
          onResetWidth={layout.onResetWidth}
        />
      )}
      <aside
        data-right-pane
        aria-label="右侧工作面板"
        hidden={!open}
        inert={!open || undefined}
        style={{ width: `${layout.width}px` }}
        className={cn(
          "min-h-0 shrink-0 flex-col overflow-hidden bg-surface-canvas",
          open ? "flex" : "hidden",
        )}
      >
        <div
          data-right-pane-header
          className="flex h-9 shrink-0 items-center gap-2 border-b border-hairline bg-surface-canvas px-2 select-none"
        >
          {showModuleSwitcher ? (
            <div
              role="tablist"
              aria-label="右侧面板模块"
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

          <Button
            size="icon-sm"
            aria-label="收起右侧面板"
            title="收起右侧面板"
            className="shrink-0"
            onClick={onClose}
          >
            <PanelRightClose size={14} strokeWidth={1.6} aria-hidden />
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
