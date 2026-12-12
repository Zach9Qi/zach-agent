import { useRef, type KeyboardEvent } from "react";

import { cn } from "@/lib/cn";
import { findEdgeEnabledIndex, findNextEnabledIndex } from "@/lib/ui/option-navigation";
import type { RememberOption } from "@/types/ipc-common";

import { stripInlineBackticks } from "./approval-format";
import { InlineCodeText } from "./InlineCodeText";

export interface RememberOptionsSelectorProps {
  options: readonly RememberOption[];
  selectedOptionId: string;
  rememberDescId: string;
  submitting: boolean;
  onSelect: (optionId: string) => void;
}

/**
 * 审批卡记住规则选择器：
 * - 单条规则仅渲染一行语义标签并作为 aria-describedby 目标；
 * - 多条规则提供支持方向键/Home/End 漫游与 roving tabIndex 的 radiogroup，
 *   并用独立 sr-only 节点绑定 rememberDescId，确保辅助技术仅播报当前选中规则。
 */
export function RememberOptionsSelector({
  options,
  selectedOptionId,
  rememberDescId,
  submitting,
  onSelect,
}: RememberOptionsSelectorProps) {
  const optionRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const activeOption = options.find((opt) => opt.optionId === selectedOptionId) ?? options[0];
  if (!activeOption) return null;

  if (options.length === 1) {
    return (
      <div
        id={rememberDescId}
        data-approval-remember-label
        className="mt-2.5 flex flex-wrap items-center gap-1 text-meta text-fg-secondary"
      >
        <span>记住授权：</span>
        <span>
          <InlineCodeText text={activeOption.label} />
        </span>
      </div>
    );
  }

  function handleOptionKeyDown(index: number, event: KeyboardEvent<HTMLButtonElement>) {
    if (submitting) return;
    const navItems = options.map(() => ({ disabled: false }));
    let targetIndex = -1;
    if (event.key === "ArrowRight" || event.key === "ArrowDown") {
      targetIndex = findNextEnabledIndex(navItems, index, 1);
    } else if (event.key === "ArrowLeft" || event.key === "ArrowUp") {
      targetIndex = findNextEnabledIndex(navItems, index, -1);
    } else if (event.key === "Home") {
      targetIndex = findEdgeEnabledIndex(navItems, true);
    } else if (event.key === "End") {
      targetIndex = findEdgeEnabledIndex(navItems, false);
    }
    if (targetIndex < 0) return;
    const targetOption = options[targetIndex];
    if (!targetOption) return;
    event.preventDefault();
    onSelect(targetOption.optionId);
    optionRefs.current[targetIndex]?.focus();
  }

  return (
    <div className="mt-2.5">
      <span id={rememberDescId} className="sr-only">
        当前记住授权规则：{stripInlineBackticks(activeOption.label)}
      </span>
      <div
        data-approval-remember-options
        role="radiogroup"
        aria-label="选择要记住的授权规则"
        className="flex flex-wrap items-center gap-1.5"
      >
        <span className="text-meta text-fg-secondary">记住授权：</span>
        {options.map((option, index) => {
          const selected = option.optionId === activeOption.optionId;
          return (
            <button
              key={option.optionId}
              ref={(node) => {
                optionRefs.current[index] = node;
              }}
              type="button"
              role="radio"
              aria-checked={selected}
              tabIndex={selected ? 0 : -1}
              disabled={submitting}
              onClick={() => onSelect(option.optionId)}
              onKeyDown={(event) => handleOptionKeyDown(index, event)}
              className={cn(
                "inline-flex items-center rounded-xs px-2 py-0.5 text-meta transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:opacity-50",
                selected
                  ? "bg-fill-selected font-medium text-fg"
                  : "bg-surface-subtle text-fg-secondary hover:bg-fill-hover hover:text-fg",
              )}
            >
              <InlineCodeText text={option.label} />
            </button>
          );
        })}
      </div>
    </div>
  );
}
