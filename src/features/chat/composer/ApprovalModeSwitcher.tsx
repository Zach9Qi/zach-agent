import Check from "~icons/lucide/check";
import ChevronDown from "~icons/lucide/chevron-down";
import X from "~icons/lucide/x";
import { useEffect, useId, useLayoutEffect, useRef, useState, type KeyboardEvent } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import { findEdgeEnabledIndex, findNextEnabledIndex } from "@/lib/ui/option-navigation";
import { useDismissibleLayer } from "@/lib/ui/use-dismissible-layer";
import type { ApprovalMode, IpcError } from "@/types/ipc-common";

import { APPROVAL_MODE_LIST, APPROVAL_MODE_META } from "./approval-mode-options";
import {
  computeAvailablePopoverHeightAbove,
  computePopoverHorizontalBounds,
  observePopoverBounds,
} from "./popover-bounds";

export interface ApprovalModeSwitcherProps {
  isDesktop: boolean;
  active?: boolean;
  mode: ApprovalMode;
  disabled?: boolean;
  saving?: boolean;
  error?: IpcError | null;
  onSelectMode: (mode: ApprovalMode) => Promise<boolean>;
  onClearError?: () => void;
  onOpenChange?: (open: boolean) => void;
}

const MAX_POPOVER_HEIGHT = 320;
const MIN_POPOVER_HEIGHT = 160;
const POPOVER_PREFERRED_WIDTH = 312;

interface ApprovalModeSwitcherContentProps extends ApprovalModeSwitcherProps {
  suppressed: boolean;
}

function ApprovalModeSwitcherContent({
  isDesktop,
  suppressed,
  mode,
  disabled = false,
  saving = false,
  error = null,
  onSelectMode,
  onClearError,
  onOpenChange,
}: ApprovalModeSwitcherContentProps) {
  const [open, setOpen] = useState(false);
  const containerRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const dialogRef = useRef<HTMLDivElement>(null);
  const optionRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const dialogId = useId();
  const titleId = useId();

  const effectiveOpen = open && !suppressed;
  const meta = APPROVAL_MODE_META[mode];
  const TriggerIcon = meta.icon;

  useEffect(() => {
    onOpenChange?.(effectiveOpen);
    return () => {
      onOpenChange?.(false);
    };
  }, [effectiveOpen, onOpenChange]);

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
        POPOVER_PREFERRED_WIDTH,
      );
      dialog.style.width = horiz !== null ? `${horiz.width}px` : "";
      dialog.style.left = horiz !== null ? `${horiz.left}px` : "";
    };
    const cleanup = observePopoverBounds(containerRef.current, update);
    return () => {
      cleanup();
      dialog.style.maxHeight = "";
      dialog.style.width = "";
      dialog.style.left = "";
    };
  }, [effectiveOpen]);

  function closeAndFocusTrigger() {
    setOpen(false);
    triggerRef.current?.focus();
  }

  useDismissibleLayer({
    open: effectiveOpen,
    refs: [containerRef],
    onDismiss: (reason) => {
      if (reason === "escape") {
        closeAndFocusTrigger();
      } else {
        setOpen(false);
      }
    },
  });

  function handleToggle() {
    if (suppressed) return;
    setOpen((prev) => {
      const next = !prev;
      if (next) {
        onClearError?.();
      }
      return next;
    });
  }

  async function handlePick(nextMode: ApprovalMode) {
    if (!isDesktop || disabled || saving) return;
    if (nextMode === mode) {
      onClearError?.();
      setOpen(false);
      return;
    }
    const ok = await onSelectMode(nextMode);
    if (ok) {
      setOpen(false);
    }
  }

  function handleOptionKeyDown(index: number, event: KeyboardEvent<HTMLButtonElement>) {
    let targetIndex = -1;
    if (event.key === "ArrowDown" || event.key === "ArrowRight") {
      targetIndex = findNextEnabledIndex(APPROVAL_MODE_LIST, index, 1);
    } else if (event.key === "ArrowUp" || event.key === "ArrowLeft") {
      targetIndex = findNextEnabledIndex(APPROVAL_MODE_LIST, index, -1);
    } else if (event.key === "Home") {
      targetIndex = findEdgeEnabledIndex(APPROVAL_MODE_LIST, true);
    } else if (event.key === "End") {
      targetIndex = findEdgeEnabledIndex(APPROVAL_MODE_LIST, false);
    }
    if (targetIndex < 0) return;
    event.preventDefault();
    optionRefs.current[targetIndex]?.focus();
  }

  return (
    <div ref={containerRef} className="relative min-w-0">
      <Button
        ref={triggerRef}
        size="sm"
        data-approval-mode-trigger
        aria-label={`权限模式：${meta.label}`}
        aria-expanded={effectiveOpen}
        aria-controls={effectiveOpen ? dialogId : undefined}
        aria-haspopup="dialog"
        title={`${meta.label} — ${meta.description}（输入框内按 Shift+Tab 切换）`}
        disabled={disabled || saving}
        className="max-w-full min-w-0 gap-1.5 border border-hairline bg-surface-subtle px-2 text-fg hover:border-border-strong hover:bg-fill-hover"
        onClick={handleToggle}
      >
        <TriggerIcon
          size={14}
          strokeWidth={1.6}
          aria-hidden
          className={cn("shrink-0", meta.iconClassName)}
        />
        <span className="min-w-0 truncate">{meta.label}</span>
        <ChevronDown size={14} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
      </Button>

      {effectiveOpen && (
        <div
          ref={dialogRef}
          id={dialogId}
          role="dialog"
          aria-labelledby={titleId}
          data-approval-mode-dialog
          className="absolute bottom-full left-0 z-20 mb-2 flex w-[312px] max-w-[calc(100vw-3rem)] flex-col overflow-y-auto rounded-md bg-surface-raised p-2 shadow-popover"
        >
          <div className="flex shrink-0 items-center justify-between gap-2 px-1.5 pb-1.5">
            <h2 id={titleId} className="text-ui font-medium text-fg">
              会话权限模式
            </h2>
            <div className="flex items-center gap-1.5">
              <kbd className="rounded-xs bg-surface-subtle px-1.5 py-0.5 font-mono text-meta text-fg-secondary">
                Shift+Tab
              </kbd>
              <Button
                aria-label="关闭权限模式面板"
                title="关闭"
                size="icon-sm"
                onClick={closeAndFocusTrigger}
              >
                <X size={14} strokeWidth={1.6} aria-hidden />
              </Button>
            </div>
          </div>

          {!isDesktop ? (
            <p
              role="status"
              className="rounded-sm bg-surface-subtle px-2.5 py-2 text-meta text-fg-secondary"
            >
              当前为浏览器预览模式，切换会话权限模式仅在桌面应用中可用。
            </p>
          ) : (
            <>
              <div
                role="radiogroup"
                aria-label="权限模式选项"
                className="min-h-0 flex-1 space-y-0.5 px-0.5 py-0.5"
              >
                {APPROVAL_MODE_LIST.map((option, index) => {
                  const selected = option.value === mode;
                  const OptionIcon = option.icon;
                  return (
                    <button
                      key={option.value}
                      ref={(el) => {
                        optionRefs.current[index] = el;
                      }}
                      type="button"
                      role="radio"
                      aria-checked={selected}
                      disabled={saving}
                      onClick={() => void handlePick(option.value)}
                      onKeyDown={(event) => handleOptionKeyDown(index, event)}
                      className={cn(
                        "flex w-full items-start justify-between gap-2 rounded-sm px-2 py-1.5 text-left transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:opacity-50",
                        selected
                          ? "bg-fill-selected text-fg"
                          : "text-fg hover:bg-fill-hover",
                      )}
                    >
                      <OptionIcon
                        size={14}
                        strokeWidth={1.6}
                        aria-hidden
                        className={cn("mt-0.5 shrink-0", option.iconClassName)}
                      />
                      <div className="min-w-0 flex-1">
                        <div className={cn("text-ui", selected && "font-medium")}>
                          {option.label}
                        </div>
                        <div className="text-meta text-fg-secondary">
                          {option.description}
                        </div>
                      </div>
                      {selected && (
                        <Check
                          size={14}
                          strokeWidth={1.6}
                          aria-hidden
                          className="mt-0.5 shrink-0 text-fg"
                        />
                      )}
                    </button>
                  );
                })}
              </div>

              {error && (
                <div
                  role="alert"
                  className="mt-1.5 rounded-sm bg-danger-soft px-2.5 py-1.5 break-words text-meta text-danger"
                >
                  {error.message}
                </div>
              )}
            </>
          )}
        </div>
      )}
    </div>
  );
}

/** 输入舱底部的按会话三档权限模式切换胶囊与 shadow-popover 浮层（ADR-0028）。 */
export function ApprovalModeSwitcher(props: ApprovalModeSwitcherProps) {
  const suppressed = Boolean(props.disabled) || !(props.active ?? true);
  return (
    <ApprovalModeSwitcherContent
      key={suppressed ? "suppressed" : "active"}
      {...props}
      suppressed={suppressed}
    />
  );
}
