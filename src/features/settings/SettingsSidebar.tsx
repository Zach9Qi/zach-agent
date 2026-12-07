import {
  ArrowLeft,
  Blocks,
  Info,
  Search,
  Shield,
  SlidersHorizontal,
  X,
} from "lucide-react";
import { useRef, type KeyboardEvent } from "react";

import { cn } from "@/lib/cn";
import { Button } from "@/lib/ui/button";
import type { Platform } from "@/types/ipc-common";

import { SETTINGS_TABS, type SettingsTabId } from "./settings-index";

const NAV_ICON = { size: 16, strokeWidth: 1.6, "aria-hidden": true } as const;

export function SettingsTabIcon({ tabId }: { tabId: SettingsTabId }) {
  switch (tabId) {
    case "general":
      return <SlidersHorizontal {...NAV_ICON} />;
    case "providers":
      return <Blocks {...NAV_ICON} />;
    case "security":
      return <Shield {...NAV_ICON} />;
    case "about":
      return <Info {...NAV_ICON} />;
  }
}

export interface SettingsSidebarProps {
  baseId: string;
  platform: Platform | null;
  currentTab: SettingsTabId;
  isSearching: boolean;
  searchQuery: string;
  onSearchQueryChange: (next: string) => void;
  onSelectTab: (nextTab: SettingsTabId) => void;
  onBack?: () => void;
}

export function SettingsSidebar({
  baseId,
  platform,
  currentTab,
  isSearching,
  searchQuery,
  onSearchQueryChange,
  onSelectTab,
  onBack,
}: SettingsSidebarProps) {
  const tabRefs = useRef<Record<SettingsTabId, HTMLButtonElement | null>>({
    general: null,
    providers: null,
    security: null,
    about: null,
  });

  function handleTabKeyDown(event: KeyboardEvent<HTMLButtonElement>, index: number) {
    let nextIndex: number | null = null;
    if (event.key === "ArrowDown") {
      nextIndex = (index + 1) % SETTINGS_TABS.length;
    } else if (event.key === "ArrowUp") {
      nextIndex = (index - 1 + SETTINGS_TABS.length) % SETTINGS_TABS.length;
    } else if (event.key === "Home") {
      nextIndex = 0;
    } else if (event.key === "End") {
      nextIndex = SETTINGS_TABS.length - 1;
    }
    if (nextIndex === null) return;
    event.preventDefault();
    const target = SETTINGS_TABS[nextIndex];
    if (!target) return;
    onSelectTab(target.id);
    tabRefs.current[target.id]?.focus();
  }

  return (
    <nav
      aria-label="设置导航"
      className="flex h-full w-[232px] shrink-0 flex-col border-r border-hairline bg-surface-sidebar select-none"
    >
      <div
        data-tauri-drag-region
        className={cn(
          "flex h-11 shrink-0 items-center gap-1.5 pr-2.5",
          // macOS 原生 Overlay 交通灯嵌在左栏左上角，预留 72px 安全距。
          platform === "macos" ? "pl-[72px]" : "pl-2.5",
        )}
      >
        {onBack && (
          <Button
            aria-label="返回对话"
            title="返回对话"
            className="size-7 shrink-0"
            onClick={onBack}
          >
            <ArrowLeft size={16} strokeWidth={1.6} aria-hidden />
          </Button>
        )}
        <span data-tauri-drag-region className="truncate text-ui font-medium text-fg">
          设置
        </span>
      </div>

      <div className="px-2.5 pt-1 pb-2.5">
        <div className="relative flex items-center">
          <Search
            size={14}
            strokeWidth={1.6}
            aria-hidden
            className="pointer-events-none absolute left-2.5 text-fg-secondary"
          />
          <input
            type="text"
            role="searchbox"
            aria-label="搜索设置"
            value={searchQuery}
            onChange={(event) => onSearchQueryChange(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Escape" && searchQuery !== "") {
                event.preventDefault();
                event.stopPropagation();
                onSearchQueryChange("");
              }
            }}
            placeholder="搜索设置"
            className="h-8 w-full rounded-sm border border-hairline bg-surface-canvas pr-7 pl-8 text-ui text-fg placeholder:text-fg-tertiary transition-colors duration-140 ease-apple hover:border-border-strong focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
          />
          {searchQuery !== "" && (
            <Button
              aria-label="清空搜索词"
              title="清空搜索词"
              className="absolute right-1 size-6 rounded-xs"
              onClick={() => onSearchQueryChange("")}
            >
              <X size={13} strokeWidth={1.6} aria-hidden />
            </Button>
          )}
        </div>
      </div>

      <div
        role="tablist"
        aria-label="设置分类"
        aria-orientation="vertical"
        className="flex-1 space-y-0.5 overflow-y-auto px-2 pb-3"
      >
        {SETTINGS_TABS.map((tab, index) => {
          const selected = !isSearching && currentTab === tab.id;
          return (
            <button
              key={tab.id}
              ref={(node) => {
                tabRefs.current[tab.id] = node;
              }}
              id={`${baseId}-tab-${tab.id}`}
              type="button"
              role="tab"
              aria-selected={currentTab === tab.id}
              aria-controls={`${baseId}-panel-${tab.id}`}
              tabIndex={currentTab === tab.id ? 0 : -1}
              onClick={() => onSelectTab(tab.id)}
              onKeyDown={(event) => handleTabKeyDown(event, index)}
              className={cn(
                "flex h-[34px] w-full min-w-0 items-center gap-2 rounded-sm px-2.5 text-left text-ui transition-colors duration-140 ease-apple",
                "focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none",
                selected
                  ? "bg-fill-selected font-medium text-fg"
                  : "text-fg-secondary hover:bg-fill-hover hover:text-fg",
              )}
            >
              <SettingsTabIcon tabId={tab.id} />
              <span className="min-w-0 flex-1 truncate">{tab.label}</span>
            </button>
          );
        })}
      </div>
    </nav>
  );
}
