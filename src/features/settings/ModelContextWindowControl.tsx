import { SlidersHorizontal } from "lucide-react";
import { useEffect, useId, useRef, type Ref } from "react";

import { Button } from "@/lib/ui/button";
import { TextField } from "@/lib/ui/text-field";

import { formatContextWindowCompact, formatExactTokenCount } from "./model-context-window";
import { parseModelContextWindowInput } from "./provider-profile-draft";

export interface ModelContextWindowButtonProps {
  buttonRef?: Ref<HTMLButtonElement>;
  modelId: string;
  rawValue: string;
  expanded: boolean;
  disabled: boolean;
  onToggle: () => void;
}

export function ModelContextWindowButton({
  buttonRef,
  modelId,
  rawValue,
  expanded,
  disabled,
  onToggle,
}: ModelContextWindowButtonProps) {
  const parsed = parseModelContextWindowInput(rawValue);
  const state = !parsed.ok
    ? {
        label: "窗口无效",
        ariaLabel: `设置模型 ${modelId} 上下文窗口（输入无效）`,
        title: parsed.message,
        className: "h-7 shrink-0 gap-1 px-2 text-meta text-danger hover:text-danger",
        iconClass: undefined,
      }
    : parsed.value !== null
      ? (() => {
          const compact = formatContextWindowCompact(parsed.value);
          return {
            label: compact,
            ariaLabel: `设置模型 ${modelId} 上下文窗口（当前 ${compact}）`,
            title: `上下文窗口：${formatExactTokenCount(parsed.value)} tokens`,
            className: "h-7 shrink-0 gap-1 px-2 text-meta font-medium text-fg tabular-nums",
            iconClass: "text-fg-secondary",
          };
        })()
      : {
          label: "窗口",
          ariaLabel: `设置模型 ${modelId} 上下文窗口`,
          title: "设置上下文窗口覆写",
          className: "h-7 shrink-0 gap-1 px-2 text-meta text-fg-secondary hover:text-fg",
          iconClass: undefined,
        };

  return (
    <Button
      ref={buttonRef}
      variant="plain"
      aria-label={state.ariaLabel}
      aria-expanded={expanded}
      title={state.title}
      className={state.className}
      disabled={disabled}
      onClick={onToggle}
    >
      <SlidersHorizontal size={12} strokeWidth={1.6} aria-hidden className={state.iconClass} />
      <span>{state.label}</span>
    </Button>
  );
}

export interface ModelContextWindowSubRowProps {
  modelId: string;
  rawValue: string;
  revealNonce: number;
  disabled: boolean;
  onChange: (value: string) => void;
  onClose: () => void;
}

export function ModelContextWindowSubRow({
  modelId,
  rawValue,
  revealNonce,
  disabled,
  onChange,
  onClose,
}: ModelContextWindowSubRowProps) {
  const inputId = useId();
  const rowRef = useRef<HTMLDivElement | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const onCloseRef = useRef(onClose);

  useEffect(() => {
    onCloseRef.current = onClose;
  });

  useEffect(() => {
    rowRef.current?.scrollIntoView?.({ block: "nearest" });
    inputRef.current?.focus();
  }, [modelId, revealNonce]);

  useEffect(() => {
    if (disabled) return;
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented || event.isComposing) return;
      if (!(event.target instanceof Node) || !rowRef.current?.contains(event.target)) return;
      event.preventDefault();
      event.stopPropagation();
      onCloseRef.current();
    };
    window.addEventListener("keydown", handleKeyDown, true);
    return () => window.removeEventListener("keydown", handleKeyDown, true);
  }, [disabled]);

  return (
    <div
      ref={rowRef}
      className="flex flex-wrap items-center gap-2 border-t border-hairline bg-surface-subtle px-3 py-2 pl-8"
    >
      <label htmlFor={inputId} className="shrink-0 text-meta text-fg-secondary">
        上下文窗口
      </label>
      <div className="flex min-w-0 flex-1 items-center gap-1.5">
        <TextField
          ref={inputRef}
          id={inputId}
          width="fill"
          inputMode="numeric"
          value={rawValue}
          disabled={disabled}
          onChange={(event) => onChange(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter" && !event.nativeEvent.isComposing) {
              event.preventDefault();
              onClose();
            }
          }}
          placeholder="留空默认（1024–10000000）"
        />
        <span className="shrink-0 text-meta text-fg-secondary select-none" aria-hidden>
          tokens
        </span>
      </div>
      <div className="flex shrink-0 items-center gap-1">
        {rawValue !== "" && (
          <Button
            variant="plain"
            size="sm"
            disabled={disabled}
            onClick={() => {
              onChange("");
              inputRef.current?.focus();
            }}
          >
            恢复默认
          </Button>
        )}
        <Button variant="outline" size="sm" disabled={disabled} onClick={onClose}>
          完成
        </Button>
      </div>
    </div>
  );
}
