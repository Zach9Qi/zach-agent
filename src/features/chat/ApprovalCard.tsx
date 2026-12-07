import { TriangleAlert } from "lucide-react";
import { useEffect, useId, useRef } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import type { ApprovalDecision } from "@/types/ipc-common";
import type { ApprovalCardItem } from "@/types/ui-chat";

export interface ApprovalCardProps {
  item: ApprovalCardItem;
  // 多张卡或跨会话并存时仅对当前可见会话的最新待审批卡传 true，避免后台或旧卡抢焦点。
  autoFocus?: boolean;
  onResolve: (item: ApprovalCardItem, decision: ApprovalDecision) => void;
}

function approvalTitle(toolName: string): string {
  switch (toolName) {
    case "terminal_exec":
      return "请求执行终端命令";
    case "file_write":
      return "请求写入文件";
    case "file_edit":
      return "请求编辑文件";
    case "file_read":
      return "请求读取文件";
    case "file_list":
      return "请求列举目录";
    default:
      return `请求执行工具 ${toolName}`;
  }
}

// 完整展示命令或路径，严禁省略号截断以免隐藏危险参数（patterns.md 第 5 节）。
function formatApprovalDetail(toolName: string, args: unknown): string {
  if (typeof args === "object" && args !== null && !Array.isArray(args)) {
    const record = args as Record<string, unknown>;
    if (toolName === "terminal_exec" && typeof record.command === "string") {
      if (typeof record.cwd === "string" && record.cwd.length > 0) {
        return `cwd: ${record.cwd}\n${record.command}`;
      }
      return record.command;
    }
    if (typeof record.path === "string" && record.path.length > 0) {
      return record.path;
    }
  }
  try {
    return JSON.stringify(args, null, 2) ?? String(args);
  } catch {
    return String(args);
  }
}

function resolvedStatusText(item: ApprovalCardItem): string {
  if (item.status === "approved") {
    return item.submittedDecision === "always" ? "已设为始终允许" : "已允许本次";
  }
  if (item.status === "denied") {
    return item.resolvedReason ? `已拒绝：${item.resolvedReason}` : "已拒绝";
  }
  return "已中止";
}

// 正式流内审批卡（patterns.md 第 5 节）：
// - 无左侧彩色竖条、无扩散阴影；默认焦点落“拒绝”；
// - riskLevel === "high" 隐藏“始终允许”并切 bg-warning-soft 完整展示命令/路径；
// - 收到 approval_resolved 或 run_finished（cancelled/failed）后即时收敛为不可交互态。
export function ApprovalCard({ item, autoFocus = false, onResolve }: ApprovalCardProps) {
  const denyRef = useRef<HTMLButtonElement>(null);
  const focusedOnceRef = useRef(false);
  const titleId = useId();
  const high = item.riskLevel === "high";
  const interactive = item.status === "pending" || item.status === "submitting";
  const submitting = item.status === "submitting";
  const detail = formatApprovalDetail(item.toolName, item.arguments);

  useEffect(() => {
    if (autoFocus && item.status === "pending") {
      if (!focusedOnceRef.current) {
        focusedOnceRef.current = true;
        denyRef.current?.focus({ preventScroll: true });
      }
    } else {
      focusedOnceRef.current = false;
    }
  }, [autoFocus, item.status]);

  return (
    <div
      role="group"
      data-approval-card={item.toolUseId}
      data-approval-status={item.status}
      data-approval-risk={item.riskLevel}
      aria-labelledby={titleId}
      className="my-3 rounded-md border border-border-strong bg-surface-raised p-4"
    >
      <div className="flex items-center gap-2">
        <TriangleAlert size={16} strokeWidth={1.6} aria-hidden className="shrink-0 text-warning" />
        <h3 id={titleId} className="min-w-0 flex-1 text-heading text-fg">
          {approvalTitle(item.toolName)}
        </h3>
        <span className="shrink-0 text-meta text-warning">{high ? "高风险" : "普通风险"}</span>
      </div>

      {item.reason.length > 0 && (
        <p className="mt-1.5 break-words text-meta text-fg-secondary">{item.reason}</p>
      )}

      <pre
        className={cn(
          "mt-3 max-h-40 overflow-y-auto rounded-sm p-3 font-mono text-code break-all whitespace-pre-wrap text-fg",
          high ? "bg-warning-soft" : "bg-surface-subtle",
        )}
      >
        <code>{detail}</code>
      </pre>

      {item.error && (
        <div
          role="alert"
          className="mt-2 rounded-sm bg-danger-soft px-3 py-2 break-words text-ui text-danger"
        >
          {item.error.message}
        </div>
      )}

      {interactive ? (
        <div className="mt-3 flex justify-end gap-2">
          {!high && (
            <Button
              className="h-7 px-3"
              disabled={submitting}
              onClick={() => onResolve(item, "always")}
            >
              始终允许
            </Button>
          )}
          <Button
            ref={denyRef}
            variant="outline"
            className="h-7 px-3"
            disabled={submitting}
            onClick={() => onResolve(item, "deny")}
          >
            拒绝
          </Button>
          <Button
            variant="ink"
            className="h-7 px-3"
            disabled={submitting}
            onClick={() => onResolve(item, "once")}
          >
            仅本次允许
          </Button>
        </div>
      ) : (
        <p role="status" className="mt-3 text-right text-meta text-fg-secondary">
          {resolvedStatusText(item)}
        </p>
      )}
    </div>
  );
}
