import Blocks from "~icons/lucide/blocks";
import FileText from "~icons/lucide/file-text";
import Info from "~icons/lucide/info";
import Shield from "~icons/lucide/shield";
import SlidersHorizontal from "~icons/lucide/sliders-horizontal";
import { useRef, type KeyboardEvent } from "react";

import { cn } from "@/lib/cn";
import { SearchField } from "@/lib/ui/search-field";

import { SETTINGS_TABS, type SettingsTabId } from "./settings-index";

const NAV_ICON = { size: 16, strokeWidth: 1.6, "aria-hidden": true } as const;

export function SettingsTabIcon({ tabId, active = false }: { tabId: SettingsTabId; active?: boolean }) {
  const iconProps = active ? { ...NAV_ICON, className: "shrink-0 text-accent" } : NAV_ICON;
  switch (tabId) {
    case "general":
      return <SlidersHorizontal {...iconProps} />;
    case "providers":
      return <Blocks {...iconProps} />;
    case "prompts":
      return <FileText {...iconProps} />;
    case "security":
      return <Shield {...iconProps} />;
    case "about":
      return <Info {...iconProps} />;
  }
}

export interface SettingsSidebarProps {
  baseId: string;
  currentTab: SettingsTabId;
  isSearching: boolean;
  searchQuery: string;
  onSearchQueryChange: (next: string) => void;
  onSelectTab: (nextTab: SettingsTabId) => void;
}

// 与对话主侧栏同宽（220px）的设置分类导航，紧贴统一 40px 顶栏下方，切页零跳动。
export function SettingsSidebar({
  baseId,
  currentTab,
  isSearching,
  searchQuery,
  onSearchQueryChange,
  onSelectTab,
}: SettingsSidebarProps) {
  const tabRefs = useRef<Record<SettingsTabId, HTMLButtonElement | null>>({
    general: null,
    providers: null,
    prompts: null,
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
      className="flex h-full w-[220px] shrink-0 flex-col bg-surface-sidebar select-none"
    >
      <div className="px-2.5 pt-0.5 pb-2.5">
        <SearchField
          value={searchQuery}
          onValueChange={onSearchQueryChange}
          aria-label="搜索设置"
          clearLabel="清空搜索词"
          placeholder="搜索设置"
          size="md"
          surface="canvas"
        />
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
                  ? "bg-surface-raised font-medium text-fg shadow-card"
                  : "text-fg-secondary hover:bg-fill-hover hover:text-fg",
              )}
            >
              <SettingsTabIcon tabId={tab.id} active={selected} />
              <span className="min-w-0 flex-1 truncate">{tab.label}</span>
            </button>
          );
        })}
      </div>
    </nav>
  );
}
