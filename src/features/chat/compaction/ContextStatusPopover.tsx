import ChevronRight from "~icons/lucide/chevron-right";
import FileText from "~icons/lucide/file-text";
import Layers from "~icons/lucide/layers";
import X from "~icons/lucide/x";
import { useId, useLayoutEffect, useRef, useState } from "react";

import { Button } from "@/lib/ui/button";
import { useDismissibleLayer } from "@/lib/ui/use-dismissible-layer";
import type { ContextStatusDto } from "@/types/ipc-chat";
import type {
  EffectivePromptPreviewDto,
  GetEffectivePromptPreviewInput,
} from "@/types/ipc-prompts";

import {
  computeAvailablePopoverHeightAbove,
  computePopoverHorizontalBounds,
  observePopoverBounds,
} from "../composer/popover-bounds";
import type { PromptPreviewTarget } from "../state/preset-helpers";
import { formatTokenCount } from "../timeline/step-format";

import {
  buildContextBreakdownItems,
  computeContextUsageBar,
  formatContextUsagePercent,
  resolveContextPressureLevel,
  type ContextPressureLevel,
} from "./compaction-helpers";
import { EffectivePromptDialog } from "./EffectivePromptDialog";

const MAX_POPOVER_HEIGHT = 440;
const MIN_POPOVER_HEIGHT = 180;
const CONTEXT_POPOVER_PREFERRED_WIDTH = 288;

export interface ContextStatusPopoverProps {
  status: ContextStatusDto;
  active?: boolean;
  isDesktop?: boolean;
  previewTarget?: PromptPreviewTarget;
  loadPromptPreview?: (input: GetEffectivePromptPreviewInput) => Promise<EffectivePromptPreviewDto>;
}

const VALUE_TONE_CLASS: Record<ContextPressureLevel, string> = {
  normal: "font-medium text-fg",
  warning: "font-medium text-warning",
  critical: "font-medium text-danger",
};

const BAR_PRIMARY_CLASS: Record<ContextPressureLevel, string> = {
  normal: "bg-accent",
  warning: "bg-warning",
  critical: "bg-danger",
};

/**
 * 输入舱下方会话指标带中的「上下文」交互微项与向上弹出的只读上下文占用与六模块估算浮层（T-085 / T-120 / T-127 / ADR-0025）。
 */
function ContextStatusPopoverContent({
  status,
  active = true,
  isDesktop = true,
  previewTarget,
  loadPromptPreview,
}: ContextStatusPopoverProps) {
  const [open, setOpen] = useState(false);
  const [promptDialogOpen, setPromptDialogOpen] = useState(false);
  const effectiveOpen = open && active;
  const effectivePromptDialogOpen = promptDialogOpen && active;
  const containerRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const dialogRef = useRef<HTMLDivElement>(null);
  const dialogId = useId();
  const titleId = useId();

  useLayoutEffect(() => {
    const dialog = dialogRef.current;
    if (!effectiveOpen || !dialog) return;
    const update = () => {
      const maxHeight = computeAvailablePopoverHeightAbove(
        triggerRef.current,
        MIN_POPOVER_HEIGHT,
        MAX_POPOVER_HEIGHT,
      );
      dialog.style.maxHeight = maxHeight !== null ? `${maxHeight}px` : "";
      const horiz = computePopoverHorizontalBounds(
        containerRef.current,
        CONTEXT_POPOVER_PREFERRED_WIDTH,
        { align: "center" },
      );
      if (horiz !== null) {
        dialog.style.width = `${horiz.width}px`;
        dialog.style.left = `${horiz.left}px`;
        dialog.style.transform = "none";
      } else {
        dialog.style.width = "";
        dialog.style.left = "";
        dialog.style.transform = "";
      }
    };
    const cleanup = observePopoverBounds(containerRef.current, update);
    return () => {
      cleanup();
      dialog.style.maxHeight = "";
      dialog.style.width = "";
      dialog.style.left = "";
      dialog.style.transform = "";
    };
  }, [effectiveOpen]);

  useDismissibleLayer({
    open: effectiveOpen,
    refs: [containerRef],
    onDismiss: (reason) => {
      setOpen(false);
      if (reason === "escape") {
        triggerRef.current?.focus();
      }
    },
  });

  const windowKnown = status.windowTokensKnown && status.windowTokens > 0;
  const usedLabel = formatTokenCount(status.usedTokens);
  const windowLabel = windowKnown ? formatTokenCount(status.windowTokens) : "";
  const percentLabel = windowKnown ? formatContextUsagePercent(status) : "";
  const pressure: ContextPressureLevel = windowKnown
    ? resolveContextPressureLevel(status)
    : "normal";
  const usageBar = windowKnown ? computeContextUsageBar(status) : null;
  const breakdownItems = buildContextBreakdownItems(status);
  const summaryTitle = windowKnown
    ? `上下文占用 ${usedLabel} / ${windowLabel} tokens`
    : `上下文已用 ${usedLabel} tokens（当前模型未对齐上下文窗口上限）`;

  return (
    <div ref={containerRef} className="relative inline-flex items-center">
      <button
        ref={triggerRef}
        type="button"
        data-session-context
        aria-expanded={effectiveOpen}
        aria-controls={effectiveOpen ? dialogId : undefined}
        aria-haspopup="dialog"
        title={summaryTitle}
        onClick={() => {
          if (!active) return;
          setOpen((prev) => !prev);
        }}
        className="inline-flex items-center gap-1 rounded-xs px-1 -mx-1 py-0.5 text-meta text-fg-secondary transition-colors duration-140 ease-apple hover:bg-fill-hover hover:text-fg focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
      >
        <Layers size={12} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
        <span>
          上下文{" "}
          <span className={VALUE_TONE_CLASS[pressure]}>
            {windowKnown ? percentLabel : usedLabel}
          </span>
        </span>
      </button>

      {effectiveOpen && (
        <div
          ref={dialogRef}
          id={dialogId}
          role="dialog"
          aria-labelledby={titleId}
          className="absolute bottom-full left-1/2 z-20 mb-2 flex w-[288px] max-w-[calc(100vw-3rem)] -translate-x-1/2 flex-col overflow-y-auto rounded-md bg-surface-raised p-3 text-left text-ui text-fg shadow-popover select-text"
        >
          <div className="flex items-center justify-between gap-2">
            <h2 id={titleId} className="text-ui font-medium text-fg">
              上下文占用
            </h2>
            <Button
              aria-label="关闭上下文面板"
              title="关闭"
              size="icon-sm"
              onClick={() => {
                setOpen(false);
                triggerRef.current?.focus();
              }}
            >
              <X size={13} strokeWidth={1.6} aria-hidden />
            </Button>
          </div>

          {windowKnown && usageBar ? (
            <>
              <div className="mt-2.5 flex items-baseline justify-between gap-2 text-meta tabular-nums">
                <span className={VALUE_TONE_CLASS[pressure]}>
                  {usedLabel} / {windowLabel}
                </span>
                <span className="text-fg-secondary">{percentLabel}</span>
              </div>

              <div className="relative mt-1.5 py-0.5">
                <div className="flex h-2 w-full overflow-hidden rounded-full bg-control-track">
                  {usageBar.usedPercent > 0 && (
                    <span
                      aria-hidden
                      className={`h-full ${BAR_PRIMARY_CLASS[pressure]}`}
                      style={{ width: `${usageBar.usedPercent}%` }}
                    />
                  )}
                </div>
                {usageBar.thresholdPercent !== null && (
                  <span
                    aria-hidden
                    title={`自动压缩阈值：${formatTokenCount(status.autoCompactThresholdTokens)} tokens（${usageBar.thresholdPercent}%）`}
                    className="pointer-events-none absolute top-0 bottom-0 w-0.5 -translate-x-1/2 bg-fg"
                    style={{ left: `${usageBar.thresholdPercent}%` }}
                  />
                )}
              </div>

              {status.autoCompactThresholdTokens > 0 && (
                <dl className="mt-2 text-meta tabular-nums">
                  <div className="flex items-center justify-between gap-2 text-fg-secondary">
                    <dt>自动压缩阈值</dt>
                    <dd>{formatTokenCount(status.autoCompactThresholdTokens)}</dd>
                  </div>
                </dl>
              )}
            </>
          ) : (
            <>
              <div className="mt-2.5 flex items-baseline justify-between gap-2 text-meta tabular-nums">
                <span className="text-fg-secondary">已用上下文</span>
                <span className="font-medium text-fg">{usedLabel} tokens</span>
              </div>
              <p className="mt-1.5 text-meta text-fg-secondary">
                当前模型未对齐上下文窗口上限，可在设置中为模型覆写上下文窗口。
              </p>
            </>
          )}

          {breakdownItems.length > 0 && (
            <div data-context-breakdown className="mt-2.5 border-t border-hairline pt-2">
              <div className="flex items-baseline justify-between gap-2 text-meta text-fg-secondary">
                <span>模块构成</span>
                <span>估算占比</span>
              </div>
              <ul className="mt-1.5 space-y-2 text-meta tabular-nums">
                {breakdownItems.map((item) => (
                  <li key={item.key} data-context-breakdown-item={item.key}>
                    <div className="flex items-baseline justify-between gap-2">
                      <span className="text-fg-secondary">{item.label}</span>
                      <span className="flex items-baseline gap-1.5">
                        <span className="font-medium text-fg">{formatTokenCount(item.tokens)}</span>
                        <span className="min-w-9 text-right text-fg-secondary">
                          {item.shareLabel}
                        </span>
                      </span>
                    </div>
                    <div
                      aria-hidden
                      className="mt-1 h-1 w-full overflow-hidden rounded-full bg-control-track"
                    >
                      <div
                        className="h-full rounded-full bg-fg-secondary"
                        style={{ width: `${item.sharePercent}%` }}
                      />
                    </div>
                  </li>
                ))}
              </ul>
            </div>
          )}

          {(status.appliedMicroPrune || status.appliedHardTruncate) && (
            <div className="mt-2 space-y-0.5 text-meta">
              {status.appliedMicroPrune && (
                <p className="text-fg-secondary">已对超长工具输出启用头尾软保护</p>
              )}
              {status.appliedHardTruncate && (
                <p className="text-danger">上下文超出预算，已触发兜底裁剪</p>
              )}
            </div>
          )}

          <div className="mt-2.5 space-y-1.5 border-t border-hairline pt-2">
            <Button
              variant="plain"
              size="sm"
              className="w-full justify-between px-2 text-fg"
              onClick={() => {
                triggerRef.current?.focus();
                setOpen(false);
                setPromptDialogOpen(true);
              }}
            >
              <span className="inline-flex items-center gap-1.5">
                <FileText
                  size={13}
                  strokeWidth={1.6}
                  aria-hidden
                  className="shrink-0 text-fg-secondary"
                />
                <span>查看生效提示词与诊断</span>
              </span>
              <ChevronRight
                size={13}
                strokeWidth={1.6}
                aria-hidden
                className="shrink-0 text-fg-secondary"
              />
            </Button>
            <p className="text-meta text-fg-secondary">
              输入 <code className="font-mono text-fg">/compact</code> 可手动压缩上下文
            </p>
          </div>
        </div>
      )}

      {effectivePromptDialogOpen && (
        <EffectivePromptDialog
          open
          isDesktop={isDesktop}
          {...(previewTarget !== undefined ? { previewTarget } : {})}
          {...(loadPromptPreview ? { loadPreview: loadPromptPreview } : {})}
          onClose={() => setPromptDialogOpen(false)}
        />
      )}
    </div>
  );
}

// 通过 active 键边界在切离对话页时干净重置内部浮层状态，避免 render 期同步 setState 及返回后意外弹回（T-104/T-116）。
export function ContextStatusPopover(props: ContextStatusPopoverProps) {
  const active = props.active ?? true;
  return (
    <ContextStatusPopoverContent
      key={active ? "active" : "inactive"}
      {...props}
      active={active}
    />
  );
}
