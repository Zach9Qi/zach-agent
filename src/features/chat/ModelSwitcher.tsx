import { Blocks, Check, ChevronDown, ChevronRight, X } from "lucide-react";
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
  filterModelSwitcherGroups,
  PROTOCOL_SHORT,
  tokenizeModelQuery,
} from "./model-switcher-filter";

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
  onOpenSettings: () => void;
}

const REASONING_EFFORT_LABELS: Record<ReasoningEffort, string> = {
  none: "关闭",
  minimal: "最低",
  low: "低",
  medium: "中",
  high: "高",
  xhigh: "极高",
  max: "最高",
};

function formatEffortLabel(effort: ReasoningEffort | null | undefined): string {
  return effort ? REASONING_EFFORT_LABELS[effort] : "默认";
}

// 输入舱左下角模型快速切换与按模型推理强度浮层（ADR-0013 第 5 节、ADR-0014 决策 10）。
// 外部点击与捕获阶段 Escape 关闭浮层（避免误触发正在生成的停止快捷键）；
// 推理强度单选组内联渲染在浮层 DOM 内，不借用 portal Select，防止外部点击判定误关浮层。
export function ModelSwitcher({
  isDesktop,
  runtimeStatus,
  runtimeLoading = false,
  onSelectModel,
  onSetModelReasoningEffort,
  onOpenSettings,
}: ModelSwitcherProps) {
  const [open, setOpen] = useState(false);
  const [switching, setSwitching] = useState(false);
  const [searchQuery, setSearchQuery] = useState("");
  const [expandedOverrides, setExpandedOverrides] = useState<Record<string, boolean>>({});
  const [searchExpandedOverrides, setSearchExpandedOverrides] = useState<Record<string, boolean>>(
    {},
  );
  const [expandedRowKey, setExpandedRowKey] = useState<string | null>(null);
  const [pendingEffort, setPendingEffort] = useState<{
    rowKey: string;
    effort: ReasoningEffort | null;
  } | null>(null);
  const [error, setError] = useState<IpcError | null>(null);
  const containerRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const dialogId = useId();
  const titleId = useId();

  function handleSearchChange(next: string) {
    setSearchQuery(next);
    setSearchExpandedOverrides({});
    setExpandedRowKey(null);
  }

  function closePopover(restoreFocus = false) {
    setOpen(false);
    setExpandedRowKey(null);
    setSearchQuery("");
    setExpandedOverrides({});
    setSearchExpandedOverrides({});
    if (restoreFocus) {
      triggerRef.current?.focus();
    }
  }

  useDismissibleLayer({
    open,
    refs: [containerRef],
    onDismiss: (reason) => {
      if (
        reason === "escape" &&
        searchQuery !== "" &&
        document.activeElement instanceof HTMLInputElement &&
        document.activeElement.getAttribute("role") === "searchbox" &&
        containerRef.current?.contains(document.activeElement)
      ) {
        handleSearchChange("");
        return;
      }
      closePopover(reason === "escape");
    },
  });

  const profiles = useMemo(() => runtimeStatus?.profiles ?? [], [runtimeStatus?.profiles]);
  const activeProfileId = runtimeStatus?.activeProfileId ?? null;
  const activeModel = runtimeStatus?.activeModel ?? null;
  const activeProfile = activeProfileId
    ? (profiles.find((p) => p.id === activeProfileId) ?? null)
    : null;
  const trimmedQuery = searchQuery.trim();
  const isSearching = tokenizeModelQuery(searchQuery).length > 0;
  const filteredGroups = useMemo(
    () => filterModelSwitcherGroups(profiles, searchQuery),
    [profiles, searchQuery],
  );
  const hasActiveProfile = activeProfile !== null;

  function toggleProfileExpanded(profileId: string, currentlyExpanded: boolean) {
    const nextExpanded = !currentlyExpanded;
    if (!nextExpanded && expandedRowKey?.startsWith(`${profileId}:`)) {
      setExpandedRowKey(null);
    }
    if (isSearching) {
      setSearchExpandedOverrides((prev) => ({ ...prev, [profileId]: nextExpanded }));
    } else {
      setExpandedOverrides((prev) => ({ ...prev, [profileId]: nextExpanded }));
    }
  }
  const activeRowKey = activeProfile && activeModel ? `${activeProfile.id}:${activeModel}` : null;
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

  const busy = switching || pendingEffort !== null;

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
    const rowKey = `${profile.id}:${model}`;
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

  function handleManageClick() {
    closePopover();
    onOpenSettings();
  }

  return (
    <div ref={containerRef} className="relative">
      <Button
        ref={triggerRef}
        aria-label={`模型配置：${triggerLabel}`}
        aria-expanded={open}
        aria-controls={open ? dialogId : undefined}
        aria-haspopup="dialog"
        className="-ml-1.5 h-7 gap-1.5 px-2"
        onClick={() => {
          setError(null);
          if (open) {
            closePopover();
          } else {
            setOpen(true);
          }
        }}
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
          className="absolute bottom-full left-0 z-20 mb-2 w-[344px] max-w-[calc(100vw-3rem)] rounded-md bg-surface-raised p-2 shadow-popover"
        >
          <div className="flex items-center justify-between gap-2 px-1.5 pb-1.5">
            <h2 id={titleId} className="text-ui font-medium text-fg">
              切换模型
            </h2>
            <Button
              aria-label="关闭模型切换面板"
              className="size-6 rounded-xs"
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
          ) : profiles.length === 0 ? (
            <p className="px-2 py-3 text-meta text-fg-secondary">
              尚未添加服务商，请前往模型广场配置。
            </p>
          ) : (
            <>
              <div className="px-1 pb-1.5">
                <SearchField
                  value={searchQuery}
                  onValueChange={handleSearchChange}
                  aria-label="搜索模型"
                  clearLabel="清空模型搜索"
                  placeholder="搜索模型或服务商…"
                  size="sm"
                  surface="subtle"
                  preventEnterSubmit
                  autoFocus
                />
              </div>

              {filteredGroups.length === 0 ? (
                <div className="flex flex-wrap items-center justify-center gap-x-2 gap-y-1 px-3 py-5 text-center text-meta text-fg-secondary">
                  <span className="min-w-0 break-all">未找到匹配“{trimmedQuery}”的模型</span>
                  <Button
                    variant="plain"
                    size="xs"
                    className="shrink-0"
                    onClick={() => handleSearchChange("")}
                  >
                    清空筛选
                  </Button>
                </div>
              ) : (
                <div className="max-h-[280px] space-y-1.5 overflow-y-auto px-0.5 py-0.5">
                  {filteredGroups.map(({ profile, allModels, visibleModels }, groupIndex) => {
                    const isCurrentProfile = profile.id === activeProfileId;
                    const defaultExpanded =
                      profiles.length === 1 ||
                      (hasActiveProfile ? isCurrentProfile : groupIndex === 0);
                    const isProfileExpanded = isSearching
                      ? (searchExpandedOverrides[profile.id] ?? true)
                      : (expandedOverrides[profile.id] ?? defaultExpanded);
                    const groupPanelId = `${dialogId}-group-${profile.id}`;
                    const providerLabel =
                      profile.preset === "custom"
                        ? `${profile.name} · ${PROTOCOL_SHORT[profile.protocol]}`
                        : profile.name;
                    const countLabel =
                      isSearching && visibleModels.length !== allModels.length
                        ? `${visibleModels.length}/${allModels.length}`
                        : `${allModels.length}`;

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
                      <div key={profile.id} className="space-y-0.5">
                        <button
                          type="button"
                          aria-expanded={isProfileExpanded}
                          aria-controls={isProfileExpanded ? groupPanelId : undefined}
                          onClick={() => toggleProfileExpanded(profile.id, isProfileExpanded)}
                          className={cn(
                            "flex w-full items-center justify-between gap-2 rounded-sm px-2 py-1.5 text-left text-meta transition-colors duration-140 ease-apple hover:bg-fill-hover hover:text-fg focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none",
                            isCurrentProfile ? "text-fg" : "text-fg-secondary",
                          )}
                        >
                          <span className="flex min-w-0 items-center gap-1.5 font-medium">
                            <ChevronRight
                              size={12}
                              strokeWidth={1.6}
                              aria-hidden
                              className={cn(
                                "shrink-0 transition-transform duration-140 ease-apple",
                                isProfileExpanded && "rotate-90",
                              )}
                            />
                            <ProviderIcon preset={profile.preset} size={13} className="shrink-0" />
                            <span className="truncate">{providerLabel}</span>
                          </span>
                          <span className="flex shrink-0 items-center gap-1.5">
                            {!profile.apiKeyConfigured && (
                              <span className="text-meta text-warning">未配密钥</span>
                            )}
                            <span className="text-meta text-fg-secondary tabular-nums">
                              {countLabel}
                            </span>
                          </span>
                        </button>

                        {isProfileExpanded && (
                          <div id={groupPanelId}>
                            {visibleModels.length === 0 ? (
                              <p className="py-1 pr-2 pl-7 text-meta text-fg-secondary">
                                暂无可用模型
                              </p>
                            ) : (
                              <ul className="space-y-0.5">
                                {visibleModels.map((model, modelIndex) => {
                                  const rowKey = `${profile.id}:${model}`;
                                  const selected =
                                    profile.id === activeProfileId && model === activeModel;
                                  const isExpanded = expandedRowKey === rowKey;
                                  const displayedEffort =
                                    pendingEffort?.rowKey === rowKey
                                      ? pendingEffort.effort
                                      : (profile.reasoningEfforts[model] ?? null);
                                  const effortLabel = formatEffortLabel(displayedEffort);
                                  const groupId = `${dialogId}-effort-${profile.id}-${modelIndex}`;

                                  return (
                                    <li key={rowKey} className="space-y-1">
                                      <div
                                        className={cn(
                                          "relative isolate flex items-center rounded-sm transition-colors duration-140 ease-apple",
                                          selected
                                            ? "bg-fill-selected"
                                            : !busy && "hover:bg-fill-hover",
                                        )}
                                      >
                                        <button
                                          type="button"
                                          disabled={busy}
                                          onClick={() => void handlePick(profile.id, model)}
                                          className={cn(
                                            "flex min-w-0 flex-1 items-center gap-2 rounded-sm py-1.5 pr-1.5 pl-2 text-left text-ui transition-colors duration-140 ease-apple focus-visible:outline-none disabled:opacity-50",
                                            "after:absolute after:inset-0 after:rounded-sm",
                                            "focus-visible:after:ring-2 focus-visible:after:ring-inset focus-visible:after:ring-accent",
                                            selected ? "font-medium text-fg" : "text-fg",
                                          )}
                                        >
                                          <span className="flex size-3.5 shrink-0 items-center justify-center">
                                            {selected && (
                                              <Check
                                                size={14}
                                                strokeWidth={1.7}
                                                aria-hidden
                                                className="text-fg"
                                              />
                                            )}
                                          </span>
                                          <span className="min-w-0 flex-1 truncate font-mono text-meta">
                                            {model}
                                          </span>
                                        </button>

                                        <div className="relative z-10 flex shrink-0 items-center pr-0.5">
                                          <button
                                            type="button"
                                            aria-label={`设置 ${model} 推理强度：${effortLabel}`}
                                            aria-expanded={isExpanded}
                                            aria-controls={isExpanded ? groupId : undefined}
                                            disabled={busy || !onSetModelReasoningEffort}
                                            onClick={() => {
                                              setError(null);
                                              setExpandedRowKey((prev) =>
                                                prev === rowKey ? null : rowKey,
                                              );
                                            }}
                                            className={cn(
                                              "inline-flex h-6 shrink-0 items-center gap-1 rounded-xs px-1.5 text-meta transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:opacity-50",
                                              isExpanded
                                                ? "bg-fill-active text-fg"
                                                : displayedEffort !== null
                                                  ? "text-fg hover:bg-fill-hover"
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
                                                isExpanded && "rotate-180",
                                              )}
                                            />
                                          </button>
                                        </div>
                                      </div>

                                      {isExpanded && (
                                        <div
                                          id={groupId}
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
                                                onClick={() =>
                                                  void handleSelectEffort(
                                                    profile,
                                                    model,
                                                    option.value,
                                                  )
                                                }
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
                                })}
                              </ul>
                            )}
                          </div>
                        )}
                      </div>
                    );
                  })}
                </div>
              )}
            </>
          )}

          {error && (
            <div
              role="alert"
              className="mt-1.5 rounded-sm bg-danger-soft px-2.5 py-1.5 text-meta text-danger"
            >
              {error.message}
            </div>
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
        </div>
      )}
    </div>
  );
}
