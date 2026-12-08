import { Slot } from "@radix-ui/react-slot";
import type { ComponentProps } from "react";

import { cn } from "@/lib/cn";

// 青瓷松石实心主按钮全局只给唯一主动作（发送、仅本次允许、保存），同一视图里不并排出现两个。
// outline 使用 bg-surface-raised 实底，确保在浅底与卡片上保持明确可点击感。
const variants = {
  ink: "bg-ink text-on-ink btn-primary-depth hover:bg-ink-hover",
  outline: "border border-border-strong bg-surface-raised text-fg hover:bg-fill-hover",
  plain: "bg-transparent text-fg-secondary hover:bg-fill-hover hover:text-fg",
  danger: "bg-transparent text-fg-secondary hover:bg-danger hover:text-on-danger",
  destructive: "bg-danger text-on-danger hover:opacity-90",
} as const;

// 统一按钮尺寸档位（docs/design/patterns.md 第 7 节）：图标按钮统一 rounded-xs（6px）保持利落比例。
const sizes = {
  xs: "h-6 gap-1 rounded-xs px-2 text-meta",
  sm: "h-7 gap-1 rounded-sm px-2.5 text-meta",
  md: "h-8 gap-1.5 rounded-sm px-3 text-ui",
  "icon-xs": "size-5 rounded-xs",
  "icon-sm": "size-6 rounded-xs",
  "icon-md": "size-7 rounded-xs",
} as const;

export type ButtonSize = keyof typeof sizes;

export interface ButtonProps extends ComponentProps<"button"> {
  variant?: keyof typeof variants;
  size?: ButtonSize;
  // 为 true 时把样式交给唯一子元素渲染（Radix Slot），用于链接等非 button 元素。
  asChild?: boolean;
}

export function Button({
  variant = "plain",
  size,
  asChild = false,
  className,
  type,
  ...props
}: ButtonProps) {
  const Component = asChild ? Slot : "button";
  return (
    <Component
      // 原生 button 默认 type=submit，放进表单会意外提交；asChild 时子元素未必是 button，不强加 type。
      type={asChild ? type : (type ?? "button")}
      className={cn(
        "inline-flex items-center justify-center rounded-sm text-ui transition-colors duration-140 ease-apple",
        "focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none",
        "disabled:pointer-events-none disabled:opacity-50",
        variants[variant],
        size && sizes[size],
        className,
      )}
      {...props}
    />
  );
}
