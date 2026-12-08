import { Clock, Star } from "lucide-react";
import type { RefObject } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import { ProviderIcon } from "@/lib/ui/provider-icon";
import { SearchField } from "@/lib/ui/search-field";
import type { ProviderProfileDto, ReasoningEffort } from "@/types/ipc-provider";

import {
  FAVORITES_TAB,
  modelRefKey,
  profileAvailableModels,
  RECENT_TAB,
  type FilteredProviderGroup,
} from "./model-switcher-filter";
import { ModelSwitcherRow } from "./ModelSwitcherRow";

export interface ModelSwitcherSidebarProps {
  effectiveTab: string;
  favoriteCount: number;
  recentCount: number;
  providerQuery: string;
  filteredProviders: readonly ProviderProfileDto[];
  providerSearchRef: RefObject<HTMLInputElement | null>;
  onSelectTab: (tab: string) => void;
  onProviderQueryChange: (next: string) => void;
}

export function ModelSwitcherSidebar({
  effectiveTab,
  favoriteCount,
  recentCount,
  providerQuery,
  filteredProviders,
  providerSearchRef,
  onSelectTab,
  onProviderQueryChange,
}: ModelSwitcherSidebarProps) {
  return (
    <nav
      aria-label="模型分类与服务商"
      className="flex w-[200px] shrink-0 flex-col border-r border-hairline bg-surface-subtle"
    >
      <div className="shrink-0 space-y-0.5 border-b border-hairline p-1.5">
        <button
          type="button"
          aria-pressed={effectiveTab === FAVORITES_TAB}
          onClick={() => onSelectTab(FAVORITES_TAB)}
          className={cn(
            "flex h-7 w-full items-center justify-between gap-2 rounded-sm px-2 text-left text-ui transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none",
            effectiveTab === FAVORITES_TAB
              ? "bg-fill-selected font-medium text-fg"
              : "text-fg-secondary hover:bg-fill-hover hover:text-fg",
          )}
        >
          <span className="flex min-w-0 items-center gap-2">
            <Star
              size={14}
              strokeWidth={1.6}
              aria-hidden
              className={cn("shrink-0", effectiveTab === FAVORITES_TAB && "fill-current")}
            />
            <span className="truncate">收藏</span>
          </span>
          <span className="shrink-0 text-meta text-fg-secondary tabular-nums">
            {favoriteCount}个
          </span>
        </button>

        <button
          type="button"
          aria-pressed={effectiveTab === RECENT_TAB}
          onClick={() => onSelectTab(RECENT_TAB)}
          className={cn(
            "flex h-7 w-full items-center justify-between gap-2 rounded-sm px-2 text-left text-ui transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none",
            effectiveTab === RECENT_TAB
              ? "bg-fill-selected font-medium text-fg"
              : "text-fg-secondary hover:bg-fill-hover hover:text-fg",
          )}
        >
          <span className="flex min-w-0 items-center gap-2">
            <Clock size={14} strokeWidth={1.6} aria-hidden className="shrink-0" />
            <span className="truncate">最近使用</span>
          </span>
          <span className="shrink-0 text-meta text-fg-secondary tabular-nums">
            {recentCount}个
          </span>
        </button>
      </div>

      <div className="shrink-0 px-1.5 pt-1.5 pb-1">
        <SearchField
          inputRef={providerSearchRef}
          value={providerQuery}
          onValueChange={onProviderQueryChange}
          aria-label="搜索服务商"
          clearLabel="清空服务商搜索"
          placeholder="搜索服务商…"
          size="sm"
          surface="canvas"
          preventEnterSubmit
        />
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto px-1.5 pb-1.5">
        {filteredProviders.length === 0 ? (
          <div className="flex h-full flex-col items-center justify-center gap-1.5 px-2 text-center">
            <span className="text-meta text-fg-secondary">无匹配服务商</span>
            <Button variant="plain" size="xs" onClick={() => onProviderQueryChange("")}>
              清空筛选
            </Button>
          </div>
        ) : (
          <div className="space-y-0.5">
            {filteredProviders.map((profile) => {
              const isSelected = effectiveTab === profile.id;
              const modelCount = profileAvailableModels(profile).length;

              return (
                <button
                  key={profile.id}
                  type="button"
                  aria-pressed={isSelected}
                  title={profile.name}
                  onClick={() => onSelectTab(profile.id)}
                  className={cn(
                    "group/prov flex h-7 w-full items-center justify-between gap-2 rounded-sm px-2 text-left transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none",
                    isSelected
                      ? "bg-fill-selected text-fg"
                      : "text-fg-secondary hover:bg-fill-hover hover:text-fg",
                  )}
                >
                  <span className="flex min-w-0 flex-1 items-center gap-2">
                    <ProviderIcon preset={profile.preset} size={14} className="shrink-0" />
                    <span
                      className={cn(
                        "truncate text-ui",
                        isSelected
                          ? "font-medium text-fg"
                          : "text-fg-secondary group-hover/prov:text-fg",
                      )}
                    >
                      {profile.name}
                    </span>
                  </span>

                  <span className="shrink-0 text-meta text-fg-secondary tabular-nums">
                    {modelCount}个
                  </span>
                </button>
              );
            })}
          </div>
        )}
      </div>
    </nav>
  );
}

export interface ModelSwitcherGlobalResultsProps {
  dialogId: string;
  trimmedQuery: string;
  groups: readonly FilteredProviderGroup[];
  totalMatches: number;
  activeProfileId: string | null;
  activeModel: string | null;
  expandedRowKey: string | null;
  busy: boolean;
  canEditEffort: boolean;
  canToggleFavorite: boolean;
  resolveDisplayedFavorite: (rowKey: string) => boolean;
  resolveDisplayedEffort: (
    profile: ProviderProfileDto,
    model: string,
    rowKey: string,
  ) => ReasoningEffort | null;
  onClearSearch: () => void;
  onPick: (profileId: string, model: string) => void;
  onToggleFavorite: (profile: ProviderProfileDto, model: string) => void;
  onToggleEffortPanel: (rowKey: string) => void;
  onSelectEffort: (
    profile: ProviderProfileDto,
    model: string,
    effort: ReasoningEffort | null,
  ) => void;
}

export function ModelSwitcherGlobalResults({
  dialogId,
  trimmedQuery,
  groups,
  totalMatches,
  activeProfileId,
  activeModel,
  expandedRowKey,
  busy,
  canEditEffort,
  canToggleFavorite,
  resolveDisplayedFavorite,
  resolveDisplayedEffort,
  onClearSearch,
  onPick,
  onToggleFavorite,
  onToggleEffortPanel,
  onSelectEffort,
}: ModelSwitcherGlobalResultsProps) {
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex shrink-0 items-center justify-between gap-2 border-b border-hairline bg-surface-subtle px-3 py-1.5">
        <span className="text-meta font-medium text-fg-secondary">全局搜索结果</span>
        <span className="text-meta text-fg-secondary tabular-nums">
          {totalMatches} 个模型 · {groups.length} 个服务商
        </span>
      </div>

      {groups.length === 0 ? (
        <div className="flex flex-1 flex-col items-center justify-center gap-2 px-4 text-center">
          <span className="max-w-full text-ui text-fg-secondary break-all">
            未找到匹配“{trimmedQuery}”的模型
          </span>
          <Button variant="plain" size="xs" onClick={onClearSearch}>
            清空筛选
          </Button>
        </div>
      ) : (
        <div className="min-h-0 flex-1 space-y-3 overflow-y-auto px-2 py-2">
          {groups.map(({ profile, allModels, visibleModels }) => (
            <section key={profile.id} className="space-y-1">
              <div className="flex items-center justify-between gap-2 px-2">
                <span className="flex min-w-0 items-center gap-1.5">
                  <ProviderIcon preset={profile.preset} size={14} />
                  <span className="truncate text-meta font-semibold text-fg">{profile.name}</span>
                  {!profile.apiKeyConfigured && (
                    <span className="shrink-0 text-meta text-warning">未配密钥</span>
                  )}
                </span>
                <span className="shrink-0 text-meta text-fg-secondary tabular-nums">
                  {visibleModels.length}/{allModels.length}
                </span>
              </div>

              {visibleModels.length === 0 ? (
                <p className="px-7 py-1 text-meta text-fg-secondary">暂无可用模型</p>
              ) : (
                <ul className="space-y-0.5">
                  {visibleModels.map((model, index) => {
                    const rowKey = modelRefKey(profile.id, model);
                    return (
                      <ModelSwitcherRow
                        key={rowKey}
                        profile={profile}
                        model={model}
                        selected={profile.id === activeProfileId && model === activeModel}
                        isFavorite={resolveDisplayedFavorite(rowKey)}
                        displayedEffort={resolveDisplayedEffort(profile, model, rowKey)}
                        isEffortExpanded={expandedRowKey === rowKey}
                        busy={busy}
                        canEditEffort={canEditEffort}
                        canToggleFavorite={canToggleFavorite}
                        effortGroupId={`${dialogId}-global-${profile.id}-${index}`}
                        onPick={() => onPick(profile.id, model)}
                        onToggleFavorite={() => onToggleFavorite(profile, model)}
                        onToggleEffortPanel={() => onToggleEffortPanel(rowKey)}
                        onSelectEffort={(effort) => onSelectEffort(profile, model, effort)}
                      />
                    );
                  })}
                </ul>
              )}
            </section>
          ))}
        </div>
      )}
    </div>
  );
}
