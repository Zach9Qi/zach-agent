import { Check, ChevronsUpDown } from "lucide-react";
import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";

import { cn } from "@/lib/cn";

import { CONTROL_WIDTH_CLASS } from "./control-width";
import { useDismissibleLayer } from "./use-dismissible-layer";

export interface SelectOption<T extends string = string> {
  value: T;
  label: string;
  icon?: ReactNode;
  disabled?: boolean;
}

export interface SelectProps<T extends string = string> {
  id?: string;
  "aria-label"?: string;
  "aria-labelledby"?: string;
  "aria-describedby"?: string;
  value: T;
  options: readonly SelectOption<T>[];
  onValueChange: (value: T) => void;
  /** 允许重新点击当前显示值也触发 onValueChange（如底层已存偏好失效并回退显示“自动”时，点选“自动”可清除失效偏好）。 */
  allowReselect?: boolean;
  disabled?: boolean;
  placeholder?: string;
  size?: "sm" | "md";
  // 不收 className：宽度固定取 field 档（docs/design/patterns.md 第 7 节“行内控件宽度”），
  // 否则触发器按选中文字撑开，与同组输入框参差。
}

interface MenuPlacement {
  top?: number;
  bottom?: number;
  left: number;
  minWidth: number;
  maxHeight: number;
}

const VIEWPORT_MARGIN = 8;
const MENU_GAP = 4;
const MAX_MENU_HEIGHT = 260;

function findNextEnabledIndex<T extends string>(
  options: readonly SelectOption<T>[],
  startIndex: number,
  direction: 1 | -1,
): number {
  const len = options.length;
  if (len === 0) return -1;
  for (let step = 1; step <= len; step += 1) {
    const idx = (startIndex + direction * step + len) % len;
    if (!options[idx]?.disabled) return idx;
  }
  return -1;
}

function findEdgeEnabledIndex<T extends string>(
  options: readonly SelectOption<T>[],
  fromStart: boolean,
): number {
  if (fromStart) {
    return options.findIndex((opt) => !opt.disabled);
  }
  for (let i = options.length - 1; i >= 0; i -= 1) {
    if (!options[i]?.disabled) return i;
  }
  return -1;
}

function computePlacement(triggerRect: DOMRect, menuWidth = 0): MenuPlacement {
  const viewportWidth = window.innerWidth;
  const viewportHeight = window.innerHeight;
  const minWidth = Math.max(triggerRect.width, 120);
  const effectiveWidth = Math.max(minWidth, menuWidth);
  // 触发器位于视口右半区且弹层更宽时优先右对齐触发器，避免突出设置卡片右边界。
  const preferRightAlign =
    effectiveWidth > triggerRect.width && triggerRect.left + triggerRect.width / 2 > viewportWidth / 2;
  const preferredLeft = preferRightAlign ? triggerRect.right - effectiveWidth : triggerRect.left;
  const maxLeft = Math.max(VIEWPORT_MARGIN, viewportWidth - VIEWPORT_MARGIN - effectiveWidth);
  const left = Math.min(Math.max(VIEWPORT_MARGIN, preferredLeft), maxLeft);

  const spaceBelow = viewportHeight - triggerRect.bottom - VIEWPORT_MARGIN;
  const spaceAbove = triggerRect.top - VIEWPORT_MARGIN;
  const openUpward = spaceBelow < 180 && spaceAbove > spaceBelow;

  if (openUpward) {
    return {
      bottom: Math.max(VIEWPORT_MARGIN, viewportHeight - triggerRect.top + MENU_GAP),
      left,
      minWidth,
      maxHeight: Math.min(MAX_MENU_HEIGHT, Math.max(120, spaceAbove - MENU_GAP)),
    };
  }

  return {
    top: triggerRect.bottom + MENU_GAP,
    left,
    minWidth,
    maxHeight: Math.min(MAX_MENU_HEIGHT, Math.max(120, spaceBelow - MENU_GAP)),
  };
}

function resolveTriggerLabel(el: HTMLButtonElement | null): string | undefined {
  if (!el) return undefined;
  const fromLabels = el.labels?.[0]?.textContent?.trim();
  if (fromLabels) return fromLabels;
  if (el.id) {
    const escaped =
      typeof CSS !== "undefined" && typeof CSS.escape === "function"
        ? CSS.escape(el.id)
        : el.id.replace(/["\\]/g, "\\$&");
    const byFor = document.querySelector(`label[for="${escaped}"]`)?.textContent?.trim();
    if (byFor) return byFor;
  }
  return undefined;
}

// 统一自定义下拉选择原语（docs/design/patterns.md 第 7 节）：
// 替代全站原生下拉框，通过 Portal 避免滚动容器裁切并保持跨平台一致的静谧中性视觉。
export function Select<T extends string = string>({
  id,
  "aria-label": ariaLabel,
  "aria-labelledby": ariaLabelledBy,
  "aria-describedby": ariaDescribedBy,
  value,
  options,
  onValueChange,
  allowReselect = false,
  disabled = false,
  placeholder = "请选择",
  size = "md",
}: SelectProps<T>) {
  const [open, setOpen] = useState(false);
  const [highlightedIndex, setHighlightedIndex] = useState(-1);
  const [placement, setPlacement] = useState<MenuPlacement | null>(null);
  const [fallbackListboxLabel, setFallbackListboxLabel] = useState<string | undefined>(undefined);

  const triggerRef = useRef<HTMLButtonElement>(null);
  const listboxRef = useRef<HTMLDivElement>(null);
  const listboxId = useId();

  // 仅当展开态切入禁用态时同步收起，避免关闭态每次 disabled 切换都触发多余重渲染。
  if (disabled && open) {
    setOpen(false);
    setHighlightedIndex(-1);
  }

  const effectiveOpen = open && !disabled;
  const selectedIndex = options.findIndex((opt) => opt.value === value);
  const selectedOption = selectedIndex >= 0 ? options[selectedIndex] : undefined;

  const closeMenu = useCallback((restoreFocus: boolean) => {
    setOpen(false);
    setHighlightedIndex(-1);
    if (restoreFocus) {
      triggerRef.current?.focus();
    }
  }, []);

  const openMenu = useCallback(
    (initialFocus: "selected" | "first" | "last" = "selected") => {
      if (disabled) return;
      const triggerEl = triggerRef.current;
      if (triggerEl) {
        setPlacement(computePlacement(triggerEl.getBoundingClientRect()));
        setFallbackListboxLabel(
          ariaLabel || ariaLabelledBy ? undefined : resolveTriggerLabel(triggerEl),
        );
      }
      let nextIdx: number;
      if (initialFocus === "selected" && selectedIndex >= 0 && !options[selectedIndex]?.disabled) {
        nextIdx = selectedIndex;
      } else if (initialFocus === "last") {
        nextIdx = findEdgeEnabledIndex(options, false);
      } else {
        nextIdx = findEdgeEnabledIndex(options, true);
      }
      setHighlightedIndex(nextIdx);
      setOpen(true);
    },
    [ariaLabel, ariaLabelledBy, disabled, options, selectedIndex],
  );

  const selectOption = useCallback(
    (opt: SelectOption<T>) => {
      if (opt.disabled) return;
      if (allowReselect || opt.value !== value) {
        onValueChange(opt.value);
      }
      closeMenu(true);
    },
    [allowReselect, closeMenu, onValueChange, value],
  );

  // 弹层首次绘制后按实际渲染宽度校正水平位置，防止超宽选项溢出右视口。
  useLayoutEffect(() => {
    if (!effectiveOpen) return;
    const triggerEl = triggerRef.current;
    const menuEl = listboxRef.current;
    if (!triggerEl || !menuEl) return;
    const next = computePlacement(
      triggerEl.getBoundingClientRect(),
      menuEl.getBoundingClientRect().width,
    );
    setPlacement((prev) => {
      if (
        prev &&
        prev.top === next.top &&
        prev.bottom === next.bottom &&
        prev.left === next.left &&
        prev.minWidth === next.minWidth &&
        prev.maxHeight === next.maxHeight
      ) {
        return prev;
      }
      return next;
    });
  }, [effectiveOpen, options]);

  // 键盘高亮项滚动进入可视区域。
  useEffect(() => {
    if (!effectiveOpen || highlightedIndex < 0) return;
    const item = listboxRef.current?.querySelector<HTMLElement>(
      `[data-select-index="${highlightedIndex}"]`,
    );
    item?.scrollIntoView?.({ block: "nearest" });
  }, [effectiveOpen, highlightedIndex]);

  useDismissibleLayer({
    open: effectiveOpen,
    refs: [triggerRef, listboxRef],
    onDismiss: (reason) => closeMenu(reason === "escape"),
  });

  useEffect(() => {
    if (!effectiveOpen) return;

    const handleReposition = (event: Event) => {
      const target = event.target;
      if (target instanceof Node && listboxRef.current?.contains(target)) return;
      const triggerEl = triggerRef.current;
      if (!triggerEl) {
        closeMenu(false);
        return;
      }
      const rect = triggerEl.getBoundingClientRect();
      if (rect.bottom < 0 || rect.top > window.innerHeight) {
        closeMenu(false);
        return;
      }
      const menuWidth = listboxRef.current?.getBoundingClientRect().width ?? 0;
      setPlacement(computePlacement(rect, menuWidth));
    };

    window.addEventListener("resize", handleReposition);
    window.addEventListener("scroll", handleReposition, true);
    return () => {
      window.removeEventListener("resize", handleReposition);
      window.removeEventListener("scroll", handleReposition, true);
    };
  }, [closeMenu, effectiveOpen]);

  function handleTriggerKeyDown(event: KeyboardEvent<HTMLButtonElement>) {
    if (disabled) return;
    if (!effectiveOpen) {
      if (event.key === "ArrowDown" || event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        openMenu("selected");
      } else if (event.key === "ArrowUp") {
        event.preventDefault();
        openMenu(selectedIndex >= 0 ? "selected" : "last");
      }
      return;
    }

    switch (event.key) {
      case "ArrowDown": {
        event.preventDefault();
        const start = highlightedIndex >= 0 ? highlightedIndex : -1;
        setHighlightedIndex(findNextEnabledIndex(options, start, 1));
        break;
      }
      case "ArrowUp": {
        event.preventDefault();
        const start = highlightedIndex >= 0 ? highlightedIndex : 0;
        setHighlightedIndex(findNextEnabledIndex(options, start, -1));
        break;
      }
      case "Home": {
        event.preventDefault();
        setHighlightedIndex(findEdgeEnabledIndex(options, true));
        break;
      }
      case "End": {
        event.preventDefault();
        setHighlightedIndex(findEdgeEnabledIndex(options, false));
        break;
      }
      case "Enter":
      case " ": {
        event.preventDefault();
        const target = highlightedIndex >= 0 ? options[highlightedIndex] : undefined;
        if (target && !target.disabled) {
          selectOption(target);
        } else {
          closeMenu(true);
        }
        break;
      }
      case "Escape": {
        event.preventDefault();
        event.stopPropagation();
        closeMenu(true);
        break;
      }
      case "Tab": {
        closeMenu(false);
        break;
      }
    }
  }

  const activeDescendantId =
    effectiveOpen && highlightedIndex >= 0 ? `${listboxId}-opt-${highlightedIndex}` : undefined;

  return (
    <>
      <button
        ref={triggerRef}
        id={id}
        type="button"
        role="combobox"
        aria-label={ariaLabel}
        aria-labelledby={ariaLabelledBy}
        aria-describedby={ariaDescribedBy}
        aria-haspopup="listbox"
        aria-expanded={effectiveOpen}
        aria-controls={effectiveOpen ? listboxId : undefined}
        aria-activedescendant={activeDescendantId}
        data-control-width="field"
        disabled={disabled}
        onClick={() => {
          if (effectiveOpen) {
            closeMenu(false);
          } else {
            openMenu("selected");
          }
        }}
        onKeyDown={handleTriggerKeyDown}
        className={cn(
          "inline-flex items-center justify-between gap-2 rounded-sm border border-border-strong bg-surface-canvas text-left text-ui transition-colors duration-140 ease-apple select-none",
          "hover:bg-fill-hover focus-visible:border-accent focus-visible:ring-1 focus-visible:ring-accent focus-visible:outline-none",
          "disabled:pointer-events-none disabled:opacity-50",
          size === "sm" ? "h-7 px-2" : "h-8 px-2.5",
          selectedOption ? "text-fg" : "text-fg-secondary",
          CONTROL_WIDTH_CLASS.field,
        )}
      >
        <span className="flex min-w-0 flex-1 items-center gap-2">
          {selectedOption?.icon && (
            <span aria-hidden className="inline-flex shrink-0 items-center">
              {selectedOption.icon}
            </span>
          )}
          <span className="min-w-0 flex-1 truncate">
            {selectedOption ? selectedOption.label : placeholder}
          </span>
        </span>
        <ChevronsUpDown
          size={14}
          strokeWidth={1.6}
          aria-hidden
          className="shrink-0 text-fg-secondary"
        />
      </button>

      {effectiveOpen &&
        placement &&
        createPortal(
          <div
            ref={listboxRef}
            id={listboxId}
            role="listbox"
            aria-label={ariaLabel ?? fallbackListboxLabel}
            aria-labelledby={ariaLabelledBy}
            style={{
              top: placement.top,
              bottom: placement.bottom,
              left: placement.left,
              minWidth: placement.minWidth,
              maxHeight: placement.maxHeight,
            }}
            className="fixed z-50 max-w-[calc(100vw-1rem)] overflow-y-auto rounded-md bg-surface-raised p-1 shadow-popover"
          >
            {options.map((opt, index) => {
              const isSelected = opt.value === value;
              const isHighlighted = index === highlightedIndex;
              return (
                <div
                  key={opt.value}
                  id={`${listboxId}-opt-${index}`}
                  data-select-index={index}
                  role="option"
                  aria-selected={isSelected}
                  aria-disabled={opt.disabled ? "true" : undefined}
                  onMouseDown={(event) => {
                    // 阻止点击选项时触发器先失焦，交由 onClick 完成选择并归还焦点。
                    event.preventDefault();
                  }}
                  onMouseEnter={() => {
                    if (!opt.disabled) {
                      setHighlightedIndex(index);
                    }
                  }}
                  onClick={() => selectOption(opt)}
                  className={cn(
                    "flex w-full items-center justify-between gap-3 rounded-sm px-2.5 py-1.5 text-left text-ui transition-colors duration-140 ease-apple select-none",
                    opt.disabled
                      ? "pointer-events-none opacity-50"
                      : "cursor-pointer",
                    isSelected
                      ? "bg-fill-selected font-medium text-fg"
                      : isHighlighted
                        ? "bg-fill-hover text-fg"
                        : "text-fg hover:bg-fill-hover",
                  )}
                >
                  <span className="flex min-w-0 flex-1 items-center gap-2">
                    {opt.icon && (
                      <span aria-hidden className="inline-flex shrink-0 items-center">
                        {opt.icon}
                      </span>
                    )}
                    <span className="min-w-0 flex-1 truncate">{opt.label}</span>
                  </span>
                  {isSelected && (
                    <Check size={14} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg" />
                  )}
                </div>
              );
            })}
          </div>,
          document.body,
        )}
    </>
  );
}
