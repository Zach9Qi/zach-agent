import { useLayoutEffect, useMemo, useRef, useState } from "react";

import { tokenizeQuery } from "@/lib/search-query";
import type { SegmentedOption } from "@/lib/ui/segmented-control";
import { useDismissibleLayer } from "@/lib/ui/use-dismissible-layer";
import { normalizeIpcError } from "@/services/chat";
import { profileAvailableModels } from "@/shared/provider-models";
import type { IpcError } from "@/types/ipc-common";
import type {
  ProviderProfileDto,
  ReasoningEffort,
  RuntimeStatusDto,
} from "@/types/ipc-provider";

import {
  computeAvailablePopoverHeightAbove,
  computePopoverHorizontalBounds,
  observePopoverBounds,
} from "../composer/popover-bounds";

import {
  FAVORITES_TAB,
  filterModelSwitcherGroups,
  filterProfileModels,
  filterProviderProfiles,
  filterResolvedModelEntries,
  MAX_RECENT_MODELS,
  modelRefKey,
  REASONING_EFFORT_LABELS,
  RECENT_TAB,
  resolveModelEntries,
  type ResolvedModelEntry,
} from "./model-switcher-filter";

const DEFAULT_THINKING_EFFORT: ReasoningEffort = "high";
const MAX_SPLIT_POPOVER_HEIGHT = 380;
const MIN_SPLIT_POPOVER_HEIGHT = 160;
const SPLIT_POPOVER_PREFERRED_WIDTH = 496;
const COMPACT_POPOVER_PREFERRED_WIDTH = 320;

export interface RightPaneData {
  entries: ResolvedModelEntry[];
  totalCount: number;
  showProviderMeta: boolean;
  placeholder: string;
}

export interface UseModelSwitcherOptions {
  isDesktop: boolean;
  active?: boolean;
  runtimeStatus: RuntimeStatusDto | null;
  runtimeLoading: boolean;
  onSelectModel: (profileId: string, model: string) => Promise<void>;
  onSetReasoningEffort?: (effort: ReasoningEffort | null) => Promise<void>;
  onSetModelFavorite?: (profileId: string, model: string, favorite: boolean) => Promise<void>;
  onOpenSettings: () => void;
}

export function useModelSwitcher({
  isDesktop,
  active = true,
  runtimeStatus,
  runtimeLoading,
  onSelectModel,
  onSetReasoningEffort,
  onSetModelFavorite,
  onOpenSettings,
}: UseModelSwitcherOptions) {
  const [open, setOpen] = useState(false);
  const [switching, setSwitching] = useState(false);
  const [globalQuery, setGlobalQuery] = useState("");
  const [providerQuery, setProviderQuery] = useState("");
  const [localQuery, setLocalQuery] = useState("");
  const [selectedTab, setSelectedTab] = useState<string | null>(null);
  if (!active && open) {
    setOpen(false);
    setGlobalQuery("");
    setProviderQuery("");
    setLocalQuery("");
    setSelectedTab(null);
  }
  const effectiveOpen = open && active;
  const [pendingEffort, setPendingEffort] = useState<{ effort: ReasoningEffort | null } | null>(
    null,
  );
  const [pendingFavorite, setPendingFavorite] = useState<{
    rowKey: string;
    favorite: boolean;
  } | null>(null);
  const [error, setError] = useState<IpcError | null>(null);

  const containerRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const dialogRef = useRef<HTMLDivElement>(null);
  const globalSearchRef = useRef<HTMLInputElement>(null);
  const providerSearchRef = useRef<HTMLInputElement>(null);
  const localSearchRef = useRef<HTMLInputElement>(null);

  const profiles = useMemo(() => runtimeStatus?.profiles ?? [], [runtimeStatus?.profiles]);
  const activeProfileId = runtimeStatus?.activeProfileId ?? null;
  const activeModel = runtimeStatus?.activeModel ?? null;
  const activeProfile = activeProfileId
    ? (profiles.find((p) => p.id === activeProfileId) ?? null)
    : null;
  const persistedEffort = runtimeStatus?.reasoningEffort ?? null;
  const supportedEfforts = useMemo(
    () => runtimeStatus?.supportedReasoningEfforts ?? [],
    [runtimeStatus?.supportedReasoningEfforts],
  );

  const effortOptions = useMemo<SegmentedOption<ReasoningEffort>[]>(
    () =>
      supportedEfforts.map((effort) => ({
        value: effort,
        label: REASONING_EFFORT_LABELS[effort],
      })),
    [supportedEfforts],
  );

  const favoriteEntries = useMemo(
    () => resolveModelEntries(profiles, runtimeStatus?.favoriteModels ?? []),
    [profiles, runtimeStatus?.favoriteModels],
  );
  const recentEntries = useMemo(
    () =>
      resolveModelEntries(profiles, runtimeStatus?.recentModels ?? []).slice(0, MAX_RECENT_MODELS),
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
  const isGlobalSearching = tokenizeQuery(globalQuery).length > 0;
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

  const rightPaneData: RightPaneData = (() => {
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

  function handleSelectTab(nextTab: string) {
    if (nextTab !== effectiveTab) {
      setSelectedTab(nextTab);
      setLocalQuery("");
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
    setGlobalQuery("");
    setProviderQuery("");
    setLocalQuery("");
    setSelectedTab(null);
    if (restoreFocus) {
      triggerRef.current?.focus();
    }
  }

  useDismissibleLayer({
    open: effectiveOpen,
    refs: [containerRef],
    onDismiss: (reason) => {
      if (reason === "escape") {
        const activeEl = document.activeElement;
        if (activeEl === globalSearchRef.current && globalQuery !== "") {
          setGlobalQuery("");
          return;
        }
        if (activeEl === providerSearchRef.current && providerQuery !== "") {
          setProviderQuery("");
          return;
        }
        if (activeEl === localSearchRef.current && localQuery !== "") {
          setLocalQuery("");
          return;
        }
      }
      closePopover(reason === "escape");
    },
  });

  const displayedEffort: ReasoningEffort | null = pendingEffort
    ? pendingEffort.effort
    : persistedEffort;
  const thinkingEnabled = displayedEffort !== null;
  const isManualDefaultInvalidated =
    isDesktop &&
    runtimeStatus !== null &&
    profiles.length > 0 &&
    runtimeStatus.defaultModelMode === "manual" &&
    runtimeStatus.defaultModel === null &&
    (!activeProfile || !activeModel);

  const triggerText = !isDesktop
    ? "模型（预览）"
    : runtimeLoading && !runtimeStatus
      ? "读取模型..."
      : activeModel
        ? activeModel
        : activeProfile
          ? `${activeProfile.name}（无模型）`
          : isManualDefaultInvalidated
            ? "默认模型已失效"
            : profiles.length > 0
              ? "未选择模型"
              : "未配置模型";

  const triggerLabel =
    isDesktop && activeModel && displayedEffort
      ? `${activeModel} · ${REASONING_EFFORT_LABELS[displayedEffort]}`
      : triggerText;

  const busy = switching || pendingEffort !== null || pendingFavorite !== null;
  const showSplitWorkbench = isDesktop && profiles.length > 0;

  function resolveDisplayedFavorite(rowKey: string): boolean {
    if (pendingFavorite?.rowKey === rowKey) return pendingFavorite.favorite;
    return favoriteKeySet.has(rowKey);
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

  async function applyGlobalEffort(effort: ReasoningEffort | null) {
    if (!isDesktop || busy || !onSetReasoningEffort) return;
    if (persistedEffort === effort) return;
    setPendingEffort({ effort });
    setError(null);
    try {
      await onSetReasoningEffort(effort);
    } catch (err) {
      setError(normalizeIpcError(err));
    } finally {
      setPendingEffort(null);
    }
  }

  function handleToggleThinking(checked: boolean) {
    if (!checked) {
      void applyGlobalEffort(null);
      return;
    }
    const candidate = runtimeStatus?.defaultReasoningEffort ?? DEFAULT_THINKING_EFFORT;
    const nextEffort = supportedEfforts.includes(candidate)
      ? candidate
      : (supportedEfforts.find((item) => item === DEFAULT_THINKING_EFFORT) ??
        supportedEfforts[0] ??
        DEFAULT_THINKING_EFFORT);
    void applyGlobalEffort(nextEffort);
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
      }
    } catch (err) {
      setError(normalizeIpcError(err));
    } finally {
      setPendingFavorite(null);
    }
  }

  function handleManageClick() {
    closePopover();
    onOpenSettings();
  }

  useLayoutEffect(() => {
    const dialog = dialogRef.current;
    if (!effectiveOpen || !dialog) return;
    const preferredWidth = showSplitWorkbench
      ? SPLIT_POPOVER_PREFERRED_WIDTH
      : COMPACT_POPOVER_PREFERRED_WIDTH;
    const update = () => {
      if (showSplitWorkbench) {
        const height = computeAvailablePopoverHeightAbove(
          triggerRef.current,
          MIN_SPLIT_POPOVER_HEIGHT,
          MAX_SPLIT_POPOVER_HEIGHT,
        );
        dialog.style.height = height !== null ? `${height}px` : "";
      } else {
        dialog.style.height = "";
      }
      const horiz = computePopoverHorizontalBounds(containerRef.current, preferredWidth);
      dialog.style.width = horiz !== null ? `${horiz.width}px` : "";
      dialog.style.left = horiz !== null ? `${horiz.left}px` : "";
    };
    const cleanup = observePopoverBounds(containerRef.current, update);
    if (showSplitWorkbench) {
      // 在宽度与左偏移收敛后再聚焦全局搜索框，避免原生 autoFocus 在收敛前横向滚偏滚动容器。
      globalSearchRef.current?.focus({ preventScroll: true });
    }
    return () => {
      cleanup();
      dialog.style.height = "";
      dialog.style.width = "";
      dialog.style.left = "";
    };
  }, [effectiveOpen, showSplitWorkbench]);

  return {
    open: effectiveOpen,
    error,
    busy,
    showSplitWorkbench,
    isManualDefaultInvalidated,
    activeProfile,
    activeProfileId,
    activeModel,
    triggerText,
    triggerLabel,
    displayedEffort,
    thinkingEnabled,
    effortOptions,
    globalQuery,
    trimmedGlobalQuery,
    isGlobalSearching,
    globalGroups,
    totalGlobalMatches,
    providerQuery,
    filteredProviders,
    localQuery,
    effectiveTab,
    selectedProvider,
    favoriteCount: favoriteEntries.length,
    recentCount: recentEntries.length,
    rightPaneData,
    containerRef,
    triggerRef,
    dialogRef,
    globalSearchRef,
    providerSearchRef,
    localSearchRef,
    setGlobalQuery,
    setProviderQuery,
    setLocalQuery,
    openPopover,
    closePopover,
    handleSelectTab,
    resolveDisplayedFavorite,
    handlePick,
    applyGlobalEffort,
    handleToggleThinking,
    handleToggleFavorite,
    handleManageClick,
  };
}
