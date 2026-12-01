import { TriangleAlert } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";

type Decision = "always" | "deny" | "once";

const DECISION_TEXT: Record<Decision, string> = {
  always: "已设为始终允许",
  deny: "已拒绝",
  once: "已允许本次",
};

export interface ApprovalCardProps {
  risk: "normal" | "high";
  title: string;
  // 完整命令或路径，纵向滚动而不截断，避免把危险参数藏在省略号后面。
  detail: string;
  // 多张卡并存时只让最新出现的一张拿默认焦点，其余传 false，否则后挂载的卡会把焦点抢走。
  autoFocus?: boolean;
}

// 流内审批卡（patterns.md 第 5 节）：默认焦点落在“拒绝”，误按回车不会放行；高危不提供“始终允许”。
export function ApprovalCard({ risk, title, detail, autoFocus = true }: ApprovalCardProps) {
  const [decision, setDecision] = useState<Decision | null>(null);
  const denyRef = useRef<HTMLButtonElement>(null);
  const titleId = useId();
  const high = risk === "high";

  useEffect(() => {
    if (autoFocus) denyRef.current?.focus({ preventScroll: true });
  }, [autoFocus]);

  return (
    <div
      role="group"
      aria-labelledby={titleId}
      className="my-4 rounded-md border border-border-strong bg-surface-raised p-4"
    >
      <div className="flex items-center gap-2">
        <TriangleAlert size={16} strokeWidth={1.6} aria-hidden className="shrink-0 text-warning" />
        <h3 id={titleId} className="min-w-0 flex-1 text-heading text-fg">
          {title}
        </h3>
        <span className="shrink-0 text-meta text-warning">{high ? "高风险" : "普通风险"}</span>
      </div>
      <pre
        className={cn(
          "mt-3 max-h-40 overflow-y-auto rounded-sm p-3 font-mono text-code break-all whitespace-pre-wrap text-fg",
          high ? "bg-warning-soft" : "bg-surface-subtle",
        )}
      >
        <code>{detail}</code>
      </pre>
      {decision ? (
        <p role="status" className="mt-3 text-right text-meta text-fg-secondary">
          {DECISION_TEXT[decision]}
        </p>
      ) : (
        <div className="mt-3 flex justify-end gap-2">
          {!high && (
            <Button className="h-7 px-3" onClick={() => setDecision("always")}>
              始终允许
            </Button>
          )}
          <Button ref={denyRef} variant="outline" className="h-7 px-3" onClick={() => setDecision("deny")}>
            拒绝
          </Button>
          <Button variant="ink" className="h-7 px-3" onClick={() => setDecision("once")}>
            仅本次允许
          </Button>
        </div>
      )}
    </div>
  );
}
