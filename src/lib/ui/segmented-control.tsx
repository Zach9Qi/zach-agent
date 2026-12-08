import { useRef, type KeyboardEvent, type ReactNode } from "react";

import { cn } from "@/lib/cn";

export interface SegmentedOption<T extends string = string> {
  value: T;
  label: string;
  icon?: ReactNode;
  disabled?: boolean;
}

export interface SegmentedControlProps<T extends string = string> {
  id?: string;
  "aria-label"?: string;
  "aria-labelledby"?: string;
  "aria-describedby"?: string;
  value: T;
  options: readonly SegmentedOption<T>[];
  onValueChange: (value: T) => void;
  disabled?: boolean;
  size?: "sm" | "md";
  className?: string;
}

function findNextEnabledIndex<T extends string>(
  options: readonly SegmentedOption<T>[],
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
  options: readonly SegmentedOption<T>[],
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

// 统一分段切换原语（docs/design/patterns.md 第 7 节）：
// 用于 2–3 项互斥选项的直观一键切换，遵循 WAI-ARIA radiogroup 键盘漫游模型与静谧中性灰阶。
export function SegmentedControl<T extends string = string>({
  id,
  "aria-label": ariaLabel,
  "aria-labelledby": ariaLabelledBy,
  "aria-describedby": ariaDescribedBy,
  value,
  options,
  onValueChange,
  disabled = false,
  size = "md",
  className,
}: SegmentedControlProps<T>) {
  const buttonRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const activeIndex = options.findIndex((opt) => opt.value === value && !opt.disabled);
  const firstEnabledIndex = findEdgeEnabledIndex(options, true);
  const focusableIndex = activeIndex >= 0 ? activeIndex : firstEnabledIndex;

  function handleKeyDown(event: KeyboardEvent<HTMLButtonElement>, index: number) {
    if (disabled) return;
    let nextIndex = -1;
    if (event.key === "ArrowRight" || event.key === "ArrowDown") {
      nextIndex = findNextEnabledIndex(options, index, 1);
    } else if (event.key === "ArrowLeft" || event.key === "ArrowUp") {
      nextIndex = findNextEnabledIndex(options, index, -1);
    } else if (event.key === "Home") {
      nextIndex = findEdgeEnabledIndex(options, true);
    } else if (event.key === "End") {
      nextIndex = findEdgeEnabledIndex(options, false);
    }
    if (nextIndex < 0) return;
    event.preventDefault();
    const target = options[nextIndex];
    if (!target || target.disabled) return;
    buttonRefs.current[nextIndex]?.focus();
    if (target.value !== value) {
      onValueChange(target.value);
    }
  }

  return (
    <div
      id={id}
      role="radiogroup"
      aria-label={ariaLabel}
      aria-labelledby={ariaLabelledBy}
      aria-describedby={ariaDescribedBy}
      aria-disabled={disabled || undefined}
      data-control-size={size}
      className={cn(
        "inline-flex items-center rounded-sm border border-hairline bg-control-track control-track-inset p-0.5 select-none",
        size === "sm" ? "h-7" : "h-8",
        disabled && "opacity-50",
        className,
      )}
    >
      {options.map((opt, index) => {
        const selected = opt.value === value;
        const itemDisabled = disabled || Boolean(opt.disabled);
        return (
          <button
            key={opt.value}
            ref={(node) => {
              buttonRefs.current[index] = node;
            }}
            type="button"
            role="radio"
            aria-checked={selected}
            disabled={itemDisabled}
            tabIndex={itemDisabled ? -1 : index === focusableIndex ? 0 : -1}
            onClick={() => {
              if (!itemDisabled && opt.value !== value) {
                onValueChange(opt.value);
              }
            }}
            onKeyDown={(event) => handleKeyDown(event, index)}
            className={cn(
              "inline-flex h-full items-center justify-center gap-1 rounded-xs border transition duration-140 ease-apple",
              "focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none",
              "disabled:pointer-events-none disabled:opacity-50",
              size === "sm" ? "px-2.5 text-meta" : "px-3 text-ui",
              selected
                ? "border-hairline bg-control-active control-thumb-raised font-medium text-fg"
                : "border-transparent text-fg-secondary hover:text-fg",
            )}
          >
            {opt.icon}
            <span>{opt.label}</span>
          </button>
        );
      })}
    </div>
  );
}
