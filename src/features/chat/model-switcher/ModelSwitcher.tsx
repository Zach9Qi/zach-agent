import Blocks from "~icons/lucide/blocks";
import ChevronDown from "~icons/lucide/chevron-down";
import X from "~icons/lucide/x";
import { useId } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import { SearchField } from "@/lib/ui/search-field";
import { SegmentedControl } from "@/lib/ui/segmented-control";
import { Switch } from "@/lib/ui/switch";
import { ProviderIcon } from "@/shared/provider-icon";
import type { ReasoningEffort, RuntimeStatusDto } from "@/types/ipc-provider";

import { REASONING_EFFORT_LABELS } from "./model-switcher-filter";
import {
  ModelSwitcherGlobalResults,
  ModelSwitcherRightPane,
  ModelSwitcherSidebar,
} from "./ModelSwitcherPanes";
import { useModelSwitcher } from "./use-model-switcher";

export interface ModelSwitcherProps {
  isDesktop: boolean;
  active?: boolean;
  runtimeStatus: RuntimeStatusDto | null;
  runtimeLoading?: boolean;
  onSelectModel: (profileId: string, model: string) => Promise<void>;
  onSetReasoningEffort?: (effort: ReasoningEffort | null) => Promise<void>;
  onSetModelFavorite?: (profileId: string, model: string, favorite: boolean) => Promise<void>;
  onOpenSettings: () => void;
}

// 输入舱左下角固定高度左右分栏模型选择器（ADR-0013 第 5 节、ADR-0014 决策 10）。
// 顶部保留跨服务商全局搜索，下方紧凑左右分栏：左侧置顶收藏与最近使用（实际发消息记录，上限 10 个 LRU），
// 右侧单行紧凑模型列表；底部统一提供全局「思考」开关与跨协议通用强度档位，保持浮层定高零抖动。
export function ModelSwitcher({
  isDesktop,
  active = true,
  runtimeStatus,
  runtimeLoading = false,
  onSelectModel,
  onSetReasoningEffort,
  onSetModelFavorite,
  onOpenSettings,
}: ModelSwitcherProps) {
  const dialogId = useId();
  const titleId = useId();
  const {
    open,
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
    favoriteCount,
    recentCount,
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
  } = useModelSwitcher({
    isDesktop,
    active,
    runtimeStatus,
    runtimeLoading,
    onSelectModel,
    ...(onSetReasoningEffort ? { onSetReasoningEffort } : {}),
    ...(onSetModelFavorite ? { onSetModelFavorite } : {}),
    onOpenSettings,
  });

  return (
    <div ref={containerRef} className="relative min-w-0">
      <Button
        ref={triggerRef}
        size="sm"
        aria-label={`模型配置：${triggerLabel}`}
        aria-expanded={open}
        aria-controls={open ? dialogId : undefined}
        aria-haspopup="dialog"
        className="max-w-full min-w-0 gap-1.5 border border-hairline bg-surface-subtle px-2 text-fg tabular-nums hover:border-border-strong hover:bg-fill-hover"
        onClick={() => (open ? closePopover() : openPopover())}
      >
        {activeProfile && (
          <ProviderIcon
            preset={activeProfile.preset}
            size={14}
            className="shrink-0 text-fg-secondary"
          />
        )}
        <span className="min-w-0 max-w-[200px] truncate">{triggerText}</span>
        {isDesktop && activeModel && displayedEffort && (
          <span className="shrink-0 rounded-xs bg-accent-tint px-1 text-meta font-medium text-accent">
            {REASONING_EFFORT_LABELS[displayedEffort]}
          </span>
        )}
        <ChevronDown size={14} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
      </Button>

      {open && (
        <div
          ref={dialogRef}
          id={dialogId}
          role="dialog"
          aria-labelledby={titleId}
          data-model-switcher-dialog
          className={cn(
            "@container absolute bottom-full left-0 z-20 mb-2 rounded-md bg-surface-raised shadow-popover",
            showSplitWorkbench
              ? "flex h-[min(380px,calc(100vh-172px))] w-[496px] max-w-[calc(100vw-3rem)] flex-col overflow-hidden"
              : "w-[320px] max-w-[calc(100vw-3rem)] p-2",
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
                  size="sm"
                  className="w-full justify-start gap-2 px-2 text-fg-secondary"
                  onClick={handleManageClick}
                >
                  <Blocks size={14} strokeWidth={1.6} aria-hidden />
                  <span>前往模型广场</span>
                </Button>
              </div>
            </>
          ) : (
            <>
              <div className="shrink-0 border-b border-hairline px-2.5 pt-2 pb-2">
                <div className="flex items-center justify-between gap-2 pb-1.5">
                  <h2 id={titleId} className="text-ui font-semibold text-fg">
                    切换模型
                  </h2>
                  <div className="flex items-center gap-0.5">
                    <Button
                      size="icon-sm"
                      aria-label="前往模型广场"
                      title="前往模型广场"
                      onClick={handleManageClick}
                    >
                      <Blocks size={14} strokeWidth={1.6} aria-hidden />
                    </Button>
                    <Button
                      aria-label="关闭模型切换面板"
                      size="icon-sm"
                      onClick={() => closePopover(true)}
                    >
                      <X size={14} strokeWidth={1.6} aria-hidden />
                    </Button>
                  </div>
                </div>
                <SearchField
                  inputRef={globalSearchRef}
                  value={globalQuery}
                  onValueChange={setGlobalQuery}
                  aria-label="全局搜索所有模型"
                  clearLabel="清空全局模型搜索"
                  placeholder="全局搜索所有模型或服务商…"
                  size="sm"
                  surface="subtle"
                  preventEnterSubmit
                />
              </div>

              {isManualDefaultInvalidated && (
                <div
                  role="status"
                  className="flex shrink-0 items-center justify-between gap-2 border-b border-hairline bg-warning-soft px-2.5 py-1.5 text-meta text-warning"
                >
                  <span className="min-w-0 flex-1">
                    原指定的默认模型已失效，可在下方临时选择或前往重新指定
                  </span>
                  <Button
                    variant="plain"
                    size="xs"
                    className="shrink-0 text-warning hover:text-warning"
                    onClick={handleManageClick}
                  >
                    前往重设
                  </Button>
                </div>
              )}

              {isGlobalSearching ? (
                <ModelSwitcherGlobalResults
                  trimmedQuery={trimmedGlobalQuery}
                  groups={globalGroups}
                  totalMatches={totalGlobalMatches}
                  activeProfileId={activeProfileId}
                  activeModel={activeModel}
                  busy={busy}
                  canToggleFavorite={Boolean(onSetModelFavorite)}
                  resolveDisplayedFavorite={resolveDisplayedFavorite}
                  onClearSearch={() => setGlobalQuery("")}
                  onPick={(pid, model) => void handlePick(pid, model)}
                  onToggleFavorite={(prof, model) => void handleToggleFavorite(prof, model)}
                />
              ) : (
                <div className="flex min-h-0 flex-1 overflow-hidden">
                  <ModelSwitcherSidebar
                    effectiveTab={effectiveTab}
                    favoriteCount={favoriteCount}
                    recentCount={recentCount}
                    providerQuery={providerQuery}
                    filteredProviders={filteredProviders}
                    providerSearchRef={providerSearchRef}
                    onSelectTab={handleSelectTab}
                    onProviderQueryChange={setProviderQuery}
                  />

                  <ModelSwitcherRightPane
                    effectiveTab={effectiveTab}
                    selectedProvider={selectedProvider}
                    localQuery={localQuery}
                    data={rightPaneData}
                    activeProfileId={activeProfileId}
                    activeModel={activeModel}
                    busy={busy}
                    canToggleFavorite={Boolean(onSetModelFavorite)}
                    localSearchRef={localSearchRef}
                    resolveDisplayedFavorite={resolveDisplayedFavorite}
                    onLocalQueryChange={setLocalQuery}
                    onPick={(pid, model) => void handlePick(pid, model)}
                    onToggleFavorite={(prof, model) => void handleToggleFavorite(prof, model)}
                  />
                </div>
              )}

              <div className="flex min-h-10 shrink-0 flex-wrap items-center justify-between gap-2 border-t border-hairline bg-surface-raised px-2.5 py-1.5">
                <Switch
                  label="思考"
                  checked={thinkingEnabled}
                  disabled={busy || !onSetReasoningEffort}
                  onCheckedChange={handleToggleThinking}
                />
                {thinkingEnabled && displayedEffort !== null && effortOptions.length > 0 && (
                  <SegmentedControl
                    size="sm"
                    aria-label="思考强度"
                    value={displayedEffort}
                    options={effortOptions}
                    disabled={busy || !onSetReasoningEffort}
                    onValueChange={(effort) => void applyGlobalEffort(effort)}
                  />
                )}
              </div>

              {error && (
                <div
                  role="alert"
                  className="shrink-0 border-t border-hairline bg-danger-soft px-2.5 py-1.5 text-meta text-danger"
                >
                  {error.message}
                </div>
              )}
            </>
          )}
        </div>
      )}
    </div>
  );
}
