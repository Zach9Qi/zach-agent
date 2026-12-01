import type { ReactNode } from "react";

import { cn } from "@/lib/cn";

// 原位展开/收折：grid 行在 0fr 与 1fr 之间过渡，不需要测量高度，也不引入 motion（T-006 不做）。
// 收折时内容仍在 DOM 里以便过渡，所以用 aria-hidden + inert 把它移出无障碍树与 Tab 序列。
export function Collapse({ open, id, children }: { open: boolean; id: string; children: ReactNode }) {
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
      <div className="min-h-0 overflow-hidden">{children}</div>
    </div>
  );
}
