import { Slot } from "@radix-ui/react-slot";
import type { ComponentProps } from "react";

import { cn } from "@/lib/cn";

// 墨色实心按钮全局只给唯一主动作（发送、仅本次允许、保存），同一视图里不并排出现两个。
const variants = {
  ink: "bg-ink text-on-ink hover:bg-ink-hover",
  outline: "border border-border-strong bg-transparent text-fg hover:bg-fill-hover",
  plain: "bg-transparent text-fg-secondary hover:bg-fill-hover hover:text-fg",
  danger: "bg-transparent text-fg-secondary hover:bg-danger hover:text-on-danger",
  destructive: "bg-danger text-on-danger hover:opacity-90",
} as const;

export interface ButtonProps extends ComponentProps<"button"> {
  variant?: keyof typeof variants;
  // 为 true 时把样式交给唯一子元素渲染（Radix Slot），用于链接等非 button 元素。
  asChild?: boolean;
}

export function Button({ variant = "plain", asChild = false, className, type, ...props }: ButtonProps) {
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
        className,
      )}
      {...props}
    />
  );
}
