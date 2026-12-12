import { CircleSlash, CircleX, MessageSquarePlus, X } from "lucide-react";
import { Fragment, useEffect, useId, useRef, useState, type ReactNode } from "react";

import { cn } from "@/lib/cn";
import { HighlightedCodeLines } from "@/lib/code-highlight/HighlightedCode";
import { diffLines } from "@/lib/line-diff";
import { Button } from "@/lib/ui/button";
import { TextField } from "@/lib/ui/text-field";
import { BuiltinToolIcon } from "@/shared/builtin-tool-icon";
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

function ApprovalHeaderIcon({ toolName }: { toolName: string }) {
  return <BuiltinToolIcon toolName={toolName} size={16} className="shrink-0 text-accent" />;
}

const INLINE_CODE_RE = /`([^`]+)`/g;

function renderInlineCode(text: string): ReactNode {
  const parts: ReactNode[] = [];
  let lastIndex = 0;
  for (const match of text.matchAll(INLINE_CODE_RE)) {
    const start = match.index ?? 0;
    if (start > lastIndex) {
      parts.push(<Fragment key={`t-${lastIndex}`}>{text.slice(lastIndex, start)}</Fragment>);
    }
    parts.push(
      <code key={`c-${start}`} className="rounded-xs bg-surface-subtle px-1 font-mono text-fg">
        {match[1]}
      </code>,
    );
    lastIndex = start + match[0].length;
  }
  if (lastIndex === 0) return text;
  if (lastIndex < text.length) {
    parts.push(<Fragment key={`t-${lastIndex}`}>{text.slice(lastIndex)}</Fragment>);
  }
  return parts;
}

function stripInlineBackticks(text: string): string {
  return text.replace(/`/g, "");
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

function renderApprovalDetail(detail: ApprovalDetailModel): ReactNode {
  const surfaceClass = "bg-surface-subtle";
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
        <div className="px-3 py-2 text-meta font-medium break-all text-fg">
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
      <div className="px-3 py-2 text-meta font-medium break-all text-fg">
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

// 正式流内审批卡（patterns.md 第 5 节、ADR-0028）：
// - 仅 pending / submitting 渲染完整确认卡：无左侧彩色竖条、无风险等级标签、默认焦点落“拒绝”；
// - `rememberOptions` 非空时展示具象记住规则及「本会话允许」「本工作区持久允许（仅绑定工作区可用）」；
// - 支持按需展开拒绝反馈输入并随 `Deny { feedback }` 透传；批准直接退场，无工具行承接的拒绝/中止收敛为单行状态行。
export function ApprovalCard({
  item,
  workspaceRoot,
  autoFocus = false,
  onResolve,
}: ApprovalCardProps) {
  const [selectedOptionId, setSelectedOptionId] = useState<string>(
    () => item.rememberOptions[0]?.optionId ?? "",
  );
  const [feedbackOpen, setFeedbackOpen] = useState(false);
  const [feedback, setFeedback] = useState("");
  const denyRef = useRef<HTMLButtonElement>(null);
  const feedbackInputRef = useRef<HTMLInputElement>(null);
  const focusedOnceRef = useRef(false);
  const titleId = useId();
  const rememberDescId = useId();
  const interactive = item.status === "pending" || item.status === "submitting";
  const submitting = item.status === "submitting";
  const trimmedReason = item.reason.trim();
  const showReason = trimmedReason.length > 0;
  const hasWorkspace = typeof workspaceRoot === "string" && workspaceRoot.trim().length > 0;
  const activeRememberOption =
    item.rememberOptions.find((opt) => opt.optionId === selectedOptionId) ??
    item.rememberOptions[0];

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

  useEffect(() => {
    if (feedbackOpen) {
      feedbackInputRef.current?.focus({ preventScroll: true });
    }
  }, [feedbackOpen]);

  function submitDeny() {
    const trimmed = feedback.trim();
    onResolve(item, trimmed.length > 0 ? { kind: "deny", feedback: trimmed } : { kind: "deny" });
  }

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
      aria-labelledby={titleId}
      className="my-2 overflow-hidden rounded-md border border-border-strong bg-surface-raised shadow-card"
    >
      <div className="flex items-center gap-2 border-b border-hairline bg-accent-tint px-3.5 py-2.5">
        <ApprovalHeaderIcon toolName={item.toolName} />
        <h3 id={titleId} className="min-w-0 flex-1 text-heading text-fg">
          {formatBuiltinApprovalTitle(item.toolName)}
        </h3>
      </div>

      <div className="px-3.5 py-3">
        {showReason && (
          <p className="mb-2 break-words text-meta text-fg-secondary">
            {renderInlineCode(trimmedReason)}
          </p>
        )}

        {renderApprovalDetail(detail)}

        {activeRememberOption && item.rememberOptions.length === 1 && (
          <div
            id={rememberDescId}
            data-approval-remember-label
            className="mt-2.5 flex flex-wrap items-center gap-1 text-meta text-fg-secondary"
          >
            <span>记住授权：</span>
            <span>{renderInlineCode(activeRememberOption.label)}</span>
          </div>
        )}

        {activeRememberOption && item.rememberOptions.length > 1 && (
          <div
            id={rememberDescId}
            data-approval-remember-options
            role="radiogroup"
            aria-label="选择要记住的授权规则"
            className="mt-2.5 flex flex-wrap items-center gap-1.5"
          >
            <span className="text-meta text-fg-secondary">记住授权：</span>
            {item.rememberOptions.map((option) => {
              const selected = option.optionId === activeRememberOption.optionId;
              return (
                <button
                  key={option.optionId}
                  type="button"
                  role="radio"
                  aria-checked={selected}
                  disabled={submitting}
                  onClick={() => setSelectedOptionId(option.optionId)}
                  className={cn(
                    "inline-flex items-center rounded-xs px-2 py-0.5 text-meta transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:opacity-50",
                    selected
                      ? "bg-fill-selected font-medium text-fg"
                      : "bg-surface-subtle text-fg-secondary hover:bg-fill-hover hover:text-fg",
                  )}
                >
                  {renderInlineCode(option.label)}
                </button>
              );
            })}
          </div>
        )}

        {!feedbackOpen ? (
          <div className="mt-2 flex items-center">
            <Button
              size="xs"
              variant="plain"
              className="-ml-2"
              disabled={submitting}
              onClick={() => setFeedbackOpen(true)}
            >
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
              disabled={submitting}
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
                  submitDeny();
                }
              }}
            />
            <Button
              variant="plain"
              size="icon-md"
              aria-label="收起纠正反馈"
              title="收起纠正反馈"
              disabled={submitting}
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

        {item.error && (
          <div
            role="alert"
            className="mt-2 rounded-sm bg-danger-soft px-3 py-2 break-words text-ui text-danger"
          >
            {item.error.message}
          </div>
        )}

        <div className="mt-3 flex flex-wrap items-center justify-between gap-2">
          {activeRememberOption && (
            <div className="flex flex-wrap items-center gap-1">
              <Button
                variant="plain"
                className="-ml-2 h-7 px-2"
                aria-describedby={rememberDescId}
                title={`仅在当前会话内记住：${stripInlineBackticks(activeRememberOption.label)}`}
                disabled={submitting}
                onClick={() =>
                  onResolve(item, {
                    kind: "approve_and_remember",
                    optionId: activeRememberOption.optionId,
                    scope: "session",
                  })
                }
              >
                本会话允许
              </Button>
              <Button
                variant="plain"
                className="h-7 px-2"
                aria-describedby={rememberDescId}
                title={
                  hasWorkspace
                    ? `持久保存到工作区信任清单：${stripInlineBackticks(activeRememberOption.label)}`
                    : "未绑定工作区，无法持久允许"
                }
                disabled={submitting || !hasWorkspace}
                onClick={() =>
                  onResolve(item, {
                    kind: "approve_and_remember",
                    optionId: activeRememberOption.optionId,
                    scope: "workspace",
                  })
                }
              >
                本工作区持久允许
              </Button>
            </div>
          )}
          <div className="ml-auto flex items-center gap-2">
            <Button
              ref={denyRef}
              variant="outline"
              className="h-7 px-3"
              disabled={submitting}
              onClick={submitDeny}
            >
              拒绝
            </Button>
            <Button
              variant="ink"
              className="h-7 px-3"
              disabled={submitting}
              onClick={() => onResolve(item, { kind: "approve_once" })}
            >
              仅本次允许
            </Button>
          </div>
        </div>
      </div>
    </div>
  );
}
