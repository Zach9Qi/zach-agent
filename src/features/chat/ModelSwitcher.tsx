import { Blocks, ChevronDown, Clock, Star, X } from "lucide-react";
import { useId, useMemo, useRef, useState } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import { ProviderIcon } from "@/lib/ui/provider-icon";
import { SearchField } from "@/lib/ui/search-field";
import { useDismissibleLayer } from "@/lib/ui/use-dismissible-layer";
import { normalizeIpcError } from "@/services/chat";
import type { IpcError } from "@/types/ipc-common";
import type {
  ProviderProfileDto,
  ReasoningEffort,
  RuntimeStatusDto,
} from "@/types/ipc-provider";

import {
  FAVORITES_TAB,
  filterModelSwitcherGroups,
  filterProfileModels,
  filterProviderProfiles,
  filterResolvedModelEntries,
  modelRefKey,
  profileAvailableModels,
  REASONING_EFFORT_LABELS,
  RECENT_TAB,
  resolveModelEntries,
  tokenizeModelQuery,
  type ResolvedModelEntry,
} from "./model-switcher-filter";
import { ModelSwitcherGlobalResults, ModelSwitcherSidebar } from "./ModelSwitcherPanes";
import { ModelSwitcherRow } from "./ModelSwitcherRow";

export interface ModelSwitcherProps {
  isDesktop: boolean;
  runtimeStatus: RuntimeStatusDto | null;
  runtimeLoading?: boolean;
  onSelectModel: (profileId: string, model: string) => Promise<void>;
  onSetModelReasoningEffort?: (
    profileId: string,
    model: string,
    effort: ReasoningEffort | null,
  ) => Promise<void>;
  onSetModelFavorite?: (profileId: string, model: string, favorite: boolean) => Promise<void>;
  onOpenSettings: () => void;
}

// 输入舱左下角固定高度左右分栏模型选择器（ADR-0013 第 5 节、ADR-0014 决策 10）。
// 顶部保留跨服务商全局搜索，下方固定高度左右分栏：左侧置顶收藏与最近使用标签及服务商独立筛选，
// 右侧展示当前视图模型列表与局部模型搜索；所有搜索与切换均保持浮层定高零抖动。
export function ModelSwitcher({
  isDesktop,
  runtimeStatus,
  runtimeLoading = false,
  onSelectModel,
  onSetModelReasoningEffort,
  onSetModelFavorite,
  onOpenSettings,
}: ModelSwitcherProps) {
  const [open, setOpen] = useState(false);
  const [switching, setSwitching] = useState(false);
  const [globalQuery, setGlobalQuery] = useState("");
  const [providerQuery, setProviderQuery] = useState("");
  const [localQuery, setLocalQuery] = useState("");
  const [selectedTab, setSelectedTab] = useState<string | null>(null);
  const [expandedRowKey, setExpandedRowKey] = useState<string | null>(null);
  const [pendingEffort, setPendingEffort] = useState<{
    rowKey: string;
    effort: ReasoningEffort | null;
  } | null>(null);
  const [pendingFavorite, setPendingFavorite] = useState<{
    rowKey: string;
    favorite: boolean;
  } | null>(null);
  const [error, setError] = useState<IpcError | null>(null);

  const containerRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const globalSearchRef = useRef<HTMLInputElement>(null);
  const providerSearchRef = useRef<HTMLInputElement>(null);
  const localSearchRef = useRef<HTMLInputElement>(null);
  const dialogId = useId();
  const titleId = useId();

  const profiles = useMemo(() => runtimeStatus?.profiles ?? [], [runtimeStatus?.profiles]);
  const activeProfileId = runtimeStatus?.activeProfileId ?? null;
  const activeModel = runtimeStatus?.activeModel ?? null;
  const activeProfile = activeProfileId
    ? (profiles.find((p) => p.id === activeProfileId) ?? null)
    : null;

  const favoriteEntries = useMemo(
    () => resolveModelEntries(profiles, runtimeStatus?.favoriteModels ?? []),
    [profiles, runtimeStatus?.favoriteModels],
  );
  const recentEntries = useMemo(
    () => resolveModelEntries(profiles, runtimeStatus?.recentModels ?? []),
    [profiles, runtimeStatus?.recentModels],
  );
  const favoriteKeySet = useMemo(
    () => new Set(favoriteEntries.map((entry) => entry.key)),
    [favoriteEntries],
  );

  const defaultTab = activeProfile?.id ?? profiles[0]?.id ?? FAVORITES_TAB;
  const effectiveTab =
    selectedTab === FAVORITES_TAB ||
    selectedTab === RECENT_TAB ||
    (selectedTab !== null && profiles.some((p) => p.id === selectedTab))
      ? selectedTab
      : defaultTab;

  const trimmedGlobalQuery = globalQuery.trim();
  const isGlobalSearching = tokenizeModelQuery(globalQuery).length > 0;
  const globalGroups = useMemo(
    () => (isGlobalSearching ? filterModelSwitcherGroups(profiles, globalQuery) : []),
    [isGlobalSearching, profiles, globalQuery],
  );
  const totalGlobalMatches = useMemo(
    () => globalGroups.reduce((sum, group) => sum + group.visibleModels.length, 0),
    [globalGroups],
  );
  const filteredProviders = useMemo(
    () => filterProviderProfiles(profiles, providerQuery),
    [profiles, providerQuery],
  );

  const selectedProvider =
    effectiveTab !== FAVORITES_TAB && effectiveTab !== RECENT_TAB
      ? (profiles.find((p) => p.id === effectiveTab) ?? null)
      : null;

  const trimmedLocalQuery = localQuery.trim();
  const isLocalSearching = tokenizeModelQuery(localQuery).length > 0;

  const rightPaneData = ((): {
    entries: ResolvedModelEntry[];
    totalCount: number;
    showProviderMeta: boolean;
    placeholder: string;
  } => {
    if (effectiveTab === FAVORITES_TAB) {
      return {
        entries: filterResolvedModelEntries(favoriteEntries, localQuery),
        totalCount: favoriteEntries.length,
        showProviderMeta: true,
        placeholder: "搜索收藏模型…",
      };
    }
    if (effectiveTab === RECENT_TAB) {
      return {
        entries: filterResolvedModelEntries(recentEntries, localQuery),
        totalCount: recentEntries.length,
        showProviderMeta: true,
        placeholder: "搜索最近使用…",
      };
    }
    if (!selectedProvider) {
      return { entries: [], totalCount: 0, showProviderMeta: false, placeholder: "搜索模型…" };
    }
    const allModels = profileAvailableModels(selectedProvider);
    const visibleModels = filterProfileModels(allModels, localQuery);
    return {
      entries: visibleModels.map((model) => ({
        key: modelRefKey(selectedProvider.id, model),
        profile: selectedProvider,
        model,
      })),
      totalCount: allModels.length,
      showProviderMeta: false,
      placeholder: `搜索 ${selectedProvider.name} 模型…`,
    };
  })();

  function handleGlobalSearchChange(next: string) {
    setGlobalQuery(next);
    setExpandedRowKey(null);
  }

  function handleLocalSearchChange(next: string) {
    setLocalQuery(next);
    setExpandedRowKey(null);
  }

  function handleSelectTab(nextTab: string) {
    if (nextTab !== effectiveTab) {
      setSelectedTab(nextTab);
      setLocalQuery("");
      setExpandedRowKey(null);
      setError(null);
    }
  }

  function openPopover() {
    setError(null);
    setSelectedTab(defaultTab);
    setOpen(true);
  }

  function closePopover(restoreFocus = false) {
    setOpen(false);
    setExpandedRowKey(null);
    setGlobalQuery("");
    setProviderQuery("");
    setLocalQuery("");
    setSelectedTab(null);
    if (restoreFocus) {
      triggerRef.current?.focus();
    }
  }

  useDismissibleLayer({
    open,
    refs: [containerRef],
    onDismiss: (reason) => {
      if (reason === "escape") {
        const activeEl = document.activeElement;
        if (activeEl === globalSearchRef.current && globalQuery !== "") {
          handleGlobalSearchChange("");
          return;
        }
        if (activeEl === providerSearchRef.current && providerQuery !== "") {
          setProviderQuery("");
          return;
        }
        if (activeEl === localSearchRef.current && localQuery !== "") {
          handleLocalSearchChange("");
          return;
        }
      }
      closePopover(reason === "escape");
    },
  });

  const activeRowKey =
    activeProfile && activeModel ? modelRefKey(activeProfile.id, activeModel) : null;
  const activeEffort: ReasoningEffort | null =
    activeRowKey && pendingEffort?.rowKey === activeRowKey
      ? pendingEffort.effort
      : activeProfile && activeModel
        ? (activeProfile.reasoningEfforts[activeModel] ?? null)
        : null;

  const triggerLabel = !isDesktop
    ? "模型（预览）"
    : runtimeLoading && !runtimeStatus
      ? "读取模型..."
      : activeModel
        ? activeEffort
          ? `${activeModel} · ${REASONING_EFFORT_LABELS[activeEffort]}`
          : activeModel
        : activeProfile
          ? `${activeProfile.name}（无模型）`
          : "未配置模型";

  const busy = switching || pendingEffort !== null || pendingFavorite !== null;

  function resolveDisplayedFavorite(rowKey: string): boolean {
    if (pendingFavorite?.rowKey === rowKey) return pendingFavorite.favorite;
    return favoriteKeySet.has(rowKey);
  }

  function resolveDisplayedEffort(
    profile: ProviderProfileDto,
    model: string,
    rowKey: string,
  ): ReasoningEffort | null {
    if (pendingEffort?.rowKey === rowKey) return pendingEffort.effort;
    return profile.reasoningEfforts[model] ?? null;
  }

  async function handlePick(profileId: string, model: string) {
    if (!isDesktop || busy) return;
    if (profileId === activeProfileId && model === activeModel) {
      closePopover();
      return;
    }
    setSwitching(true);
    setError(null);
    try {
      await onSelectModel(profileId, model);
      closePopover();
    } catch (err) {
      setError(normalizeIpcError(err));
    } finally {
      setSwitching(false);
    }
  }

  async function handleSelectEffort(
    profile: ProviderProfileDto,
    model: string,
    effort: ReasoningEffort | null,
  ) {
    if (!isDesktop || busy || !onSetModelReasoningEffort) return;
    const current = profile.reasoningEfforts[model] ?? null;
    if (current === effort) return;
    const rowKey = modelRefKey(profile.id, model);
    setPendingEffort({ rowKey, effort });
    setError(null);
    try {
      await onSetModelReasoningEffort(profile.id, model, effort);
    } catch (err) {
      setError(normalizeIpcError(err));
    } finally {
      setPendingEffort(null);
    }
  }

  async function handleToggleFavorite(profile: ProviderProfileDto, model: string) {
    if (!isDesktop || busy || !onSetModelFavorite) return;
    const rowKey = modelRefKey(profile.id, model);
    const nextFavorite = !resolveDisplayedFavorite(rowKey);
    const clearsFavoritesTab =
      !nextFavorite && effectiveTab === FAVORITES_TAB && favoriteEntries.length <= 1;
    setPendingFavorite({ rowKey, favorite: nextFavorite });
    setError(null);
    try {
      await onSetModelFavorite(profile.id, model, nextFavorite);
      if (clearsFavoritesTab) {
        setLocalQuery("");
        setExpandedRowKey(null);
      }
    } catch (err) {
      setError(normalizeIpcError(err));
    } finally {
      setPendingFavorite(null);
    }
  }

  function handleToggleEffortPanel(rowKey: string) {
    setError(null);
    setExpandedRowKey((prev) => (prev === rowKey ? null : rowKey));
  }

  function handleManageClick() {
    closePopover();
    onOpenSettings();
  }

  const showSplitWorkbench = isDesktop && profiles.length > 0;

  return (
    <div ref={containerRef} className="relative">
      <Button
        ref={triggerRef}
        aria-label={`模型配置：${triggerLabel}`}
        aria-expanded={open}
        aria-controls={open ? dialogId : undefined}
        aria-haspopup="dialog"
        className="-ml-1.5 h-7 gap-1.5 px-2 tabular-nums"
        onClick={() => (open ? closePopover() : openPopover())}
      >
        {activeProfile && (
          <ProviderIcon preset={activeProfile.preset} size={14} className="text-fg-secondary" />
        )}
        <span className="max-w-[240px] truncate">{triggerLabel}</span>
        <ChevronDown size={14} strokeWidth={1.6} aria-hidden />
      </Button>

      {open && (
        <div
          id={dialogId}
          role="dialog"
          aria-labelledby={titleId}
          data-model-switcher-dialog
          className={cn(
            "absolute bottom-full left-0 z-20 mb-2 rounded-md bg-surface-raised shadow-popover",
            showSplitWorkbench
              ? "flex h-[min(432px,calc(100vh-172px))] w-[572px] max-w-[calc(100vw-3rem)] flex-col overflow-hidden"
              : "w-[344px] max-w-[calc(100vw-3rem)] p-2",
          )}
        >
          {!showSplitWorkbench ? (
            <>
              <div className="flex items-center justify-between gap-2 px-1.5 pb-1.5">
                <h2 id={titleId} className="text-ui font-semibold text-fg">
                  切换模型
                </h2>
                <Button
                  aria-label="关闭模型切换面板"
                  size="icon-sm"
                  onClick={() => closePopover(true)}
                >
                  <X size={14} strokeWidth={1.6} aria-hidden />
                </Button>
              </div>
              {!isDesktop ? (
                <p
                  role="status"
                  className="rounded-sm bg-surface-subtle px-2.5 py-2 text-meta text-fg-secondary"
                >
                  当前为浏览器预览模式，切换模型与同步配置仅在桌面应用中可用。
                </p>
              ) : (
                <p className="px-2 py-3 text-meta text-fg-secondary">
                  尚未添加服务商，请前往模型广场配置。
                </p>
              )}
              <div className="mt-1.5 border-t border-hairline pt-1.5">
                <Button
                  variant="plain"
                  className="h-8 w-full justify-start gap-2 px-2 text-fg-secondary"
                  onClick={handleManageClick}
                >
                  <Blocks size={14} strokeWidth={1.6} aria-hidden />
                  <span>前往模型广场...</span>
                </Button>
              </div>
            </>
          ) : (
            <>
              <div className="shrink-0 border-b border-hairline px-3 pt-2.5 pb-2.5">
                <div className="flex items-center justify-between gap-2 pb-2">
                  <h2 id={titleId} className="text-ui font-semibold text-fg">
                    切换模型
                  </h2>
                  <Button
                    aria-label="关闭模型切换面板"
                    size="icon-sm"
                    onClick={() => closePopover(true)}
                  >
                    <X size={14} strokeWidth={1.6} aria-hidden />
                  </Button>
                </div>
                <SearchField
                  inputRef={globalSearchRef}
                  value={globalQuery}
                  onValueChange={handleGlobalSearchChange}
                  aria-label="全局搜索所有模型"
                  clearLabel="清空全局模型搜索"
                  placeholder="全局搜索所有模型或服务商…"
                  size="sm"
                  surface="subtle"
                  preventEnterSubmit
                  autoFocus
                />
              </div>

              {isGlobalSearching ? (
                <ModelSwitcherGlobalResults
                  dialogId={dialogId}
                  trimmedQuery={trimmedGlobalQuery}
                  groups={globalGroups}
                  totalMatches={totalGlobalMatches}
                  activeProfileId={activeProfileId}
                  activeModel={activeModel}
                  expandedRowKey={expandedRowKey}
                  busy={busy}
                  canEditEffort={Boolean(onSetModelReasoningEffort)}
                  canToggleFavorite={Boolean(onSetModelFavorite)}
                  resolveDisplayedFavorite={resolveDisplayedFavorite}
                  resolveDisplayedEffort={resolveDisplayedEffort}
                  onClearSearch={() => handleGlobalSearchChange("")}
                  onPick={(pid, model) => void handlePick(pid, model)}
                  onToggleFavorite={(prof, model) => void handleToggleFavorite(prof, model)}
                  onToggleEffortPanel={handleToggleEffortPanel}
                  onSelectEffort={(prof, model, effort) =>
                    void handleSelectEffort(prof, model, effort)
                  }
                />
              ) : (
                <div className="flex min-h-0 flex-1 overflow-hidden">
                  <ModelSwitcherSidebar
                    effectiveTab={effectiveTab}
                    favoriteCount={favoriteEntries.length}
                    recentCount={recentEntries.length}
                    providerQuery={providerQuery}
                    filteredProviders={filteredProviders}
                    providerSearchRef={providerSearchRef}
                    onSelectTab={handleSelectTab}
                    onProviderQueryChange={setProviderQuery}
                  />

                  <div className="flex min-w-0 flex-1 flex-col bg-surface-raised">
                    <div className="flex shrink-0 items-center gap-2 border-b border-hairline px-2.5 py-2">
                      <SearchField
                        inputRef={localSearchRef}
                        value={rightPaneData.totalCount === 0 ? "" : localQuery}
                        onValueChange={handleLocalSearchChange}
                        aria-label="搜索当前列表模型"
                        clearLabel="清空当前列表搜索"
                        placeholder={rightPaneData.placeholder}
                        disabled={rightPaneData.totalCount === 0}
                        size="sm"
                        surface="subtle"
                        preventEnterSubmit
                      />
                      {selectedProvider && !selectedProvider.apiKeyConfigured && (
                        <span className="shrink-0 text-meta text-warning">未配密钥</span>
                      )}
                      {isLocalSearching && rightPaneData.totalCount > 0 && (
                        <span className="shrink-0 text-meta text-fg-secondary tabular-nums">
                          {rightPaneData.entries.length}/{rightPaneData.totalCount}
                        </span>
                      )}
                    </div>

                    <div className="min-h-0 flex-1 overflow-y-auto p-1.5">
                      {rightPaneData.totalCount === 0 ? (
                        <div className="flex h-full flex-col items-center justify-center gap-1.5 px-4 text-center">
                          {effectiveTab === FAVORITES_TAB ? (
                            <>
                              <Star
                                size={20}
                                strokeWidth={1.6}
                                aria-hidden
                                className="text-fg-tertiary"
                              />
                              <p className="text-ui text-fg-secondary">暂无收藏模型</p>
                              <p className="text-meta text-fg-secondary">
                                点击模型右侧星标即可加入收藏
                              </p>
                            </>
                          ) : effectiveTab === RECENT_TAB ? (
                            <>
                              <Clock
                                size={20}
                                strokeWidth={1.6}
                                aria-hidden
                                className="text-fg-tertiary"
                              />
                              <p className="text-ui text-fg-secondary">暂无最近使用记录</p>
                              <p className="text-meta text-fg-secondary">
                                切换模型后将按使用顺序记录在此
                              </p>
                            </>
                          ) : (
                            <p className="text-meta text-fg-secondary">暂无可用模型</p>
                          )}
                        </div>
                      ) : rightPaneData.entries.length === 0 ? (
                        <div className="flex h-full flex-col items-center justify-center gap-2 px-4 text-center">
                          <span className="max-w-full text-meta text-fg-secondary break-all">
                            未找到匹配“{trimmedLocalQuery}”的模型
                          </span>
                          <Button
                            variant="plain"
                            size="xs"
                            onClick={() => handleLocalSearchChange("")}
                          >
                            清空筛选
                          </Button>
                        </div>
                      ) : (
                        <ul className="space-y-0.5">
                          {rightPaneData.entries.map((entry, index) => (
                            <ModelSwitcherRow
                              key={entry.key}
                              profile={entry.profile}
                              model={entry.model}
                              selected={
                                entry.profile.id === activeProfileId && entry.model === activeModel
                              }
                              isFavorite={resolveDisplayedFavorite(entry.key)}
                              showProviderMeta={rightPaneData.showProviderMeta}
                              displayedEffort={resolveDisplayedEffort(
                                entry.profile,
                                entry.model,
                                entry.key,
                              )}
                              isEffortExpanded={expandedRowKey === entry.key}
                              busy={busy}
                              canEditEffort={Boolean(onSetModelReasoningEffort)}
                              canToggleFavorite={Boolean(onSetModelFavorite)}
                              effortGroupId={`${dialogId}-local-${effectiveTab}-${index}`}
                              onPick={() => void handlePick(entry.profile.id, entry.model)}
                              onToggleFavorite={() =>
                                void handleToggleFavorite(entry.profile, entry.model)
                              }
                              onToggleEffortPanel={() => handleToggleEffortPanel(entry.key)}
                              onSelectEffort={(effort) =>
                                void handleSelectEffort(entry.profile, entry.model, effort)
                              }
                            />
                          ))}
                        </ul>
                      )}
                    </div>
                  </div>
                </div>
              )}

              {error && (
                <div
                  role="alert"
                  className="shrink-0 border-t border-hairline bg-danger-soft px-3 py-1.5 text-meta text-danger"
                >
                  {error.message}
                </div>
              )}

              <div className="shrink-0 border-t border-hairline px-2 py-1.5">
                <Button
                  variant="plain"
                  className="h-8 w-full justify-start gap-2 px-2 text-fg-secondary"
                  onClick={handleManageClick}
                >
                  <Blocks size={14} strokeWidth={1.6} aria-hidden />
                  <span>前往模型广场...</span>
                </Button>
              </div>
            </>
          )}
        </div>
      )}
    </div>
  );
}
