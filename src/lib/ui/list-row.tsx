import type { ComponentProps, ReactNode } from "react";

import { cn } from "@/lib/cn";

export interface ListRowProps extends Omit<ComponentProps<"button">, "children"> {
  label: string;
  // 16px lucide 图标，左栏底部入口用；会话项不带图标。
  icon?: ReactNode;
  // 右侧弱辅助提示（如未开放模块的“后续版本”），仅用三级文字色，不加彩色徽章。
  hint?: string;
  selected?: boolean;
}

// 左栏会话项与底部入口共用一种行。选中态只靠中性填充和字重区分：
// 彩色左竖条、阴影、蓝底都是 docs/design/anti-patterns.md 第 2 节列出的模板化特征。
export function ListRow({ label, icon, hint, selected = false, className, type, ...props }: ListRowProps) {
  return (
    <button
      type={type ?? "button"}
      aria-current={selected ? "true" : undefined}
      className={cn(
        "flex h-[34px] w-full min-w-0 items-center gap-2 rounded-sm px-2.5 text-left text-ui",
        "transition-colors duration-140 ease-apple",
        "focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none",
        "disabled:pointer-events-none disabled:text-fg-tertiary",
        selected ? "bg-fill-selected font-medium text-fg" : "text-fg-secondary hover:bg-fill-hover hover:text-fg",
        className,
      )}
      {...props}
    >
      {icon}
      <span className="min-w-0 flex-1 truncate">{label}</span>
      {hint && (
        <span
          className={cn(
            "shrink-0 text-meta",
            props.disabled ? "text-fg-tertiary" : "text-fg-secondary",
          )}
        >
          {hint}
        </span>
      )}
    </button>
  );
}
