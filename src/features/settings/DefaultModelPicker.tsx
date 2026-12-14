import Check from "~icons/lucide/check";
import ChevronsUpDown from "~icons/lucide/chevrons-up-down";
import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
} from "react";
import { createPortal } from "react-dom";

import { cn } from "@/lib/cn";
import { matchesQuery, tokenizeQuery } from "@/lib/search-query";
import { Button } from "@/lib/ui/button";
import { CONTROL_WIDTH_CLASS } from "@/lib/ui/control-width";
import { computeMenuPlacement, type MenuPlacement } from "@/lib/ui/popover-placement";
import { SearchField } from "@/lib/ui/search-field";
import { useDismissibleLayer } from "@/lib/ui/use-dismissible-layer";
import { ModelName } from "@/shared/model-name";
import { ProviderIcon } from "@/shared/provider-icon";
import { profileAvailableModels } from "@/shared/provider-models";
import type { ModelRefDto, ProviderProfileDto } from "@/types/ipc-provider";

import { findDuplicateModelNames, resolveProviderDisplayLabels } from "./provider-model-labels";
import { formatCustomHost } from "./provider-profile-draft";

export interface DefaultModelPickerProps {
  id?: string;
  "aria-describedby"?: string;
  value: ModelRefDto | null;
  profiles: readonly ProviderProfileDto[];
  disabled?: boolean;
  placeholder?: string;
  onSelect: (ref: ModelRefDto) => void;
}

interface FlatPickerItem {
  profile: ProviderProfileDto;
  providerLabel: string;
  model: string;
  flatIndex: number;
}

interface GroupedPickerSection {
  profile: ProviderProfileDto;
  providerLabel: string;
  items: FlatPickerItem[];
}

export function DefaultModelPicker({
  id,
  "aria-describedby": ariaDescribedBy,
  value,
  profiles,
  disabled = false,
  placeholder = "请选择默认模型",
  onSelect,
}: DefaultModelPickerProps) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [highlightedIndex, setHighlightedIndex] = useState(-1);
  const [placement, setPlacement] = useState<MenuPlacement | null>(null);

  const triggerRef = useRef<HTMLButtonElement>(null);
  const popoverRef = useRef<HTMLDivElement>(null);
  const searchInputRef = useRef<HTMLInputElement>(null);
  const listboxRef = useRef<HTMLDivElement>(null);
  const listboxId = useId();
  const baseGroupId = useId();

  if (disabled && open) {
    setOpen(false);
    setQuery("");
    setHighlightedIndex(-1);
  }

  const effectiveOpen = open && !disabled;

  const providerLabels = useMemo(() => resolveProviderDisplayLabels(profiles), [profiles]);

  const allEntries = useMemo(() => {
    const out: Array<{ profile: ProviderProfileDto; providerLabel: string; model: string }> = [];
    for (const profile of profiles) {
      const providerLabel = providerLabels.get(profile.id) ?? profile.name;
      for (const model of profileAvailableModels(profile)) {
        out.push({ profile, providerLabel, model });
      }
    }
    return out;
  }, [profiles, providerLabels]);

  const duplicateModelNames = useMemo(
    () => findDuplicateModelNames(allEntries),
    [allEntries],
  );

  const { filteredGroups, flatItems } = useMemo(() => {
    const hasQuery = tokenizeQuery(query).length > 0;
    const groups = new Map<string, GroupedPickerSection>();
    const items: FlatPickerItem[] = [];

    for (const entry of allEntries) {
      if (
        hasQuery &&
        !matchesQuery(
          query,
          entry.model,
          entry.providerLabel,
          entry.profile.name,
          entry.profile.id,
          entry.profile.preset,
          entry.profile.baseUrl ? formatCustomHost(entry.profile.baseUrl) : undefined,
        )
      ) {
        continue;
      }
      const flatItem: FlatPickerItem = {
        profile: entry.profile,
        providerLabel: entry.providerLabel,
        model: entry.model,
        flatIndex: items.length,
      };
      items.push(flatItem);
      let section = groups.get(entry.profile.id);
      if (!section) {
        section = {
          profile: entry.profile,
          providerLabel: entry.providerLabel,
          items: [],
        };
        groups.set(entry.profile.id, section);
      }
      section.items.push(flatItem);
    }

    return { filteredGroups: [...groups.values()], flatItems: items };
  }, [allEntries, query]);

  const selectedEntry = useMemo(() => {
    if (!value) return null;
    return (
      allEntries.find(
        (entry) => entry.profile.id === value.profileId && entry.model === value.model,
      ) ?? null
    );
  }, [allEntries, value]);

  const effectiveHighlightedIndex = (() => {
    if (flatItems.length === 0) return -1;
    if (highlightedIndex >= 0 && highlightedIndex < flatItems.length) {
      return highlightedIndex;
    }
    if (value) {
      const idx = flatItems.findIndex(
        (item) => item.profile.id === value.profileId && item.model === value.model,
      );
      if (idx >= 0) return idx;
    }
    return 0;
  })();

  const closePopover = useCallback((restoreFocus: boolean) => {
    setOpen(false);
    setQuery("");
    setHighlightedIndex(-1);
    if (restoreFocus) {
      triggerRef.current?.focus();
    }
  }, []);

  const openPopover = useCallback(() => {
    if (disabled) return;
    const triggerEl = triggerRef.current;
    if (triggerEl) {
      setPlacement(
        computeMenuPlacement(triggerEl.getBoundingClientRect(), 0, {
          minWidthFloor: 320,
          maxHeight: 320,
        }),
      );
    }
    setQuery("");
    setHighlightedIndex(-1);
    setOpen(true);
  }, [disabled]);

  const selectItem = useCallback(
    (item: FlatPickerItem) => {
      closePopover(true);
      onSelect({ profileId: item.profile.id, model: item.model });
    },
    [closePopover, onSelect],
  );

  useLayoutEffect(() => {
    if (!effectiveOpen) return;
    const triggerEl = triggerRef.current;
    const popoverEl = popoverRef.current;
    if (triggerEl && popoverEl) {
      const next = computeMenuPlacement(
        triggerEl.getBoundingClientRect(),
        popoverEl.getBoundingClientRect().width,
        { minWidthFloor: 320, maxHeight: 320 },
      );
      setPlacement(next);
    }
    searchInputRef.current?.focus({ preventScroll: true });
  }, [effectiveOpen]);

  useEffect(() => {
    if (!effectiveOpen || effectiveHighlightedIndex < 0) return;
    const node = listboxRef.current?.querySelector<HTMLElement>(
      `[data-picker-index="${effectiveHighlightedIndex}"]`,
    );
    node?.scrollIntoView?.({ block: "nearest" });
  }, [effectiveOpen, effectiveHighlightedIndex]);

  useDismissibleLayer({
    open: effectiveOpen,
    refs: [triggerRef, popoverRef],
    onDismiss: (reason) => {
      if (
        reason === "escape" &&
        document.activeElement === searchInputRef.current &&
        query !== ""
      ) {
        setQuery("");
        setHighlightedIndex(0);
        return;
      }
      closePopover(reason === "escape");
    },
  });

  useEffect(() => {
    if (!effectiveOpen) return;
    const handleReposition = (event: Event) => {
      const target = event.target;
      if (target instanceof Node && popoverRef.current?.contains(target)) return;
      const triggerEl = triggerRef.current;
      if (!triggerEl) {
        closePopover(false);
        return;
      }
      const rect = triggerEl.getBoundingClientRect();
      if (rect.bottom < 0 || rect.top > window.innerHeight) {
        closePopover(false);
        return;
      }
      const popoverWidth = popoverRef.current?.getBoundingClientRect().width ?? 0;
      setPlacement(
        computeMenuPlacement(rect, popoverWidth, { minWidthFloor: 320, maxHeight: 320 }),
      );
    };
    window.addEventListener("resize", handleReposition);
    window.addEventListener("scroll", handleReposition, true);
    return () => {
      window.removeEventListener("resize", handleReposition);
      window.removeEventListener("scroll", handleReposition, true);
    };
  }, [closePopover, effectiveOpen]);

  function handleTriggerKeyDown(event: ReactKeyboardEvent<HTMLButtonElement>) {
    if (disabled) return;
    if (!effectiveOpen) {
      if (
        event.key === "ArrowDown" ||
        event.key === "ArrowUp" ||
        event.key === " " ||
        (event.key === "Enter" && !event.nativeEvent.isComposing)
      ) {
        event.preventDefault();
        openPopover();
      }
      return;
    }
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      closePopover(true);
    } else if (event.key === "Tab") {
      closePopover(false);
    }
  }

  function handlePopoverKeyDown(event: ReactKeyboardEvent<HTMLDivElement>) {
    if (!effectiveOpen) return;
    if (event.key === "Tab") {
      const tabbables = popoverRef.current
        ? Array.from(
            popoverRef.current.querySelectorAll<HTMLElement>(
              'input:not([disabled]), button:not([disabled]), [tabindex]:not([tabindex="-1"])',
            ),
          )
        : [];
      const atBoundary =
        tabbables.length === 0 ||
        (event.shiftKey
          ? event.target === tabbables[0]
          : event.target === tabbables[tabbables.length - 1]);
      if (atBoundary) {
        closePopover(false);
      }
      return;
    }
    if (flatItems.length === 0) return;
    if (event.key === "ArrowDown") {
      event.preventDefault();
      const base = effectiveHighlightedIndex >= 0 ? effectiveHighlightedIndex : -1;
      setHighlightedIndex((base + 1) % flatItems.length);
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      const base = effectiveHighlightedIndex >= 0 ? effectiveHighlightedIndex : 0;
      setHighlightedIndex((base - 1 + flatItems.length) % flatItems.length);
    } else if (
      event.key === "Enter" &&
      !event.nativeEvent.isComposing &&
      !(event.target instanceof Element && event.target.closest("button")) &&
      (event.target === searchInputRef.current ||
        (event.target instanceof Node && listboxRef.current?.contains(event.target)))
    ) {
      const target =
        effectiveHighlightedIndex >= 0 ? flatItems[effectiveHighlightedIndex] : undefined;
      if (target) {
        event.preventDefault();
        selectItem(target);
      }
    }
  }

  const trimmedQuery = query.trim();
  const activeDescendantId =
    effectiveOpen && effectiveHighlightedIndex >= 0
      ? `${listboxId}-opt-${effectiveHighlightedIndex}`
      : undefined;

  return (
    <>
      <button
        ref={triggerRef}
        id={id}
        type="button"
        role="combobox"
        aria-describedby={ariaDescribedBy}
        aria-haspopup="listbox"
        aria-expanded={effectiveOpen}
        aria-controls={effectiveOpen ? listboxId : undefined}
        aria-activedescendant={activeDescendantId}
        data-control-width="field"
        disabled={disabled}
        title={
          selectedEntry
            ? `${selectedEntry.providerLabel} · ${selectedEntry.model}`
            : undefined
        }
        onClick={() => (effectiveOpen ? closePopover(false) : openPopover())}
        onKeyDown={handleTriggerKeyDown}
        className={cn(
          "inline-flex h-8 items-center justify-between gap-2 rounded-sm border border-border-strong bg-surface-canvas px-2.5 text-left text-ui transition-colors duration-140 ease-apple select-none",
          "hover:bg-fill-hover focus-visible:border-accent focus-visible:ring-1 focus-visible:ring-accent focus-visible:outline-none",
          "disabled:pointer-events-none disabled:opacity-50",
          selectedEntry ? "text-fg" : "text-fg-secondary",
          CONTROL_WIDTH_CLASS.field,
        )}
      >
        <span className="flex min-w-0 flex-1 items-center gap-2">
          {selectedEntry && (
            <ProviderIcon
              preset={selectedEntry.profile.preset}
              size={14}
              className="shrink-0 text-fg-secondary"
            />
          )}
          <span className="min-w-0 flex-1 truncate">
            {selectedEntry ? selectedEntry.model : placeholder}
          </span>
        </span>
        <ChevronsUpDown
          size={14}
          strokeWidth={1.6}
          aria-hidden
          className="shrink-0 text-fg-secondary"
        />
      </button>

      {effectiveOpen &&
        placement &&
        createPortal(
          <div
            ref={popoverRef}
            onKeyDown={handlePopoverKeyDown}
            style={{
              top: placement.top,
              bottom: placement.bottom,
              left: placement.left,
              minWidth: placement.minWidth,
              maxHeight: placement.maxHeight,
            }}
            className="fixed z-50 flex max-w-[calc(100vw-1rem)] flex-col overflow-hidden rounded-md bg-surface-raised shadow-popover"
          >
            <div className="shrink-0 border-b border-hairline p-1.5">
              <SearchField
                inputRef={searchInputRef}
                value={query}
                onValueChange={(next) => {
                  setQuery(next);
                  setHighlightedIndex(0);
                }}
                aria-label="搜索默认模型"
                clearLabel="清空默认模型搜索"
                placeholder="搜索模型或服务商…"
                size="sm"
                surface="subtle"
                preventEnterSubmit
              />
            </div>

            <div
              ref={listboxRef}
              id={listboxId}
              role="listbox"
              aria-label="可选默认模型"
              className="min-h-0 flex-1 overflow-y-auto p-1"
            >
              {filteredGroups.length === 0 ? (
                <div className="flex flex-col items-center justify-center gap-1.5 px-3 py-5 text-center">
                  <span className="max-w-full text-meta text-fg-secondary break-all">
                    {trimmedQuery
                      ? `未找到匹配“${trimmedQuery}”的模型`
                      : "暂无可选模型，请先为服务商同步或添加模型"}
                  </span>
                  {trimmedQuery && (
                    <Button
                      variant="plain"
                      size="xs"
                      onClick={() => {
                        setQuery("");
                        setHighlightedIndex(0);
                        searchInputRef.current?.focus();
                      }}
                    >
                      清空筛选
                    </Button>
                  )}
                </div>
              ) : (
                filteredGroups.map((group) => {
                  const groupLabelId = `${baseGroupId}-${group.profile.id}`;
                  return (
                    <div
                      key={group.profile.id}
                      role="group"
                      aria-labelledby={groupLabelId}
                      className="mt-1.5 first:mt-0"
                    >
                      <div
                        id={groupLabelId}
                        className="flex items-center justify-between gap-2 px-2 py-1 text-meta font-medium text-fg-secondary"
                      >
                        <span className="flex min-w-0 items-center gap-1.5">
                          <ProviderIcon
                            preset={group.profile.preset}
                            size={13}
                            className="shrink-0"
                          />
                          <span className="truncate">{group.providerLabel}</span>
                        </span>
                        {!group.profile.apiKeyConfigured && (
                          <span className="shrink-0 text-warning">未配密钥</span>
                        )}
                      </div>

                      {group.items.map((item) => {
                        const isSelected =
                          value?.profileId === group.profile.id && value?.model === item.model;
                        const isHighlighted = item.flatIndex === effectiveHighlightedIndex;
                        const isDuplicate = duplicateModelNames.has(item.model);
                        return (
                          <div
                            key={`${group.profile.id}::${item.model}`}
                            id={`${listboxId}-opt-${item.flatIndex}`}
                            data-picker-index={item.flatIndex}
                            role="option"
                            aria-selected={isSelected}
                            onMouseDown={(event) => event.preventDefault()}
                            onMouseEnter={() => setHighlightedIndex(item.flatIndex)}
                            onClick={() => selectItem(item)}
                            className={cn(
                              "flex w-full cursor-pointer items-center justify-between gap-2 rounded-sm px-2 py-1.5 text-left text-ui transition-colors duration-140 ease-apple select-none",
                              isSelected
                                ? "bg-fill-selected font-medium text-fg"
                                : isHighlighted
                                  ? "bg-fill-hover text-fg"
                                  : "text-fg hover:bg-fill-hover",
                            )}
                          >
                            <span className="flex min-w-0 flex-1 items-center gap-1.5">
                              <span className="flex size-3.5 shrink-0 items-center justify-center">
                                {isSelected && (
                                  <Check size={13} strokeWidth={1.8} aria-hidden />
                                )}
                              </span>
                              <ModelName
                                model={item.model}
                                selected={isSelected}
                                className="min-w-0 flex-1"
                              />
                            </span>
                            {isDuplicate && (
                              <span className="max-w-[140px] shrink-0 truncate text-meta text-fg-secondary">
                                {group.providerLabel}
                              </span>
                            )}
                          </div>
                        );
                      })}
                    </div>
                  );
                })
              )}
            </div>
          </div>,
          document.body,
        )}
    </>
  );
}
