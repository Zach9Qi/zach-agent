import Clock from "~icons/lucide/clock";
import Star from "~icons/lucide/star";
import type { RefObject } from "react";

import { cn } from "@/lib/cn";
import { tokenizeQuery } from "@/lib/search-query";
import { Button } from "@/lib/ui/button";
import { SearchField } from "@/lib/ui/search-field";
import { ProviderIcon } from "@/shared/provider-icon";
import { profileAvailableModels } from "@/shared/provider-models";
import type { ProviderProfileDto } from "@/types/ipc-provider";

import {
  FAVORITES_TAB,
  modelRefKey,
  RECENT_TAB,
  type FilteredProviderGroup,
} from "./model-switcher-filter";
import { ModelSwitcherRow } from "./ModelSwitcherRow";
import type { RightPaneData } from "./use-model-switcher";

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
      className="flex w-[140px] shrink-0 flex-col border-r border-hairline bg-surface-subtle @md:w-[168px]"
    >
      <div className="shrink-0 space-y-0.5 border-b border-hairline p-1.5">
        <button
          type="button"
          aria-pressed={effectiveTab === FAVORITES_TAB}
          onClick={() => onSelectTab(FAVORITES_TAB)}
          className={cn(
            "flex h-7 w-full items-center justify-between gap-1.5 rounded-sm px-2 text-left text-ui transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none",
            effectiveTab === FAVORITES_TAB
              ? "bg-fill-selected font-medium text-fg"
              : "text-fg-secondary hover:bg-fill-hover hover:text-fg",
          )}
        >
          <span className="flex min-w-0 items-center gap-1.5">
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
            "flex h-7 w-full items-center justify-between gap-1.5 rounded-sm px-2 text-left text-ui transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none",
            effectiveTab === RECENT_TAB
              ? "bg-fill-selected font-medium text-fg"
              : "text-fg-secondary hover:bg-fill-hover hover:text-fg",
          )}
        >
          <span className="flex min-w-0 items-center gap-1.5">
            <Clock size={14} strokeWidth={1.6} aria-hidden className="shrink-0" />
            <span className="truncate">最近使用</span>
          </span>
          <span className="shrink-0 text-meta text-fg-secondary tabular-nums">{recentCount}个</span>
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
                    "group/prov flex h-7 w-full items-center justify-between gap-1.5 rounded-sm px-2 text-left transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none",
                    isSelected
                      ? "bg-fill-selected text-fg"
                      : "text-fg-secondary hover:bg-fill-hover hover:text-fg",
                  )}
                >
                  <span className="flex min-w-0 flex-1 items-center gap-1.5">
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
  trimmedQuery: string;
  groups: readonly FilteredProviderGroup[];
  totalMatches: number;
  activeProfileId: string | null;
  activeModel: string | null;
  busy: boolean;
  canToggleFavorite: boolean;
  resolveDisplayedFavorite: (rowKey: string) => boolean;
  onClearSearch: () => void;
  onPick: (profileId: string, model: string) => void;
  onToggleFavorite: (profile: ProviderProfileDto, model: string) => void;
}

export function ModelSwitcherGlobalResults({
  trimmedQuery,
  groups,
  totalMatches,
  activeProfileId,
  activeModel,
  busy,
  canToggleFavorite,
  resolveDisplayedFavorite,
  onClearSearch,
  onPick,
  onToggleFavorite,
}: ModelSwitcherGlobalResultsProps) {
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex shrink-0 items-center justify-between gap-2 border-b border-hairline bg-surface-subtle px-2.5 py-1.5">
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
        <div className="min-h-0 flex-1 space-y-2.5 overflow-y-auto px-2 py-1.5">
          {groups.map(({ profile, allModels, visibleModels }) => (
            <section key={profile.id} className="space-y-0.5">
              <div className="flex items-center justify-between gap-2 px-1.5 py-0.5">
                <span className="flex min-w-0 items-center gap-1.5">
                  <ProviderIcon preset={profile.preset} size={13} />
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
                <p className="px-6 py-1 text-meta text-fg-secondary">暂无可用模型</p>
              ) : (
                <ul className="space-y-0.5">
                  {visibleModels.map((model) => {
                    const rowKey = modelRefKey(profile.id, model);
                    return (
                      <ModelSwitcherRow
                        key={rowKey}
                        profile={profile}
                        model={model}
                        selected={profile.id === activeProfileId && model === activeModel}
                        isFavorite={resolveDisplayedFavorite(rowKey)}
                        busy={busy}
                        canToggleFavorite={canToggleFavorite}
                        onPick={() => onPick(profile.id, model)}
                        onToggleFavorite={() => onToggleFavorite(profile, model)}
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

export interface ModelSwitcherRightPaneProps {
  effectiveTab: string;
  selectedProvider: ProviderProfileDto | null;
  localQuery: string;
  data: RightPaneData;
  activeProfileId: string | null;
  activeModel: string | null;
  busy: boolean;
  canToggleFavorite: boolean;
  localSearchRef: RefObject<HTMLInputElement | null>;
  resolveDisplayedFavorite: (rowKey: string) => boolean;
  onLocalQueryChange: (next: string) => void;
  onPick: (profileId: string, model: string) => void;
  onToggleFavorite: (profile: ProviderProfileDto, model: string) => void;
}

export function ModelSwitcherRightPane({
  effectiveTab,
  selectedProvider,
  localQuery,
  data,
  activeProfileId,
  activeModel,
  busy,
  canToggleFavorite,
  localSearchRef,
  resolveDisplayedFavorite,
  onLocalQueryChange,
  onPick,
  onToggleFavorite,
}: ModelSwitcherRightPaneProps) {
  const trimmedLocalQuery = localQuery.trim();
  const isLocalSearching = tokenizeQuery(localQuery).length > 0;

  return (
    <div className="flex min-w-0 flex-1 flex-col bg-surface-raised">
      <div className="flex shrink-0 items-center gap-2 border-b border-hairline px-2 py-1.5">
        <SearchField
          inputRef={localSearchRef}
          value={data.totalCount === 0 ? "" : localQuery}
          onValueChange={onLocalQueryChange}
          aria-label="搜索当前列表模型"
          clearLabel="清空当前列表搜索"
          placeholder={data.placeholder}
          disabled={data.totalCount === 0}
          size="sm"
          surface="subtle"
          preventEnterSubmit
        />
        {selectedProvider && !selectedProvider.apiKeyConfigured && (
          <span className="shrink-0 text-meta text-warning">未配密钥</span>
        )}
        {isLocalSearching && data.totalCount > 0 && (
          <span className="shrink-0 text-meta text-fg-secondary tabular-nums">
            {data.entries.length}/{data.totalCount}
          </span>
        )}
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto p-1.5">
        {data.totalCount === 0 ? (
          <div className="flex h-full flex-col items-center justify-center gap-1.5 px-4 text-center">
            {effectiveTab === FAVORITES_TAB ? (
              <>
                <Star size={20} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
                <p className="text-ui text-fg-secondary">暂无收藏模型</p>
                <p className="text-meta text-fg-secondary">点击模型右侧星标即可加入收藏</p>
              </>
            ) : effectiveTab === RECENT_TAB ? (
              <>
                <Clock size={20} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
                <p className="text-ui text-fg-secondary">暂无最近使用记录</p>
                <p className="text-meta text-fg-secondary">发送消息后将按最近使用顺序记录在此</p>
              </>
            ) : (
              <p className="text-meta text-fg-secondary">暂无可用模型</p>
            )}
          </div>
        ) : data.entries.length === 0 ? (
          <div className="flex h-full flex-col items-center justify-center gap-2 px-4 text-center">
            <span className="max-w-full text-meta text-fg-secondary break-all">
              未找到匹配“{trimmedLocalQuery}”的模型
            </span>
            <Button variant="plain" size="xs" onClick={() => onLocalQueryChange("")}>
              清空筛选
            </Button>
          </div>
        ) : (
          <ul className="space-y-0.5">
            {data.entries.map((entry) => (
              <ModelSwitcherRow
                key={entry.key}
                profile={entry.profile}
                model={entry.model}
                selected={entry.profile.id === activeProfileId && entry.model === activeModel}
                isFavorite={resolveDisplayedFavorite(entry.key)}
                showProviderMeta={data.showProviderMeta}
                busy={busy}
                canToggleFavorite={canToggleFavorite}
                onPick={() => onPick(entry.profile.id, entry.model)}
                onToggleFavorite={() => onToggleFavorite(entry.profile, entry.model)}
              />
            ))}
          </ul>
        )}
      </div>
    </div>
  );
}
