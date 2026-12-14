import ChevronRight from "~icons/lucide/chevron-right";
import Minimize2 from "~icons/lucide/minimize-2";
import { memo, useId, useState } from "react";

import { Collapse } from "@/lib/ui/collapse";
import { formatExactMicroUsdCost, formatMicroUsdCost } from "@/shared/model-metadata";
import type { SessionCompactionDto } from "@/types/ipc-chat";

import { MarkdownContent } from "../MarkdownContent";
import { formatMessageIsoDateTime, formatMessageTimestamp } from "../metrics/message-time";
import { formatCompactTokenCount, formatTokenCount } from "../timeline/step-format";

import { formatCompactionTriggerLabel } from "./compaction-helpers";

export interface CompactionDividerProps {
  compaction: SessionCompactionDto;
}

/**
 * 对话流内非破坏性上下文压缩检查点分界线（T-085 / ADR-0025）：
 * 默认收折为左右发丝线与居中单行按钮，点击原位平滑展开查看摘要正文、触发信息与涉及文件，
 * 不套卡片、不遮挡或改写上下历史消息。
 */
export const CompactionDivider = memo(function CompactionDivider({
  compaction,
}: CompactionDividerProps) {
  const [expanded, setExpanded] = useState(false);
  const panelId = useId();

  const triggerLabel = formatCompactionTriggerLabel(compaction.triggerKind);
  const formattedTime = formatMessageTimestamp(compaction.createdAtMs);
  const isoTime = formatMessageIsoDateTime(compaction.createdAtMs);
  const compactBefore = formatCompactTokenCount(compaction.tokensBefore);
  const compactAfter = formatCompactTokenCount(compaction.tokensAfter);
  const exactTokenRange = `${formatTokenCount(compaction.tokensBefore)} → ${formatTokenCount(compaction.tokensAfter)} tokens`;
  const compactCost = formatMicroUsdCost(compaction.costMicroUsd);
  const exactCost = formatExactMicroUsdCost(compaction.costMicroUsd);
  const hasFiles = compaction.modifiedFiles.length > 0 || compaction.readFiles.length > 0;

  return (
    <div data-compaction-divider={compaction.id} className="my-1">
      <div className="flex items-center gap-3">
        <span aria-hidden className="h-px min-w-3 flex-1 bg-hairline" />
        <button
          type="button"
          aria-expanded={expanded}
          aria-controls={panelId}
          title={`查看压缩摘要（${exactTokenRange}）`}
          onClick={() => setExpanded((prev) => !prev)}
          className="inline-flex max-w-full min-w-0 items-center gap-1.5 rounded-sm px-2.5 py-1 text-meta text-fg-secondary transition-colors duration-140 ease-apple hover:bg-fill-hover hover:text-fg focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
        >
          <span className="flex min-w-0 flex-wrap items-center justify-center gap-x-1.5 gap-y-0.5">
            <span className="inline-flex shrink-0 items-center gap-1.5">
              <Minimize2 size={12} strokeWidth={1.6} aria-hidden className="shrink-0" />
              <span>已压缩上下文</span>
            </span>
            <span className="inline-flex shrink-0 items-center gap-1.5">
              <span aria-hidden className="text-fg-tertiary">
                ·
              </span>
              <span className="font-medium text-fg tabular-nums">
                {compactBefore} → {compactAfter}
              </span>
            </span>
            <span className="inline-flex shrink-0 items-center gap-1.5">
              <span aria-hidden className="text-fg-tertiary">
                ·
              </span>
              <span>{triggerLabel}</span>
            </span>
          </span>
          <ChevronRight
            size={12}
            strokeWidth={1.6}
            aria-hidden
            className={`shrink-0 transition-transform duration-180 ease-apple ${
              expanded ? "rotate-90" : ""
            }`}
          />
        </button>
        <span aria-hidden className="h-px min-w-3 flex-1 bg-hairline" />
      </div>

      <Collapse open={expanded} id={panelId}>
        <div className="mt-2 rounded-md bg-surface-subtle px-4 py-3 text-ui text-fg">
          <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-meta text-fg-secondary tabular-nums">
            <span>已压缩较早对话，最近若干轮保留原文</span>
            <span>用量：{exactTokenRange}</span>
            {compactCost !== null && (
              <span data-compaction-cost title={`摘要请求费用 ${exactCost ?? compactCost}`}>
                费用：<span className="font-medium text-fg">{compactCost}</span>
              </span>
            )}
            {compaction.model && (
              <span className="font-mono break-all">模型：{compaction.model}</span>
            )}
            {formattedTime !== null && <time dateTime={isoTime}>{formattedTime}</time>}
          </div>

          {compaction.focusPrompt && (
            <p className="mt-2 border-t border-hairline pt-2 text-meta text-fg-secondary break-words">
              保留重点：<span className="text-fg">{compaction.focusPrompt}</span>
            </p>
          )}

          {hasFiles && (
            <div className="mt-2 space-y-1 border-t border-hairline pt-2 text-meta text-fg-secondary">
              {compaction.modifiedFiles.length > 0 && (
                <div className="break-all">
                  <span>已修改文件：</span>
                  <span className="font-mono text-fg">{compaction.modifiedFiles.join("、")}</span>
                </div>
              )}
              {compaction.readFiles.length > 0 && (
                <div className="break-all">
                  <span>已查阅文件：</span>
                  <span className="font-mono text-fg">{compaction.readFiles.join("、")}</span>
                </div>
              )}
            </div>
          )}

          <div className="mt-2.5 border-t border-hairline pt-2.5 text-body text-fg">
            <MarkdownContent content={compaction.summaryText} />
          </div>
        </div>
      </Collapse>
    </div>
  );
});
