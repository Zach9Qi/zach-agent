import { Layers, X } from "lucide-react";
import { useId, useLayoutEffect, useRef, useState } from "react";

import { Button } from "@/lib/ui/button";
import { TextField } from "@/lib/ui/text-field";
import { useDismissibleLayer } from "@/lib/ui/use-dismissible-layer";
import type { ContextStatusDto } from "@/types/ipc-chat";

import {
  computeAvailablePopoverHeightAbove,
  computePopoverHorizontalBounds,
  observePopoverBounds,
} from "../composer/popover-bounds";
import { formatTokenCount } from "../timeline/step-format";

import {
  computeContextBreakdownBar,
  formatContextUsagePercent,
  formatContextUsageSourceLabel,
  resolveContextPressureLevel,
  validateCompactFocus,
  type ContextPressureLevel,
} from "./compaction-helpers";

const MAX_POPOVER_HEIGHT = 360;
const MIN_POPOVER_HEIGHT = 200;
const CONTEXT_POPOVER_PREFERRED_WIDTH = 300;

export interface ContextStatusPopoverProps {
  status: ContextStatusDto;
  isDesktop: boolean;
  active?: boolean;
  canCompact: boolean;
  isCompacting: boolean;
  onCompact: (focus?: string) => void;
  onCancelCompact: () => void;
}

const VALUE_TONE_CLASS: Record<ContextPressureLevel, string> = {
  normal: "font-medium text-fg",
  warning: "font-medium text-warning",
  critical: "font-medium text-danger",
};

const BAR_PRIMARY_CLASS: Record<ContextPressureLevel, string> = {
  normal: "bg-accent",
  warning: "bg-warning",
  critical: "bg-danger",
};

/**
 * 输入舱下方会话指标带中的「上下文」交互微项与向上弹出的状态/手动压缩浮层（T-085 / ADR-0025）。
 */
function ContextStatusPopoverContent({
  status,
  isDesktop,
  active = true,
  canCompact,
  isCompacting,
  onCompact,
  onCancelCompact,
}: ContextStatusPopoverProps) {
  const [open, setOpen] = useState(false);
  const effectiveOpen = open && active;
  const [focusInput, setFocusInput] = useState("");
  const [focusError, setFocusError] = useState<string | null>(null);
  const containerRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const dialogRef = useRef<HTMLDivElement>(null);
  const dialogId = useId();
  const titleId = useId();

  useLayoutEffect(() => {
    const dialog = dialogRef.current;
    if (!effectiveOpen || !dialog) return;
    const update = () => {
      const maxHeight = computeAvailablePopoverHeightAbove(
        triggerRef.current,
        MIN_POPOVER_HEIGHT,
        MAX_POPOVER_HEIGHT,
      );
      dialog.style.maxHeight = maxHeight !== null ? `${maxHeight}px` : "";
      const horiz = computePopoverHorizontalBounds(
        containerRef.current,
        CONTEXT_POPOVER_PREFERRED_WIDTH,
        { align: "center" },
      );
      if (horiz !== null) {
        dialog.style.width = `${horiz.width}px`;
        dialog.style.left = `${horiz.left}px`;
        dialog.style.transform = "none";
      } else {
        dialog.style.width = "";
        dialog.style.left = "";
        dialog.style.transform = "";
      }
    };
    const cleanup = observePopoverBounds(containerRef.current, update);
    return () => {
      cleanup();
      dialog.style.maxHeight = "";
      dialog.style.width = "";
      dialog.style.left = "";
      dialog.style.transform = "";
    };
  }, [effectiveOpen]);

  useDismissibleLayer({
    open: effectiveOpen,
    refs: [containerRef],
    onDismiss: (reason) => {
      setOpen(false);
      if (reason === "escape") {
        triggerRef.current?.focus();
      }
    },
  });

  const percentLabel = formatContextUsagePercent(status);
  const pressure = resolveContextPressureLevel(status);
  const breakdown = computeContextBreakdownBar(status);
  const sourceLabel = formatContextUsageSourceLabel(status.usageSource);
  const summaryTitle = `上下文占用 ${formatTokenCount(status.usedTokens)} / ${formatTokenCount(status.windowTokens)} tokens（${sourceLabel}）`;

  function handleCompactSubmit() {
    if (!canCompact) return;
    const parsed = validateCompactFocus(focusInput);
    if (!parsed.ok) {
      setFocusError(parsed.message);
      return;
    }
    setFocusError(null);
    setFocusInput("");
    setOpen(false);
    onCompact(parsed.value);
  }

  return (
    <div ref={containerRef} className="relative inline-flex items-center">
      <button
        ref={triggerRef}
        type="button"
        data-session-context
        aria-expanded={effectiveOpen}
        aria-controls={effectiveOpen ? dialogId : undefined}
        aria-haspopup="dialog"
        title={summaryTitle}
        onClick={() => {
          if (!active) return;
          setOpen((prev) => !prev);
        }}
        className="inline-flex items-center gap-1 rounded-xs px-1 -mx-1 py-0.5 text-meta text-fg-secondary transition-colors duration-140 ease-apple hover:bg-fill-hover hover:text-fg focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
      >
        <Layers size={12} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
        <span>
          上下文 <span className={VALUE_TONE_CLASS[pressure]}>{percentLabel}</span>
        </span>
      </button>

      {effectiveOpen && (
        <div
          ref={dialogRef}
          id={dialogId}
          role="dialog"
          aria-labelledby={titleId}
          className="absolute bottom-full left-1/2 z-20 mb-2 flex w-[300px] max-w-[calc(100vw-3rem)] -translate-x-1/2 flex-col overflow-y-auto rounded-md bg-surface-raised p-3 text-left text-ui text-fg shadow-popover select-text"
        >
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-1.5">
              <h2 id={titleId} className="text-ui font-medium text-fg">
                上下文占用
              </h2>
              <span className="rounded-xs bg-surface-subtle px-1.5 py-0.5 text-meta text-fg-secondary">
                {sourceLabel}
              </span>
            </div>
            <Button
              aria-label="关闭上下文面板"
              title="关闭"
              size="icon-sm"
              onClick={() => {
                setOpen(false);
                triggerRef.current?.focus();
              }}
            >
              <X size={13} strokeWidth={1.6} aria-hidden />
            </Button>
          </div>

          <div className="mt-2.5 flex items-baseline justify-between gap-2 text-meta tabular-nums">
            <span className={VALUE_TONE_CLASS[pressure]}>
              {formatTokenCount(status.usedTokens)} / {formatTokenCount(status.windowTokens)}
            </span>
            <span className="text-fg-secondary">{percentLabel}</span>
          </div>

          <div className="relative mt-1.5 py-0.5">
            <div className="flex h-2 w-full overflow-hidden rounded-full bg-control-track">
              {breakdown.systemPercent > 0 && (
                <span
                  aria-hidden
                  className="h-full bg-fg-tertiary"
                  style={{ width: `${breakdown.systemPercent}%` }}
                />
              )}
              {breakdown.toolsPercent > 0 && (
                <span
                  aria-hidden
                  className="h-full bg-fg-secondary"
                  style={{ width: `${breakdown.toolsPercent}%` }}
                />
              )}
              {breakdown.messagesPercent > 0 && (
                <span
                  aria-hidden
                  className={`h-full ${BAR_PRIMARY_CLASS[pressure]}`}
                  style={{ width: `${breakdown.messagesPercent}%` }}
                />
              )}
            </div>
            {breakdown.thresholdPercent !== null && (
              <span
                aria-hidden
                title={`自动压缩阈值：${formatTokenCount(status.autoCompactThresholdTokens)} tokens（${breakdown.thresholdPercent}%）`}
                className="pointer-events-none absolute top-0 bottom-0 w-0.5 -translate-x-1/2 bg-fg"
                style={{ left: `${breakdown.thresholdPercent}%` }}
              />
            )}
          </div>

          <dl className="mt-2.5 space-y-1 text-meta tabular-nums">
            <div className="flex items-center justify-between gap-2">
              <dt className="flex items-center gap-1.5 text-fg-secondary">
                <span aria-hidden className="size-2 rounded-full bg-fg-tertiary" />
                <span>系统指令</span>
              </dt>
              <dd className="text-fg">{formatTokenCount(status.systemTokens)}</dd>
            </div>
            <div className="flex items-center justify-between gap-2">
              <dt className="flex items-center gap-1.5 text-fg-secondary">
                <span aria-hidden className="size-2 rounded-full bg-fg-secondary" />
                <span>工具定义</span>
              </dt>
              <dd className="text-fg">{formatTokenCount(status.toolsTokens)}</dd>
            </div>
            <div className="flex items-center justify-between gap-2">
              <dt className="flex items-center gap-1.5 text-fg-secondary">
                <span aria-hidden className={`size-2 rounded-full ${BAR_PRIMARY_CLASS[pressure]}`} />
                <span>对话历史</span>
              </dt>
              <dd className="text-fg">{formatTokenCount(status.messagesTokens)}</dd>
            </div>
            {status.autoCompactThresholdTokens > 0 && (
              <div className="flex items-center justify-between gap-2 pt-1 text-fg-secondary">
                <dt>自动压缩阈值</dt>
                <dd>{formatTokenCount(status.autoCompactThresholdTokens)}</dd>
              </div>
            )}
          </dl>

          {(status.appliedMicroPrune || status.appliedHardTruncate) && (
            <div className="mt-2 space-y-0.5 text-meta">
              {status.appliedMicroPrune && (
                <p className="text-fg-secondary">已对超长工具输出启用头尾软保护</p>
              )}
              {status.appliedHardTruncate && (
                <p className="text-danger">上下文超出预算，已触发兜底裁剪</p>
              )}
            </div>
          )}

          <div className="mt-2.5 space-y-2 border-t border-hairline pt-2.5">
            {isCompacting ? (
              <Button
                variant="outline"
                size="sm"
                className="w-full"
                onClick={() => {
                  onCancelCompact();
                  setOpen(false);
                }}
              >
                停止压缩
              </Button>
            ) : (
              <>
                <div className="flex">
                  <TextField
                    width="fill"
                    aria-label="压缩保留重点"
                    value={focusInput}
                    disabled={!canCompact}
                    onChange={(event) => {
                      setFocusInput(event.target.value);
                      if (focusError) setFocusError(null);
                    }}
                    onKeyDown={(event) => {
                      if (event.key === "Enter" && !event.nativeEvent.isComposing) {
                        event.preventDefault();
                        handleCompactSubmit();
                      }
                    }}
                    placeholder="保留重点（可选）"
                  />
                </div>
                {focusError && (
                  <p role="alert" className="text-meta text-danger">
                    {focusError}
                  </p>
                )}
                <Button
                  variant="ink"
                  size="sm"
                  className="w-full"
                  disabled={!canCompact}
                  onClick={handleCompactSubmit}
                >
                  {isDesktop ? "立即压缩上下文" : "桌面应用中可压缩"}
                </Button>
              </>
            )}
          </div>
        </div>
      )}
    </div>
  );
}

// 通过 active 键边界在切离对话页时干净重置内部浮层状态，避免 render 期同步 setState 及返回后意外弹回（T-104/T-116）。
export function ContextStatusPopover(props: ContextStatusPopoverProps) {
  const active = props.active ?? true;
  return (
    <ContextStatusPopoverContent
      key={active ? "active" : "inactive"}
      {...props}
      active={active}
    />
  );
}
