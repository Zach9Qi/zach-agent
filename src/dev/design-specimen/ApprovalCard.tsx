import { CircleX, Terminal, TriangleAlert } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";

type Decision = "always" | "deny" | "once";

export interface ApprovalCardProps {
  risk: "normal" | "high";
  title: string;
  // 完整命令或路径，纵向滚动而不截断，避免把危险参数藏在省略号后面。
  detail: string;
  // 多张卡并存时只让最新出现的一张拿默认焦点，其余传 false，否则后挂载的卡会把焦点抢走。
  autoFocus?: boolean;
}

// 流内审批卡（patterns.md 第 5 节、T-051、T-053）：常规审批中性静谧、无“普通风险”标签，
// 高风险显琥珀告警并隐藏“本会话始终允许”；默认焦点落在“拒绝”，允许后直接退场，拒绝收敛为单行轻量状态。
export function ApprovalCard({ risk, title, detail, autoFocus = true }: ApprovalCardProps) {
  const [decision, setDecision] = useState<Decision | null>(null);
  const denyRef = useRef<HTMLButtonElement>(null);
  const titleId = useId();
  const high = risk === "high";
  const compact = !detail.includes("\n");
  const HeaderIcon = high ? TriangleAlert : Terminal;

  useEffect(() => {
    if (autoFocus && decision === null) denyRef.current?.focus({ preventScroll: true });
  }, [autoFocus, decision]);

  if (decision === "once" || decision === "always") {
    return null;
  }

  if (decision === "deny") {
    return (
      <div role="status" className="my-2 flex min-h-7 items-start gap-2 py-1 text-ui text-fg-secondary">
        <CircleX size={14} strokeWidth={1.6} aria-hidden className="mt-0.5 shrink-0 text-danger" />
        <span className="min-w-0 flex-1 break-words">
          <span className="text-fg">{title}</span>
          {" · "}
          <span className="text-danger">已拒绝</span>
        </span>
      </div>
    );
  }

  return (
    <div
      role="group"
      aria-labelledby={titleId}
      className="my-3 overflow-hidden rounded-md border border-border-strong bg-surface-raised shadow-card"
    >
      <div
        className={cn(
          "flex items-center gap-2 border-b border-hairline px-3.5 py-2.5",
          high ? "bg-warning-soft" : "bg-accent-tint",
        )}
      >
        <HeaderIcon
          size={16}
          strokeWidth={1.6}
          aria-hidden
          className={cn("shrink-0", high ? "text-warning" : "text-accent")}
        />
        <h3 id={titleId} className="min-w-0 flex-1 text-heading text-fg">
          {title}
        </h3>
        {high && <span className="shrink-0 text-meta font-medium text-warning">高风险</span>}
      </div>
      <div className="px-3.5 py-3">
        <pre
          className={cn(
            "max-h-40 overflow-y-auto rounded-sm font-mono text-code break-all whitespace-pre-wrap text-fg",
            compact ? "px-3 py-2" : "px-3 py-2.5",
            high ? "bg-warning-soft" : "bg-surface-subtle",
          )}
        >
          <code>{detail}</code>
        </pre>
        <div className="mt-3 flex flex-wrap items-center justify-between gap-2">
          {!high && (
            <Button
              className="-ml-2.5 h-7 px-2.5"
              title="仅在当前会话与工作区内生效，关闭或切换会话后失效"
              onClick={() => setDecision("always")}
            >
              本会话始终允许
            </Button>
          )}
          <div className="ml-auto flex items-center gap-2">
            <Button ref={denyRef} variant="outline" className="h-7 px-3" onClick={() => setDecision("deny")}>
              拒绝
            </Button>
            <Button variant="ink" className="h-7 px-3" onClick={() => setDecision("once")}>
              仅本次允许
            </Button>
          </div>
        </div>
      </div>
    </div>
  );
}
