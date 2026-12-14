import CircleX from "~icons/lucide/circle-x";
import MessageSquarePlus from "~icons/lucide/message-square-plus";
import Terminal from "~icons/lucide/terminal";
import X from "~icons/lucide/x";
import { useEffect, useId, useRef, useState } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import { TextField } from "@/lib/ui/text-field";

type Decision = "session" | "workspace" | "deny" | "once";

export interface ApprovalCardProps {
  title: string;
  // 完整命令或路径，纵向滚动而不截断，避免把危险参数藏在省略号后面。
  detail: string;
  // 具象记住规则标签；缺省模拟后端未下发 rememberOptions，不渲染记住操作。
  rememberLabel?: string;
  // 是否已绑定工作区，未绑定时禁用「本工作区持久允许」。
  hasWorkspace?: boolean;
  // 多张卡并存时只让最新出现的一张拿默认焦点，其余传 false，否则后挂载的卡会把焦点抢走。
  autoFocus?: boolean;
}

// 流内审批卡样板（patterns.md 第 5 节、ADR-0028）：统一抬升中性确认样式；默认焦点落在“拒绝”，
// 有记住选项时展示双作用域允许，支持按需拒绝反馈，允许后直接退场，拒绝收敛为单行轻量状态。
export function ApprovalCard({
  title,
  detail,
  rememberLabel,
  hasWorkspace = true,
  autoFocus = true,
}: ApprovalCardProps) {
  const [decision, setDecision] = useState<Decision | null>(null);
  const [feedbackOpen, setFeedbackOpen] = useState(false);
  const [feedback, setFeedback] = useState("");
  const denyRef = useRef<HTMLButtonElement>(null);
  const feedbackInputRef = useRef<HTMLInputElement>(null);
  const titleId = useId();
  const rememberDescId = useId();
  const compact = !detail.includes("\n");
  const HeaderIcon = Terminal;

  useEffect(() => {
    if (autoFocus && decision === null) denyRef.current?.focus({ preventScroll: true });
  }, [autoFocus, decision]);

  useEffect(() => {
    if (feedbackOpen) {
      feedbackInputRef.current?.focus({ preventScroll: true });
    }
  }, [feedbackOpen]);

  if (decision === "once" || decision === "session" || decision === "workspace") {
    return null;
  }

  if (decision === "deny") {
    const trimmed = feedback.trim();
    return (
      <div role="status" className="my-2 flex min-h-7 items-start gap-2 py-1 text-ui text-fg-secondary">
        <CircleX size={14} strokeWidth={1.6} aria-hidden className="mt-0.5 shrink-0 text-danger" />
        <span className="min-w-0 flex-1 break-words">
          <span className="text-fg">{title}</span>
          {" · "}
          <span className="text-danger">{trimmed ? `已拒绝：${trimmed}` : "已拒绝"}</span>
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

        {rememberLabel && (
          <div id={rememberDescId} className="mt-2.5 text-meta text-fg-secondary">
            记住授权：{rememberLabel}
          </div>
        )}

        {!feedbackOpen ? (
          <div className="mt-2 flex items-center">
            <Button size="xs" variant="plain" className="-ml-2" onClick={() => setFeedbackOpen(true)}>
              <MessageSquarePlus size={12} strokeWidth={1.6} aria-hidden />
              <span>附带纠正反馈</span>
            </Button>
          </div>
        ) : (
          <div className="mt-2.5 flex items-center gap-1.5">
            <TextField
              ref={feedbackInputRef}
              width="fill"
              aria-label="拒绝原因或纠正建议"
              placeholder="输入拒绝原因或给模型的纠正建议（可选）"
              value={feedback}
              onChange={(event) => setFeedback(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Escape" && !event.nativeEvent.isComposing) {
                  event.preventDefault();
                  event.stopPropagation();
                  setFeedback("");
                  setFeedbackOpen(false);
                  denyRef.current?.focus();
                  return;
                }
                if (event.key === "Enter" && !event.nativeEvent.isComposing) {
                  event.preventDefault();
                  event.stopPropagation();
                  setDecision("deny");
                }
              }}
            />
            <Button
              variant="plain"
              size="md"
              aria-label="收起纠正反馈"
              className="w-8 shrink-0 px-0"
              onClick={() => {
                setFeedback("");
                setFeedbackOpen(false);
                denyRef.current?.focus();
              }}
            >
              <X size={14} strokeWidth={1.6} aria-hidden />
            </Button>
          </div>
        )}

        <div className="mt-3 flex flex-wrap items-center justify-between gap-2">
          {rememberLabel && (
            <div className="flex flex-wrap items-center gap-1">
              <Button
                variant="plain"
                size="sm"
                className="-ml-2.5"
                aria-describedby={rememberDescId}
                onClick={() => setDecision("session")}
              >
                本会话允许
              </Button>
              <Button
                variant="plain"
                size="sm"
                aria-describedby={rememberDescId}
                disabled={!hasWorkspace}
                onClick={() => setDecision("workspace")}
              >
                本工作区持久允许
              </Button>
            </div>
          )}
          <div className="ml-auto flex items-center gap-2">
            <Button ref={denyRef} variant="outline" size="sm" onClick={() => setDecision("deny")}>
              拒绝
            </Button>
            <Button variant="ink" size="sm" onClick={() => setDecision("once")}>
              仅本次允许
            </Button>
          </div>
        </div>
      </div>
    </div>
  );
}
