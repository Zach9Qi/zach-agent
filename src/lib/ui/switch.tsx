import { cn } from "@/lib/cn";

export interface SwitchProps {
  id?: string;
  checked: boolean;
  onCheckedChange: (checked: boolean) => void;
  disabled?: boolean;
  // 可选前置轻量文字（如“不限”），与滑轨同属可点击区域并作为开关可访问名称。
  label?: string;
  "aria-label"?: string;
  "aria-labelledby"?: string;
  "aria-describedby"?: string;
}

// 统一二元开关原语（docs/design/patterns.md 第 7 节，不收 className）：
// 滑块圆点固定走 bg-control-knob（亮/暗均保持洁净亮白），绝不复用文字对比向的 on-accent。
export function Switch({
  id,
  checked,
  onCheckedChange,
  disabled = false,
  label,
  "aria-label": ariaLabel,
  "aria-labelledby": ariaLabelledBy,
  "aria-describedby": ariaDescribedBy,
}: SwitchProps) {
  return (
    <button
      id={id}
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={ariaLabel}
      aria-labelledby={ariaLabelledBy}
      aria-describedby={ariaDescribedBy}
      disabled={disabled}
      onClick={() => onCheckedChange(!checked)}
      className={cn(
        "inline-flex h-8 shrink-0 items-center rounded-sm text-ui text-fg transition-colors duration-140 ease-apple select-none",
        "focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none",
        "disabled:pointer-events-none disabled:opacity-50",
        label ? "gap-2.5 px-1" : "px-0.5",
      )}
    >
      {label && <span className="text-ui text-fg-secondary">{label}</span>}
      <span
        aria-hidden
        className={cn(
          "inline-flex h-5.5 w-10 shrink-0 items-center rounded-full border p-0.5 transition duration-140 ease-apple",
          checked
            ? "border-accent bg-accent"
            : "border-hairline bg-control-track control-track-inset",
        )}
      >
        <span
          className={cn(
            "size-4 rounded-full border border-hairline bg-control-knob control-thumb-raised transition-transform duration-140 ease-apple",
            checked ? "translate-x-4.5" : "translate-x-0",
          )}
        />
      </span>
    </button>
  );
}
