import type { ReactNode } from "react";

import { cn } from "@/lib/cn";

export interface CollapseProps {
  open: boolean;
  id: string;
  children: ReactNode;
}

// 原位展开/收折：grid 行在 0fr 与 1fr 之间过渡，无需测量高度（patterns.md 第 4 节 duration-180 ease-apple）。
// 收折时内容仍留在 DOM 里以便过渡，所以用 aria-hidden + inert 把它移出无障碍树与 Tab 序列。
// 裁剪层带 relative：overflow-hidden 只裁剪以它（或其内部）为包含块的 absolute 后代，否则收折内容里的
// sr-only 标签会按完整展开高度的静态位置定位，越过裁剪撑大外层滚动区（T-042：输入舱下方出现空白）。
export function Collapse({ open, id, children }: CollapseProps) {
  return (
    <div
      id={id}
      aria-hidden={!open}
      inert={!open}
      className={cn(
        "grid transition-[grid-template-rows] duration-180 ease-apple",
        open ? "grid-rows-[1fr]" : "grid-rows-[0fr]",
      )}
    >
      <div className="relative min-h-0 overflow-hidden">{children}</div>
    </div>
  );
}
