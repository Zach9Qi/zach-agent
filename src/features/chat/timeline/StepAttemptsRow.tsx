// 单步模型调用重试尝试（Attempt）折叠明细行：默认折叠展示克制摘要，展开后按 attemptIndex
// 递增列出每次尝试的序号、状态、模型、耗时、首字耗时、残字标记与脱敏错误（ADR-0034 第 3、5 节）。

import ChevronRight from "~icons/lucide/chevron-right";
import RotateCcw from "~icons/lucide/rotate-ccw";
import { useId, useState } from "react";

import { cn } from "@/lib/cn";
import { formatDuration, formatExactDuration } from "@/lib/format";
import { Collapse } from "@/lib/ui/collapse";
import type { TraceAttemptDto, TraceAttemptStatusDto } from "@/types/ipc-chat";

import { ROW_BUTTON_CLASS } from "./step-timeline-metrics";

function formatAttemptsSummaryDetail(attempts: readonly TraceAttemptDto[]): string {
  const total = attempts.length;
  const failed = attempts.filter((item) => item.status === "failed").length;
  const cancelled = attempts.filter((item) => item.status === "cancelled").length;
  const breakdown: string[] = [];
  if (failed > 0) breakdown.push(`${failed} 次失败`);
  if (cancelled > 0) breakdown.push(`${cancelled} 次已取消`);
  return breakdown.length > 0 ? `${total} 次尝试（${breakdown.join("，")}）` : `${total} 次尝试`;
}

function attemptStatusMeta(status: TraceAttemptStatusDto): { label: string; className: string } {
  switch (status) {
    case "failed":
      return { label: "失败", className: "font-medium text-danger" };
    case "cancelled":
      return { label: "已取消", className: "text-fg-secondary" };
    case "completed":
      return { label: "成功", className: "font-medium text-fg" };
  }
}

function partialOutputLabel(attempt: TraceAttemptDto): string | null {
  // 后端在成功尝试完成时也会将 had_partial_output 置 true，仅对失败/取消尝试标注残字。
  if (!attempt.hadPartialOutput || attempt.status === "completed") return null;
  return attempt.status === "failed" ? "断流前有残字" : "中断前有残字";
}

export interface StepAttemptsRowProps {
  attempts: readonly TraceAttemptDto[];
}

export function StepAttemptsRow({ attempts }: StepAttemptsRowProps) {
  const [open, setOpen] = useState(false);
  const detailId = useId();

  if (attempts.length === 0) return null;

  const summaryDetail = formatAttemptsSummaryDetail(attempts);
  const sorted = [...attempts].sort((a, b) => a.attemptIndex - b.attemptIndex);

  return (
    <li data-timeline-row="attempts">
      <button
        type="button"
        aria-expanded={open}
        aria-controls={detailId}
        onClick={() => setOpen((prev) => !prev)}
        className={cn(ROW_BUTTON_CLASS, "h-7 text-ui")}
      >
        <RotateCcw
          size={14}
          strokeWidth={1.6}
          aria-hidden
          className="shrink-0 text-fg-secondary"
        />
        <span className="min-w-0 flex-1 truncate">
          <span className="text-fg">重试记录</span>
          {" · "}
          <span className="text-fg-secondary tabular-nums">{summaryDetail}</span>
        </span>
        <ChevronRight
          size={14}
          strokeWidth={1.6}
          aria-hidden
          className={cn(
            "shrink-0 text-fg-secondary transition-transform duration-180 ease-apple",
            open && "rotate-90",
          )}
        />
      </button>
      <Collapse open={open} id={detailId}>
        <section
          aria-label="重试尝试明细"
          className="mb-1.5 ml-2 rounded-sm bg-surface-subtle px-2.5 py-2 text-meta text-fg-secondary @lg:ml-7.5"
        >
          <ol aria-label="尝试时间轴" className="tabular-nums">
            {sorted.map((attempt, index) => {
              const statusMeta = attemptStatusMeta(attempt.status);
              const modelName = attempt.model.trim();
              const compactDuration = formatDuration(attempt.durationMs);
              const exactDuration = formatExactDuration(attempt.durationMs);
              const partialLabel = partialOutputLabel(attempt);
              const errorCode = attempt.errorCode?.trim() || null;
              const rawMessage = attempt.errorMessage?.trim() || null;
              const errorMessage = rawMessage && rawMessage !== errorCode ? rawMessage : null;
              const errorTitle = [errorCode, errorMessage]
                .filter((part): part is string => part !== null)
                .join(" · ");
              return (
                <li
                  key={`${attempt.attemptIndex}-${attempt.createdAtMs}-${index}`}
                  className={cn("min-w-0", index > 0 && "mt-2 border-t border-hairline pt-2")}
                >
                  <div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-0.5">
                    <span className="shrink-0 font-mono font-medium text-fg">
                      {`#${attempt.attemptIndex + 1}`}
                    </span>
                    {" "}
                    <span className={cn("shrink-0", statusMeta.className)}>
                      {statusMeta.label}
                    </span>
                    {modelName && " "}
                    {modelName && (
                      <span
                        title={modelName}
                        className="min-w-20 flex-1 truncate font-mono text-fg-secondary"
                      >
                        {modelName}
                      </span>
                    )}
                    {" "}
                    <span className="ml-auto flex shrink-0 items-center gap-x-2 text-fg-secondary tabular-nums">
                      {partialLabel && <span>{partialLabel}</span>}
                      {partialLabel && " "}
                      {attempt.firstTokenMs !== undefined && (
                        <span title={`首字耗时 ${formatExactDuration(attempt.firstTokenMs)}`}>
                          {`首字 ${formatDuration(attempt.firstTokenMs)}`}
                        </span>
                      )}
                      {attempt.firstTokenMs !== undefined && " "}
                      <span
                        title={exactDuration !== compactDuration ? exactDuration : undefined}
                        className="font-medium text-fg"
                      >
                        {compactDuration}
                      </span>
                    </span>
                  </div>
                  {errorTitle && (
                    <p
                      title={errorTitle}
                      className="mt-1 line-clamp-2 break-words text-meta text-fg-secondary"
                    >
                      {errorCode && <span className="font-mono text-fg">{errorCode}</span>}
                      {errorCode && errorMessage && " · "}
                      {errorMessage}
                    </p>
                  )}
                </li>
              );
            })}
          </ol>
        </section>
      </Collapse>
    </li>
  );
}
