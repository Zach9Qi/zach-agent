import { Check, ChevronDown, Star } from "lucide-react";

import { cn } from "@/lib/cn";
import { ModelName } from "@/lib/ui/model-name";
import { ProviderIcon } from "@/lib/ui/provider-icon";
import type { ProviderProfileDto, ReasoningEffort } from "@/types/ipc-provider";

import { formatEffortLabel, REASONING_EFFORT_LABELS } from "./model-switcher-filter";

export interface ModelSwitcherRowProps {
  profile: ProviderProfileDto;
  model: string;
  selected: boolean;
  isFavorite: boolean;
  showProviderMeta?: boolean;
  displayedEffort: ReasoningEffort | null;
  isEffortExpanded: boolean;
  busy: boolean;
  canEditEffort: boolean;
  canToggleFavorite: boolean;
  effortGroupId: string;
  onPick: () => void;
  onToggleFavorite: () => void;
  onToggleEffortPanel: () => void;
  onSelectEffort: (effort: ReasoningEffort | null) => void;
}

export function ModelSwitcherRow({
  profile,
  model,
  selected,
  isFavorite,
  showProviderMeta = false,
  displayedEffort,
  isEffortExpanded,
  busy,
  canEditEffort,
  canToggleFavorite,
  effortGroupId,
  onPick,
  onToggleFavorite,
  onToggleEffortPanel,
  onSelectEffort,
}: ModelSwitcherRowProps) {
  const effortLabel = formatEffortLabel(displayedEffort);
  const effortOptions: Array<{
    key: string;
    value: ReasoningEffort | null;
    label: string;
  }> = [
    { key: "default", value: null, label: "默认" },
    ...profile.supportedReasoningEfforts.map((effort) => ({
      key: effort,
      value: effort,
      label: REASONING_EFFORT_LABELS[effort],
    })),
  ];

  return (
    <li className="space-y-1">
      <div
        className={cn(
          "group/row relative isolate flex items-center rounded-sm transition-colors duration-140 ease-apple",
          selected ? "bg-fill-selected" : !busy && "hover:bg-fill-hover",
        )}
      >
        <button
          type="button"
          disabled={busy}
          onClick={onPick}
          className={cn(
            "flex min-w-0 flex-1 items-center gap-2 rounded-sm pr-1.5 pl-2 text-left transition-colors duration-140 ease-apple focus-visible:outline-none disabled:opacity-50",
            showProviderMeta ? "py-1.5" : "py-1.5",
            "after:absolute after:inset-0 after:rounded-sm",
            "focus-visible:after:ring-2 focus-visible:after:ring-inset focus-visible:after:ring-accent",
          )}
        >
          <span className="flex size-3.5 shrink-0 items-center justify-center">
            {selected && <Check size={14} strokeWidth={1.8} aria-hidden className="text-fg" />}
          </span>
          <span className="min-w-0 flex-1">
            <ModelName model={model} selected={selected} className="block" />
            {showProviderMeta && (
              <span className="mt-0.5 flex items-center gap-1.5 text-meta text-fg-secondary">
                <ProviderIcon preset={profile.preset} size={11} />
                <span className="truncate">{profile.name}</span>
                {!profile.apiKeyConfigured && (
                  <span className="shrink-0 text-warning">· 未配密钥</span>
                )}
              </span>
            )}
          </span>
        </button>

        <div className="relative z-10 flex shrink-0 items-center gap-0.5 pr-1">
          <button
            type="button"
            aria-label={`设置 ${model} 推理强度：${effortLabel}`}
            aria-expanded={isEffortExpanded}
            aria-controls={isEffortExpanded ? effortGroupId : undefined}
            disabled={busy || !canEditEffort}
            onClick={onToggleEffortPanel}
            className={cn(
              "inline-flex h-6 shrink-0 items-center gap-1 rounded-xs px-1.5 text-meta transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:opacity-50",
              isEffortExpanded
                ? "bg-fill-active font-medium text-fg"
                : displayedEffort !== null
                  ? "font-medium text-fg hover:bg-fill-hover"
                  : "text-fg-secondary hover:bg-fill-hover hover:text-fg",
            )}
          >
            <span>{effortLabel}</span>
            <ChevronDown
              size={12}
              strokeWidth={1.6}
              aria-hidden
              className={cn(
                "transition-transform duration-140 ease-apple",
                isEffortExpanded && "rotate-180",
              )}
            />
          </button>

          <button
            type="button"
            aria-label={isFavorite ? `取消收藏 ${model}` : `收藏 ${model}`}
            aria-pressed={isFavorite}
            title={isFavorite ? "取消收藏" : "收藏模型"}
            disabled={busy || !canToggleFavorite}
            onClick={onToggleFavorite}
            className={cn(
              "inline-flex size-6 shrink-0 items-center justify-center rounded-xs transition-all duration-140 ease-apple hover:bg-fill-hover focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:opacity-50",
              isFavorite
                ? "text-fg opacity-100"
                : "text-fg-secondary opacity-50 hover:text-fg hover:opacity-100 group-hover/row:opacity-100 group-focus-within/row:opacity-100 focus-visible:opacity-100",
            )}
          >
            <Star
              size={13}
              strokeWidth={1.6}
              aria-hidden
              className={isFavorite ? "fill-current" : undefined}
            />
          </button>
        </div>
      </div>

      {isEffortExpanded && (
        <div
          id={effortGroupId}
          role="radiogroup"
          aria-label={`${model} 推理强度`}
          className="flex flex-wrap items-center gap-1 rounded-sm bg-surface-subtle px-1.5 py-1"
        >
          {effortOptions.map((option) => {
            const checked = displayedEffort === option.value;
            return (
              <button
                key={option.key}
                type="button"
                role="radio"
                aria-checked={checked}
                disabled={busy}
                onClick={() => onSelectEffort(option.value)}
                className={cn(
                  "h-6 rounded-xs px-2 text-meta transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:opacity-50",
                  checked
                    ? "bg-ink font-medium text-on-ink"
                    : "text-fg-secondary hover:bg-fill-hover hover:text-fg",
                )}
              >
                {option.label}
              </button>
            );
          })}
        </div>
      )}
    </li>
  );
}
