import { CircleX, Terminal } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";

type Decision = "always" | "deny" | "once";

export interface ApprovalCardProps {
  title: string;
  // 完整命令或路径，纵向滚动而不截断，避免把危险参数藏在省略号后面。
  detail: string;
  // 多张卡并存时只让最新出现的一张拿默认焦点，其余传 false，否则后挂载的卡会把焦点抢走。
  autoFocus?: boolean;
}

// 流内审批卡（patterns.md 第 5 节、ADR-0028）：统一抬升中性确认样式；默认焦点落在“拒绝”，允许后直接退场，拒绝收敛为单行轻量状态。
export function ApprovalCard({ title, detail, autoFocus = true }: ApprovalCardProps) {
  const [decision, setDecision] = useState<Decision | null>(null);
  const denyRef = useRef<HTMLButtonElement>(null);
  const titleId = useId();
  const compact = !detail.includes("\n");
  const HeaderIcon = Terminal;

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
      <div className="flex items-center gap-2 border-b border-hairline bg-accent-tint px-3.5 py-2.5">
        <HeaderIcon
          size={16}
          strokeWidth={1.6}
          aria-hidden
          className="shrink-0 text-accent"
        />
        <h3 id={titleId} className="min-w-0 flex-1 text-heading text-fg">
          {title}
        </h3>
      </div>
      <div className="px-3.5 py-3">
        <pre
          className={cn(
            "max-h-40 overflow-y-auto rounded-sm bg-surface-subtle font-mono text-code break-all whitespace-pre-wrap text-fg",
            compact ? "px-3 py-2" : "px-3 py-2.5",
          )}
        >
          <code>{detail}</code>
        </pre>
        <div className="mt-3 flex flex-wrap items-center justify-between gap-2">
          <Button
            className="-ml-2.5 h-7 px-2.5"
            title="仅在当前会话与工作区内生效，关闭或切换会话后失效"
            onClick={() => setDecision("always")}
          >
            本会话始终允许
          </Button>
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
