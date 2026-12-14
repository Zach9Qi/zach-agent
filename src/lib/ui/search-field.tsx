import Search from "~icons/lucide/search";
import X from "~icons/lucide/x";
import { useRef, type RefObject } from "react";

import { cn } from "@/lib/cn";

import { Button } from "./button";

export interface SearchFieldProps {
  value: string;
  onValueChange: (next: string) => void;
  placeholder?: string;
  "aria-label": string;
  clearLabel?: string;
  disabled?: boolean;
  size?: "sm" | "md";
  // surface 控制输入框底色：canvas 用于侧栏与浅灰卡片内；subtle 用于纯白展开列表内。
  surface?: "canvas" | "subtle";
  // 默认阻止回车触发表单隐式提交（实时搜索过滤框不应误提交外层表单，如聊天输入舱或配置弹窗）。
  preventEnterSubmit?: boolean;
  autoFocus?: boolean;
  inputRef?: RefObject<HTMLInputElement | null>;
}

// 统一带图标与清空按钮的搜索输入原语（docs/design/patterns.md 第 7 节）。
export function SearchField({
  value,
  onValueChange,
  placeholder,
  "aria-label": ariaLabel,
  clearLabel = "清空搜索",
  disabled = false,
  size = "md",
  surface = "canvas",
  preventEnterSubmit = true,
  autoFocus = false,
  inputRef: externalInputRef,
}: SearchFieldProps) {
  const internalInputRef = useRef<HTMLInputElement>(null);
  const inputRef = externalInputRef ?? internalInputRef;
  const compact = size === "sm";

  return (
    <div className="relative flex min-w-0 flex-1 items-center">
      <Search
        size={compact ? 13 : 14}
        strokeWidth={1.6}
        aria-hidden
        className="pointer-events-none absolute left-2.5 text-fg-secondary"
      />
      <input
        ref={inputRef}
        type="text"
        role="searchbox"
        aria-label={ariaLabel}
        value={value}
        disabled={disabled}
        autoFocus={autoFocus}
        onChange={(event) => onValueChange(event.target.value)}
        onKeyDown={(event) => {
          if (preventEnterSubmit && event.key === "Enter") {
            event.preventDefault();
          } else if (event.key === "Escape" && value !== "") {
            event.preventDefault();
            event.stopPropagation();
            onValueChange("");
          }
        }}
        placeholder={placeholder}
        className={cn(
          "w-full rounded-sm border border-hairline text-fg placeholder:text-fg-tertiary transition-colors duration-140 ease-apple",
          "hover:border-border-strong focus-visible:border-accent focus-visible:ring-1 focus-visible:ring-accent focus-visible:outline-none",
          "disabled:pointer-events-none disabled:opacity-50",
          surface === "subtle" ? "bg-surface-subtle" : "bg-surface-canvas",
          compact ? "h-7 pr-7 pl-7 text-meta" : "h-8 pr-7 pl-8 text-ui",
        )}
      />
      {value !== "" && !disabled && (
        <Button
          variant="plain"
          size="icon-xs"
          aria-label={clearLabel}
          title={clearLabel}
          className="absolute right-1"
          onClick={() => {
            onValueChange("");
            inputRef.current?.focus();
          }}
        >
          <X size={12} strokeWidth={1.6} aria-hidden />
        </Button>
      )}
    </div>
  );
}
