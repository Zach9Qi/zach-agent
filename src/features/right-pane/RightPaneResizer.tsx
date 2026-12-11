import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { KeyboardEvent, PointerEvent } from "react";

import { cn } from "@/lib/cn";

const KEYBOARD_STEP_PX = 24;
const KEYBOARD_FAST_STEP_PX = 64;

export type ResizerOrientation = "vertical" | "horizontal";

export interface RightPaneResizerProps {
  orientation: ResizerOrientation;
  currentSize: number;
  minSize: number;
  maxSize: number;
  onPreviewSize: (nextSize: number | null) => void;
  onCommitSize: (nextSize: number) => void;
  onResetSize: () => void;
}

interface DragState {
  startPos: number;
  startSize: number;
  lastSize: number;
  moved: boolean;
}

function clampRange(value: number, min: number, max: number): number {
  return Math.min(Math.max(Math.round(value), min), max);
}

// 嵌面工作区间的 8px 底座缝隙拖拽手柄（vertical 用于右侧停靠调宽，horizontal 用于底部停靠调高）：
// 空闲态透明自然露出底座色，悬停/聚焦/拖动点亮居中 2px 青瓷松石细条，支持指针拖动、键盘微调与双击复位。
export function RightPaneResizer({
  orientation,
  currentSize,
  minSize,
  maxSize,
  onPreviewSize,
  onCommitSize,
  onResetSize,
}: RightPaneResizerProps) {
  const [dragging, setDragging] = useState(false);
  const dragRef = useRef<DragState | null>(null);
  const latestRef = useRef({ orientation, minSize, maxSize, onPreviewSize, onCommitSize });

  useLayoutEffect(() => {
    latestRef.current = { orientation, minSize, maxSize, onPreviewSize, onCommitSize };
  });

  useEffect(() => {
    if (!dragging) return;

    const handlePointerMove = (event: globalThis.PointerEvent) => {
      const drag = dragRef.current;
      if (!drag) return;
      const { orientation: dir, minSize: min, maxSize: max, onPreviewSize: preview } =
        latestRef.current;
      const currentPos = dir === "vertical" ? event.clientX : event.clientY;
      if (currentPos === drag.startPos && !drag.moved) return;
      drag.moved = true;
      const nextSize = clampRange(drag.startSize + (drag.startPos - currentPos), min, max);
      drag.lastSize = nextSize;
      preview(nextSize);
    };

    const handlePointerUp = () => {
      const drag = dragRef.current;
      dragRef.current = null;
      setDragging(false);
      if (drag?.moved) {
        latestRef.current.onCommitSize(drag.lastSize);
      } else if (drag) {
        latestRef.current.onPreviewSize(null);
      }
    };

    const handlePointerCancel = () => {
      const drag = dragRef.current;
      dragRef.current = null;
      setDragging(false);
      if (drag) {
        latestRef.current.onPreviewSize(null);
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
    const startPos = orientation === "vertical" ? event.clientX : event.clientY;
    dragRef.current = {
      startPos,
      startSize: currentSize,
      lastSize: currentSize,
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
    const growKey = orientation === "vertical" ? "ArrowLeft" : "ArrowUp";
    const shrinkKey = orientation === "vertical" ? "ArrowRight" : "ArrowDown";
    if (event.key === growKey) {
      event.preventDefault();
      onCommitSize(clampRange(currentSize + step, minSize, maxSize));
    } else if (event.key === shrinkKey) {
      event.preventDefault();
      onCommitSize(clampRange(currentSize - step, minSize, maxSize));
    } else if (event.key === "Home") {
      event.preventDefault();
      onCommitSize(maxSize);
    } else if (event.key === "End") {
      event.preventDefault();
      onCommitSize(minSize);
    }
  }

  const isVertical = orientation === "vertical";

  return (
    <div
      role="separator"
      tabIndex={0}
      aria-orientation={orientation}
      aria-label={isVertical ? "调整右侧面板宽度" : "调整底部面板高度"}
      aria-valuemin={minSize}
      aria-valuemax={maxSize}
      aria-valuenow={currentSize}
      data-right-pane-resizer
      onPointerDown={handlePointerDown}
      onDoubleClick={onResetSize}
      onKeyDown={handleKeyDown}
      className={cn(
        "group relative flex shrink-0 items-center justify-center select-none focus-visible:outline-none",
        isVertical ? "w-2 cursor-col-resize py-2" : "h-2 cursor-row-resize px-2",
      )}
    >
      <span
        aria-hidden
        className={cn(
          "rounded-full transition-colors duration-140",
          isVertical ? "h-full w-[2px]" : "h-[2px] w-full",
          dragging
            ? "bg-accent"
            : "bg-transparent group-hover:bg-accent group-focus-visible:bg-accent",
        )}
      />
    </div>
  );
}
