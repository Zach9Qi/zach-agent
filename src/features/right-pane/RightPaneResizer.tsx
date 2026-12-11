import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { KeyboardEvent, PointerEvent } from "react";

import { cn } from "@/lib/cn";

const KEYBOARD_STEP_PX = 24;
const KEYBOARD_FAST_STEP_PX = 64;

export interface RightPaneResizerProps {
  currentWidth: number;
  minWidth: number;
  maxWidth: number;
  onPreviewWidth: (nextWidth: number | null) => void;
  onCommitWidth: (nextWidth: number) => void;
  onResetWidth: () => void;
}

interface DragState {
  startX: number;
  startWidth: number;
  lastWidth: number;
  moved: boolean;
}

function clampRange(value: number, min: number, max: number): number {
  return Math.min(Math.max(Math.round(value), min), max);
}

// 中/右栏 1px 分隔线与 7px 绝对定位拖拽热区（ADR-0026 第 1 节）：
// 布局中严格占宽 D = 1px，支持指针拖动、键盘微调与双击复位，悬停/聚焦/拖动高亮 bg-accent。
export function RightPaneResizer({
  currentWidth,
  minWidth,
  maxWidth,
  onPreviewWidth,
  onCommitWidth,
  onResetWidth,
}: RightPaneResizerProps) {
  const [dragging, setDragging] = useState(false);
  const dragRef = useRef<DragState | null>(null);
  const latestRef = useRef({ minWidth, maxWidth, onPreviewWidth, onCommitWidth });

  useLayoutEffect(() => {
    latestRef.current = { minWidth, maxWidth, onPreviewWidth, onCommitWidth };
  });

  useEffect(() => {
    if (!dragging) return;

    const handlePointerMove = (event: globalThis.PointerEvent) => {
      const drag = dragRef.current;
      if (!drag) return;
      if (event.clientX === drag.startX && !drag.moved) return;
      drag.moved = true;
      const { minWidth: min, maxWidth: max, onPreviewWidth: preview } = latestRef.current;
      const nextWidth = clampRange(drag.startWidth + (drag.startX - event.clientX), min, max);
      drag.lastWidth = nextWidth;
      preview(nextWidth);
    };

    const handlePointerUp = () => {
      const drag = dragRef.current;
      dragRef.current = null;
      setDragging(false);
      if (drag?.moved) {
        latestRef.current.onCommitWidth(drag.lastWidth);
      } else if (drag) {
        latestRef.current.onPreviewWidth(null);
      }
    };

    const handlePointerCancel = () => {
      const drag = dragRef.current;
      dragRef.current = null;
      setDragging(false);
      if (drag) {
        latestRef.current.onPreviewWidth(null);
      }
    };

    window.addEventListener("pointermove", handlePointerMove);
    window.addEventListener("pointerup", handlePointerUp);
    window.addEventListener("pointercancel", handlePointerCancel);
    return () => {
      window.removeEventListener("pointermove", handlePointerMove);
      window.removeEventListener("pointerup", handlePointerUp);
      window.removeEventListener("pointercancel", handlePointerCancel);
    };
  }, [dragging]);

  function handlePointerDown(event: PointerEvent<HTMLDivElement>) {
    if (event.button !== 0) return;
    event.preventDefault();
    dragRef.current = {
      startX: event.clientX,
      startWidth: currentWidth,
      lastWidth: currentWidth,
      moved: false,
    };
    try {
      event.currentTarget.setPointerCapture?.(event.pointerId);
    } catch {
      // 合成指针事件无活动 pointerId 时退回 window 级监听。
    }
    setDragging(true);
  }

  function handleKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    const step = event.shiftKey ? KEYBOARD_FAST_STEP_PX : KEYBOARD_STEP_PX;
    if (event.key === "ArrowLeft") {
      event.preventDefault();
      onCommitWidth(clampRange(currentWidth + step, minWidth, maxWidth));
    } else if (event.key === "ArrowRight") {
      event.preventDefault();
      onCommitWidth(clampRange(currentWidth - step, minWidth, maxWidth));
    } else if (event.key === "Home") {
      event.preventDefault();
      onCommitWidth(maxWidth);
    } else if (event.key === "End") {
      event.preventDefault();
      onCommitWidth(minWidth);
    }
  }

  return (
    <div className="relative w-px shrink-0 bg-hairline select-none">
      <div
        role="separator"
        tabIndex={0}
        aria-orientation="vertical"
        aria-label="调整右侧面板宽度"
        aria-valuemin={minWidth}
        aria-valuemax={maxWidth}
        aria-valuenow={currentWidth}
        data-right-pane-resizer
        onPointerDown={handlePointerDown}
        onDoubleClick={onResetWidth}
        onKeyDown={handleKeyDown}
        className="group absolute inset-y-0 -left-[3px] z-10 flex w-[7px] cursor-col-resize items-stretch justify-center focus-visible:outline-none"
      >
        <span
          aria-hidden
          className={cn(
            "h-full w-[2px] transition-colors duration-140",
            dragging
              ? "bg-accent"
              : "bg-transparent group-hover:bg-accent group-focus-visible:bg-accent",
          )}
        />
      </div>
    </div>
  );
}
