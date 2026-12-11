import {
  CircleSlash,
  CircleX,
  FilePen,
  FileText,
  FolderOpen,
  List,
  Search,
  Terminal,
  TriangleAlert,
  Wrench,
} from "lucide-react";
import { Fragment, useEffect, useId, useRef, type ReactNode } from "react";

import { cn } from "@/lib/cn";
import { HighlightedCodeLines } from "@/lib/code-highlight/HighlightedCode";
import { diffLines } from "@/lib/line-diff";
import { Button } from "@/lib/ui/button";
import {
  asArgRecord,
  formatBuiltinApprovalTitle,
  formatFileReadRange,
  parseEditOps,
  type EditOp,
} from "@/shared/builtin-tools";
import type { ApprovalDecision } from "@/types/ipc-common";
import type { ApprovalCardItem } from "@/types/ui-chat";

import { EditOpsDiff } from "../timeline/tool-details";

export interface ApprovalCardProps {
  item: ApprovalCardItem;
  // 当前会话绑定的工作区根目录，用于将 find/grep 缺省或 "." 路径还原为可读目录路径。
  workspaceRoot?: string | null | undefined;
  // 多张卡或跨会话并存时仅对当前可见会话的最新待审批卡传 true，避免后台或旧卡抢焦点。
  autoFocus?: boolean;
  onResolve: (item: ApprovalCardItem, decision: ApprovalDecision) => void;
}

// 后端默认未命中规则时的机械回退话术（crates/approval-policy/src/engine.rs）：常规审批无需向用户复述策略内部回退原因。
const DEFAULT_FALLBACK_REASON_RE = /^工具\s+`[^`]+`\s+未命中任何放行规则，按默认策略需人工审批$/;
const INLINE_CODE_RE = /`([^`]+)`/g;

function ApprovalHeaderIcon({ toolName, high }: { toolName: string; high: boolean }) {
  const className = cn("shrink-0", high ? "text-warning" : "text-accent");
  if (high) return <TriangleAlert size={16} strokeWidth={1.6} aria-hidden className={className} />;
  switch (toolName) {
    case "exec":
      return <Terminal size={16} strokeWidth={1.6} aria-hidden className={className} />;
    case "terminals":
      return <List size={16} strokeWidth={1.6} aria-hidden className={className} />;
    case "write":
    case "edit":
      return <FilePen size={16} strokeWidth={1.6} aria-hidden className={className} />;
    case "read":
      return <FileText size={16} strokeWidth={1.6} aria-hidden className={className} />;
    case "grep":
      return <Search size={16} strokeWidth={1.6} aria-hidden className={className} />;
    case "find":
      return <FolderOpen size={16} strokeWidth={1.6} aria-hidden className={className} />;
    default:
      return <Wrench size={16} strokeWidth={1.6} aria-hidden className={className} />;
  }
}

function renderReasonInlineCode(reason: string): ReactNode {
  const parts: ReactNode[] = [];
  let lastIndex = 0;
  for (const match of reason.matchAll(INLINE_CODE_RE)) {
    const start = match.index ?? 0;
    if (start > lastIndex) {
      parts.push(<Fragment key={`t-${lastIndex}`}>{reason.slice(lastIndex, start)}</Fragment>);
    }
    parts.push(
      <code key={`c-${start}`} className="rounded-xs bg-surface-subtle px-1 font-mono text-fg">
        {match[1]}
      </code>,
    );
    lastIndex = start + match[0].length;
  }
  if (lastIndex === 0) return reason;
  if (lastIndex < reason.length) {
    parts.push(<Fragment key={`t-${lastIndex}`}>{reason.slice(lastIndex)}</Fragment>);
  }
  return parts;
}

type ApprovalDetailModel =
  | { kind: "text"; text: string; compact: boolean }
  | { kind: "write"; path: string; content: string }
  | { kind: "edit"; path: string; edits: EditOp[] };

function resolveRootLabel(rawPath: string | undefined, workspaceRoot?: string | null): string {
  const cleaned = rawPath?.trim();
  if (!cleaned || cleaned === ".") {
    return workspaceRoot && workspaceRoot.trim().length > 0
      ? workspaceRoot.trim()
      : "工作区根目录 (.)";
  }
  return cleaned;
}

// 完整展示命令、路径与文件变更，严禁省略号截断以免隐藏危险参数（patterns.md 第 5 节）。
function buildApprovalDetail(
  toolName: string,
  args: unknown,
  workspaceRoot?: string | null,
): ApprovalDetailModel {
  const record = asArgRecord(args);
  if (record) {
    if (toolName === "exec" && typeof record.command === "string") {
      const text =
        typeof record.cwd === "string" && record.cwd.length > 0
          ? `cwd: ${record.cwd}\n${record.command}`
          : record.command;
      return { kind: "text", text, compact: !text.includes("\n") };
    }
    if (toolName === "terminals") {
      const tid = typeof record.id === "string" && record.id.trim().length > 0 ? record.id.trim() : null;
      const text = tid ? `读取终端 ${tid}` : "列举当前终端会话";
      return { kind: "text", text, compact: true };
    }
    if (toolName === "find") {
      const rawPath = typeof record.path === "string" ? record.path : undefined;
      const displayPath = resolveRootLabel(rawPath, workspaceRoot);
      const pattern = typeof record.pattern === "string" && record.pattern.length > 0 ? record.pattern : null;
      const text = pattern ? `${displayPath} · ${pattern}` : displayPath;
      return { kind: "text", text, compact: !text.includes("\n") };
    }
    if (toolName === "grep") {
      const pattern = typeof record.pattern === "string" ? record.pattern : "";
      const rawPath = typeof record.path === "string" ? record.path : undefined;
      const scope = resolveRootLabel(rawPath, workspaceRoot);
      const glob = typeof record.glob === "string" && record.glob.length > 0 ? record.glob : undefined;
      const parts = [pattern ? `/${pattern}/` : undefined, scope, glob].filter(Boolean);
      const text = parts.join(" · ");
      if (text.length > 0) return { kind: "text", text, compact: !text.includes("\n") };
    }
    if (typeof record.path === "string" && record.path.length > 0) {
      const rawPath = record.path;
      if (toolName === "read") {
        const range = formatFileReadRange(record);
        const text = range ? `${rawPath} · ${range}` : rawPath;
        return { kind: "text", text, compact: !text.includes("\n") };
      }
      if (toolName === "write" && typeof record.content === "string" && record.content.length > 0) {
        return { kind: "write", path: rawPath, content: record.content };
      }
      if (toolName === "edit") {
        const edits = parseEditOps(record);
        if (edits.length > 0) {
          return { kind: "edit", path: rawPath, edits };
        }
      }
      return { kind: "text", text: rawPath, compact: !rawPath.includes("\n") };
    }
  }
  try {
    const text = JSON.stringify(args, null, 2) ?? String(args);
    return { kind: "text", text, compact: !text.includes("\n") };
  } catch {
    const text = String(args);
    return { kind: "text", text, compact: !text.includes("\n") };
  }
}

function renderApprovalDetail(detail: ApprovalDetailModel, high: boolean): ReactNode {
  const surfaceClass = high ? "bg-warning-soft" : "bg-surface-subtle";
  if (detail.kind === "text") {
    return (
      <pre
        data-approval-detail
        className={cn(
          "max-h-40 overflow-y-auto rounded-sm font-mono text-code break-all whitespace-pre-wrap text-fg",
          detail.compact ? "px-3 py-2" : "px-3 py-2.5",
          surfaceClass,
        )}
      >
        <code>{detail.text}</code>
      </pre>
    );
  }
  if (detail.kind === "write") {
    return (
      <div
        data-approval-detail
        className="overflow-hidden rounded-sm bg-surface-subtle font-mono text-code text-fg"
      >
        <div className={cn("px-3 py-2 text-meta font-medium break-all text-fg", high && "bg-warning-soft")}>
          {detail.path}
        </div>
        <pre className="code-syntax max-h-40 overflow-y-auto overflow-x-hidden border-t border-hairline px-3 py-2.5 break-all whitespace-pre-wrap text-fg">
          <code>
            <HighlightedCodeLines code={detail.content} languageHint={detail.path} />
          </code>
        </pre>
      </div>
    );
  }
  const hasAll = detail.edits.some((op) => op.all);
  const allDiffable = detail.edits.every((op) => diffLines(op.old, op.new) !== null);
  const editHeader = hasAll ? `${detail.path} · 全部替换` : detail.path;
  if (allDiffable) {
    return (
      <div
        data-approval-detail
        className="overflow-hidden rounded-sm bg-surface-subtle font-mono text-code text-fg"
      >
        <EditOpsDiff
          ops={detail.edits}
          filePath={detail.path}
          headerLabel={editHeader}
          framed={false}
          showHeader
          maxHeightClassName="max-h-40"
        />
      </div>
    );
  }
  return (
    <div
      data-approval-detail
      className="overflow-hidden rounded-sm bg-surface-subtle font-mono text-code text-fg"
    >
      <div className={cn("px-3 py-2 text-meta font-medium break-all text-fg", high && "bg-warning-soft")}>
        {editHeader}
      </div>
      <EditOpsDiff
        ops={detail.edits}
        filePath={detail.path}
        framed={false}
        showHeader={false}
        containerClassName="max-h-40 overflow-y-auto overflow-x-hidden border-t border-hairline px-3 py-2.5"
        fallbackTextClassName="code-syntax mt-1 break-all whitespace-pre-wrap text-fg"
      />
    </div>
  );
}

function resolvedStatusText(item: ApprovalCardItem): string {
  if (item.status === "denied") {
    return item.resolvedReason ? `已拒绝：${item.resolvedReason}` : "已拒绝";
  }
  return "已中止";
}

// 正式流内审批卡（patterns.md 第 5 节、T-051、T-053）：
// - 仅 pending / submitting 渲染完整确认卡：无左侧彩色竖条、无扩散阴影，默认焦点落“拒绝”；
// - 常规审批采用中性工具图标与静谧灰阶，不贴“普通风险”标签，过滤引擎默认回退话术；
// - riskLevel === "high" 启用琥珀警告图标与“高风险”标签、隐藏“本会话始终允许”并切 bg-warning-soft 完整展示；
// - 批准（approved）直接退场（null）；无工具行承接的拒绝/中止收敛为无框单行轻量状态行。
export function ApprovalCard({
  item,
  workspaceRoot,
  autoFocus = false,
  onResolve,
}: ApprovalCardProps) {
  const denyRef = useRef<HTMLButtonElement>(null);
  const focusedOnceRef = useRef(false);
  const titleId = useId();
  const high = item.riskLevel === "high";
  const interactive = item.status === "pending" || item.status === "submitting";
  const submitting = item.status === "submitting";
  const trimmedReason = item.reason.trim();
  const showReason =
    trimmedReason.length > 0 && (high || !DEFAULT_FALLBACK_REASON_RE.test(trimmedReason));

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

  if (item.status === "approved") {
    return null;
  }

  if (!interactive) {
    const denied = item.status === "denied";
    const StatusIcon = denied ? CircleX : CircleSlash;
    return (
      <div
        role="status"
        data-approval-card={item.toolUseId}
        data-approval-status={item.status}
        data-approval-risk={item.riskLevel}
        className="flex min-h-7 items-start gap-2 py-1 text-ui text-fg-secondary"
      >
        <StatusIcon
          size={14}
          strokeWidth={1.6}
          aria-hidden
          className={cn("mt-0.5 shrink-0", denied ? "text-danger" : "text-fg-secondary")}
        />
        <span className="min-w-0 flex-1 break-words">
          <span className={denied ? "text-fg" : "text-fg-secondary"}>
            {formatBuiltinApprovalTitle(item.toolName)}
          </span>
          {" · "}
          <span className={denied ? "text-danger" : "text-fg-secondary"}>{resolvedStatusText(item)}</span>
        </span>
      </div>
    );
  }

  const detail = buildApprovalDetail(item.toolName, item.arguments, workspaceRoot);

  return (
    <div
      role="group"
      data-approval-card={item.toolUseId}
      data-approval-status={item.status}
      data-approval-risk={item.riskLevel}
      aria-labelledby={titleId}
      className="my-2 overflow-hidden rounded-md border border-border-strong bg-surface-raised shadow-card"
    >
      <div
        className={cn(
          "flex items-center gap-2 border-b border-hairline px-3.5 py-2.5",
          high ? "bg-warning-soft" : "bg-accent-tint",
        )}
      >
        <ApprovalHeaderIcon toolName={item.toolName} high={high} />
        <h3 id={titleId} className="min-w-0 flex-1 text-heading text-fg">
          {formatBuiltinApprovalTitle(item.toolName)}
        </h3>
        {high && <span className="shrink-0 text-meta font-medium text-warning">高风险</span>}
      </div>

      <div className="px-3.5 py-3">
        {showReason && (
          <p className="mb-2 break-words text-meta text-fg-secondary">
            {renderReasonInlineCode(trimmedReason)}
          </p>
        )}

        {renderApprovalDetail(detail, high)}

        {item.error && (
          <div
            role="alert"
            className="mt-2 rounded-sm bg-danger-soft px-3 py-2 break-words text-ui text-danger"
          >
            {item.error.message}
          </div>
        )}

        <div className="mt-3 flex flex-wrap items-center justify-between gap-2">
          {!high && (
            <Button
              className="-ml-2.5 h-7 px-2.5"
              title="仅在当前会话与工作区内生效，关闭或切换会话后失效"
              disabled={submitting}
              onClick={() => onResolve(item, "always")}
            >
              本会话始终允许
            </Button>
          )}
          <div className="ml-auto flex items-center gap-2">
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
        </div>
      </div>
    </div>
  );
}
