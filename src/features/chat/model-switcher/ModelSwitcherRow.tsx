import Check from "~icons/lucide/check";
import Eye from "~icons/lucide/eye";
import Star from "~icons/lucide/star";
import { useId } from "react";

import { cn } from "@/lib/cn";
import {
  formatContextWindowCompact,
  formatModelMetaTooltip,
} from "@/shared/model-metadata";
import { ModelName } from "@/shared/model-name";
import { ProviderIcon } from "@/shared/provider-icon";
import type { ProviderProfileDto } from "@/types/ipc-provider";

export interface ModelSwitcherRowProps {
  profile: ProviderProfileDto;
  model: string;
  selected: boolean;
  isFavorite: boolean;
  showProviderMeta?: boolean;
  busy: boolean;
  canToggleFavorite: boolean;
  onPick: () => void;
  onToggleFavorite: () => void;
}

// 紧凑单行模型条目（与左侧栏 h-7 行高齐平；收藏与最近使用内联展示服务商标识，不再占双行高度）。
export function ModelSwitcherRow({
  profile,
  model,
  selected,
  isFavorite,
  showProviderMeta = false,
  busy,
  canToggleFavorite,
  onPick,
  onToggleFavorite,
}: ModelSwitcherRowProps) {
  const metaId = useId();
  const visionId = useId();
  const resolvedMeta = profile.resolvedModels[model];
  const supportsVision = resolvedMeta?.supportsVision === true;
  const compactContext = resolvedMeta
    ? formatContextWindowCompact(resolvedMeta.contextWindow)
    : null;
  const metaTooltip = resolvedMeta ? formatModelMetaTooltip(resolvedMeta) : undefined;

  return (
    <li>
      <div
        className={cn(
          "group/row relative isolate flex h-7 items-center rounded-sm transition-colors duration-140 ease-apple",
          selected ? "bg-fill-selected" : !busy && "hover:bg-fill-hover",
        )}
      >
        <button
          type="button"
          disabled={busy}
          aria-describedby={
            compactContext ? (supportsVision ? `${visionId} ${metaId}` : metaId) : undefined
          }
          title={metaTooltip}
          onClick={onPick}
          className={cn(
            "flex h-full min-w-0 flex-1 items-center gap-1.5 rounded-sm pr-1 pl-1.5 text-left transition-colors duration-140 ease-apple focus-visible:outline-none disabled:opacity-50",
            "after:absolute after:inset-0 after:rounded-sm",
            "focus-visible:after:ring-2 focus-visible:after:ring-inset focus-visible:after:ring-accent",
          )}
        >
          <span className="flex size-3.5 shrink-0 items-center justify-center">
            {selected && <Check size={13} strokeWidth={1.8} aria-hidden className="text-fg" />}
          </span>
          <ModelName model={model} selected={selected} className="min-w-0 flex-1" />
          {showProviderMeta && (
            <span
              title={profile.apiKeyConfigured ? profile.name : `${profile.name}（未配密钥）`}
              className="flex max-w-[92px] shrink-0 items-center gap-1 text-meta text-fg-secondary"
            >
              <ProviderIcon preset={profile.preset} size={11} className="shrink-0" />
              <span className="truncate">{profile.name}</span>
            </span>
          )}
          {showProviderMeta && !profile.apiKeyConfigured && (
            <span className="shrink-0 text-meta text-warning">未配密钥</span>
          )}
          {compactContext && (
            <span
              aria-hidden="true"
              data-model-meta
              className="inline-flex shrink-0 items-center gap-1.5 text-meta text-fg-secondary"
            >
              {supportsVision && (
                <>
                  <Eye size={12} strokeWidth={1.6} aria-hidden className="shrink-0" />
                  <span id={visionId} className="sr-only">
                    支持视觉
                  </span>
                </>
              )}
              <span
                id={metaId}
                className="min-w-11 text-right font-mono whitespace-nowrap tabular-nums"
              >
                {compactContext}
              </span>
            </span>
          )}
        </button>

        <div className="relative z-10 flex shrink-0 items-center pr-0.5">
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
    </li>
  );
}
