import Monitor from "~icons/lucide/monitor";
import Moon from "~icons/lucide/moon";
import Sun from "~icons/lucide/sun";
import { useRef, type KeyboardEvent } from "react";

import { cn } from "@/lib/cn";
import type { ThemePreference } from "@/lib/theme";

export interface ThemePickerProps {
  value: ThemePreference;
  onChange: (next: ThemePreference) => void;
}

const THEME_ITEMS: ReadonlyArray<{
  value: ThemePreference;
  label: string;
}> = [
  { value: "light", label: "浅色" },
  { value: "dark", label: "深色" },
  { value: "system", label: "跟随系统" },
];

function ThemeIcon({ mode }: { mode: ThemePreference }) {
  const props = { size: 14, strokeWidth: 1.6, "aria-hidden": true as const };
  switch (mode) {
    case "light":
      return <Sun {...props} />;
    case "dark":
      return <Moon {...props} />;
    case "system":
      return <Monitor {...props} />;
  }
}

function MiniDesktopSurface({ preview }: { preview: "light" | "dark" }) {
  return (
    <div data-theme-preview={preview} className="flex h-full w-full bg-surface-canvas">
      <div className="flex w-[30%] shrink-0 flex-col gap-1.5 border-r border-hairline bg-surface-sidebar p-2">
        <span className="h-1.5 w-8 rounded-full bg-surface-raised" />
        <span className="h-1.5 w-10 rounded-full bg-fill-selected" />
        <span className="h-1.5 w-6 rounded-full bg-hairline" />
      </div>
      <div className="flex flex-1 flex-col justify-between p-2">
        <div className="space-y-1.5">
          <div className="ml-auto h-2 w-10 rounded-xs border border-accent-border bg-accent-tint" />
          <div className="space-y-1">
            <span className="block h-1.5 w-14 rounded-full bg-fill-selected" />
            <span className="block h-1.5 w-10 rounded-full bg-hairline" />
          </div>
        </div>
        <div className="flex items-center justify-between rounded-xs border border-hairline bg-surface-raised px-1.5 py-1">
          <span className="h-1 w-8 rounded-full bg-hairline" />
          <span className="size-2 rounded-full bg-ink" />
        </div>
      </div>
    </div>
  );
}

// 外观主题微型窗口视觉预览选择卡（patterns.md 第 7 节、T-062）：
// 局部预览通过 src/styles.css 的 [data-theme-preview] 复用全局亮/暗 Token，零硬编码色值。
export function ThemePicker({ value, onChange }: ThemePickerProps) {
  const buttonRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const selectedIndex = Math.max(
    0,
    THEME_ITEMS.findIndex((item) => item.value === value),
  );

  function handleKeyDown(event: KeyboardEvent<HTMLButtonElement>, index: number) {
    let nextIndex = -1;
    if (event.key === "ArrowRight" || event.key === "ArrowDown") {
      nextIndex = (index + 1) % THEME_ITEMS.length;
    } else if (event.key === "ArrowLeft" || event.key === "ArrowUp") {
      nextIndex = (index - 1 + THEME_ITEMS.length) % THEME_ITEMS.length;
    } else if (event.key === "Home") {
      nextIndex = 0;
    } else if (event.key === "End") {
      nextIndex = THEME_ITEMS.length - 1;
    }
    if (nextIndex < 0) return;
    event.preventDefault();
    const target = THEME_ITEMS[nextIndex];
    if (!target) return;
    buttonRefs.current[nextIndex]?.focus();
    if (target.value !== value) {
      onChange(target.value);
    }
  }

  return (
    <div
      role="radiogroup"
      aria-label="主题外观"
      className="grid grid-cols-3 gap-4 p-4"
    >
      {THEME_ITEMS.map((item, index) => {
        const selected = item.value === value;
        return (
          <button
            key={item.value}
            ref={(node) => {
              buttonRefs.current[index] = node;
            }}
            type="button"
            role="radio"
            aria-checked={selected}
            tabIndex={index === selectedIndex ? 0 : -1}
            onClick={() => {
              if (item.value !== value) {
                onChange(item.value);
              }
            }}
            onKeyDown={(event) => handleKeyDown(event, index)}
            className="group flex flex-col items-center gap-2 rounded-sm text-center transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
          >
            <span
              aria-hidden
              className={cn(
                "relative block aspect-[16/10] w-full overflow-hidden rounded-sm border transition-colors duration-140 ease-apple",
                selected
                  ? "border-accent ring-1 ring-accent"
                  : "border-hairline group-hover:border-border-strong",
              )}
            >
              {item.value === "system" ? (
                <span className="flex h-full w-full">
                  <span className="h-full w-1/2 overflow-hidden">
                    <span className="block h-full w-[200%]">
                      <MiniDesktopSurface preview="light" />
                    </span>
                  </span>
                  <span className="h-full w-1/2 overflow-hidden border-l border-hairline">
                    <span className="block h-full w-[200%] -translate-x-1/2">
                      <MiniDesktopSurface preview="dark" />
                    </span>
                  </span>
                </span>
              ) : (
                <MiniDesktopSurface preview={item.value} />
              )}
            </span>
            <span
              className={cn(
                "inline-flex items-center gap-1.5 text-ui transition-colors duration-140 ease-apple",
                selected ? "font-medium text-fg" : "text-fg-secondary group-hover:text-fg",
              )}
            >
              <ThemeIcon mode={item.value} />
              <span>{item.label}</span>
            </span>
          </button>
        );
      })}
    </div>
  );
}
