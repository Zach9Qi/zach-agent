import { Pencil, RefreshCw, Trash2 } from "lucide-react";

import { Button } from "@/lib/ui/button";
import {
  formatContextWindowCompact,
  formatMetadataSourceLabel,
  formatModelMetaTooltip,
  formatModelPricingCompact,
  getDistinctModelDisplayName,
} from "@/shared/model-metadata";
import { ProviderIconTile } from "@/shared/provider-icon";
import { combineModels } from "@/shared/provider-models";
import type { ProviderProfileDto } from "@/types/ipc-provider";

import { formatCustomHost } from "./provider-profile-draft";

export interface ProviderPlazaCardProps {
  profile: ProviderProfileDto;
  isCurrent: boolean;
  activeModel: string | null;
  configReady: boolean;
  refreshing: boolean;
  onRefresh: () => void;
  onEdit: () => void;
  onDelete: () => void;
}

export function ProviderPlazaCard({
  profile,
  isCurrent,
  activeModel,
  configReady,
  refreshing,
  onRefresh,
  onEdit,
  onDelete,
}: ProviderPlazaCardProps) {
  const models = combineModels(profile.syncedModels, profile.customModels);
  const soleModelId = models.length === 1 ? models[0]?.id : undefined;
  const featuredModel =
    isCurrent && activeModel
      ? activeModel
      : soleModelId && profile.resolvedModels[soleModelId]
        ? soleModelId
        : null;
  const featuredMeta = featuredModel ? profile.resolvedModels[featuredModel] : undefined;
  const distinctDisplayName = featuredModel
    ? getDistinctModelDisplayName(featuredModel, featuredMeta?.displayName)
    : null;
  const featuredTooltip =
    featuredModel && featuredMeta ? formatModelMetaTooltip(featuredModel, featuredMeta) : undefined;
  const compactPricing = featuredMeta ? formatModelPricingCompact(featuredMeta.pricing) : null;

  const summaryParts: string[] = [`${models.length} 个模型`];
  if (profile.preset === "custom" && profile.baseUrl) {
    summaryParts.push(formatCustomHost(profile.baseUrl));
  }

  return (
    <article
      aria-label={profile.name}
      data-provider-card={profile.id}
      className="rounded-md bg-surface-raised shadow-card"
    >
      <div className="flex items-center gap-3 py-3 pr-2.5 pl-3.5">
        <ProviderIconTile preset={profile.preset} />
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-1.5">
            <span className="truncate text-ui font-semibold text-fg">{profile.name}</span>
            {isCurrent && (
              <span className="rounded-xs bg-accent-soft px-1.5 py-0.5 text-meta leading-none font-medium text-accent">
                使用中
              </span>
            )}
            {!profile.apiKeyConfigured && (
              <span className="text-meta text-warning">未配密钥</span>
            )}
          </div>
          {featuredModel && (
            <p
              title={featuredTooltip || featuredModel}
              className="mt-0.5 truncate text-meta text-fg-secondary tabular-nums"
            >
              {distinctDisplayName ? (
                <>
                  <span className="font-medium text-fg">{distinctDisplayName}</span>{" "}
                  <span>({featuredModel})</span>
                </>
              ) : (
                featuredModel
              )}
            </p>
          )}
          <div className="mt-0.5 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-meta text-fg-secondary tabular-nums">
            {featuredMeta && (
              <span title={featuredTooltip} className="inline-flex shrink-0 items-center gap-1.5">
                <span
                  className={
                    featuredMeta.contextWindowSource === "override"
                      ? "font-medium text-fg"
                      : undefined
                  }
                >
                  {formatContextWindowCompact(featuredMeta.contextWindow)}{" "}
                  {formatMetadataSourceLabel(featuredMeta.contextWindowSource)}
                </span>
                {compactPricing && (
                  <>
                    <span aria-hidden>·</span>
                    <span
                      className={
                        featuredMeta.pricingSource === "override"
                          ? "font-medium text-fg"
                          : undefined
                      }
                    >
                      {compactPricing}
                    </span>
                  </>
                )}
              </span>
            )}
            <span className="min-w-0 truncate">{summaryParts.join(" · ")}</span>
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-0.5">
          {profile.supportsModelListing && (
            <Button
              variant="plain"
              size="icon-md"
              aria-label={`刷新 ${profile.name} 模型列表`}
              title={refreshing ? "正在刷新模型…" : "刷新模型列表"}
              className="text-fg-secondary hover:text-fg"
              disabled={!configReady || refreshing}
              onClick={onRefresh}
            >
              <RefreshCw
                size={14}
                strokeWidth={1.6}
                aria-hidden
                className={refreshing ? "animate-breathe" : undefined}
              />
            </Button>
          )}
          <Button
            variant="plain"
            size="icon-md"
            aria-label={`编辑 ${profile.name}`}
            title="编辑配置"
            className="text-fg-secondary hover:text-fg"
            disabled={!configReady}
            onClick={onEdit}
          >
            <Pencil size={14} strokeWidth={1.6} aria-hidden />
          </Button>
          <Button
            variant="plain"
            size="icon-md"
            aria-label={`删除 ${profile.name}`}
            title="删除服务商"
            className="text-fg-secondary hover:text-danger"
            disabled={!configReady}
            onClick={onDelete}
          >
            <Trash2 size={14} strokeWidth={1.6} aria-hidden />
          </Button>
        </div>
      </div>
    </article>
  );
}
