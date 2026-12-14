import ArrowLeft from "~icons/lucide/arrow-left";
import ChevronRight from "~icons/lucide/chevron-right";
import Search from "~icons/lucide/search";
import { useEffect, useId, useMemo, useState, useSyncExternalStore, type ReactNode } from "react";

import { cn } from "@/lib/cn";
import { tokenizeQuery } from "@/lib/search-query";
import type { ThemePreference } from "@/lib/theme";
import { Button } from "@/lib/ui/button";
import { SettingsGroup } from "@/shared/settings-group";
import type { IpcError, Platform } from "@/types/ipc-common";
import type {
  RevokeWorkspaceTrustInput,
  SaveSecurityPolicyInput,
  SecurityPolicyDto,
  SetWorkspaceContentTrustInput,
} from "@/types/ipc-policy";
import type {
  ReasoningEffort,
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SetCompactionSettingsInput,
  SetDefaultModelPolicyInput,
  SyncProviderModelsInput,
  SyncProviderModelsResult,
  TestProviderModelInput,
  TestProviderModelResult,
} from "@/types/ipc-provider";
import type { TerminalShellPreference, TerminalShellsDto } from "@/types/ipc-terminal";

import { CompactionSettingsGroup } from "./CompactionSettingsGroup";
import { ExecutionStepsGroup } from "./ExecutionStepsGroup";
import type { PromptAssetsSubTab } from "./prompts/prompt-asset-draft";
import { PromptAssetsSection } from "./prompts/PromptAssetsSection";
import type { PromptAssetsController } from "./prompts/use-prompt-assets";
import type { RefreshProviderModelsOutcome } from "./provider-profile-draft";
import { ProviderProfilesSection } from "./ProviderProfilesSection";
import { SecurityPolicySection } from "./SecurityPolicySection";
import {
  collectMatchedSettingsTabs,
  createVisitedTabsStore,
  evaluateSettingsSearch,
  SEARCH_EXAMPLE_KEYWORDS,
  SETTINGS_TABS,
  type SettingsTabId,
} from "./settings-index";
import { SettingsSidebar, SettingsTabIcon } from "./SettingsSidebar";
import { TerminalShellGroup } from "./TerminalShellGroup";
import { ThemePicker } from "./ThemePicker";

export type { SettingsTabId };

export interface SettingsAppearanceSlice {
  theme: ThemePreference;
  onThemeChange: (theme: ThemePreference) => void;
}

export interface SettingsRuntimeSlice {
  status: RuntimeStatusDto | null;
  loading?: boolean;
  error?: IpcError | null;
  onSaveProfile: (input: SaveProviderProfileInput) => Promise<RuntimeStatusDto>;
  onDeleteProfile: (profileId: string) => Promise<void>;
  onSyncModels: (input: SyncProviderModelsInput) => Promise<SyncProviderModelsResult>;
  onRefreshModels?: (profileId: string) => Promise<RefreshProviderModelsOutcome>;
  onTestModel?: (input: TestProviderModelInput) => Promise<TestProviderModelResult>;
  onSetMaxSteps?: (maxSteps: number | null) => Promise<void>;
  onSetCompactionSettings?: (
    input: SetCompactionSettingsInput,
  ) => Promise<RuntimeStatusDto | undefined>;
  onSetDefaultModelPolicy?: (
    input: SetDefaultModelPolicyInput,
  ) => Promise<RuntimeStatusDto | undefined>;
  onSetDefaultReasoningEffort?: (
    effort: ReasoningEffort | null,
  ) => Promise<RuntimeStatusDto | undefined>;
}

export interface SettingsSecuritySlice {
  policy: SecurityPolicyDto | null;
  loading?: boolean;
  error?: IpcError | null;
  onSavePolicy: (input: SaveSecurityPolicyInput) => Promise<void>;
  onRevokeWorkspaceTrust?: (input: RevokeWorkspaceTrustInput) => Promise<SecurityPolicyDto>;
  onSetWorkspaceContentTrust?: (
    input: SetWorkspaceContentTrustInput,
  ) => Promise<SecurityPolicyDto>;
}

export interface SettingsTerminalSlice {
  shells?: TerminalShellsDto | null;
  loading?: boolean;
  error?: IpcError | null;
  onSetShell?: (shell: TerminalShellPreference | null) => Promise<TerminalShellsDto | undefined>;
}

export interface SettingsViewProps {
  isDesktop: boolean;
  platform?: Platform | null;
  activeTab?: SettingsTabId;
  initialTab?: SettingsTabId;
  onTabChange?: (tab: SettingsTabId) => void;
  onBack?: () => void;
  // 由 src/app/ 经 slot 注入全局统一 40px TitleBar，遵守 features 之间互不依赖的分层约束。
  renderTopBar?: (leadingAction: ReactNode) => ReactNode;
  appearance: SettingsAppearanceSlice;
  runtime: SettingsRuntimeSlice;
  prompts?: PromptAssetsController;
  security: SettingsSecuritySlice;
  terminal?: SettingsTerminalSlice;
  // 由 src/app/ 经 slot 注入 AppInfoPanel，遵守 features 之间互不依赖的分层约束。
  aboutSlot: ReactNode;
}

const NOOP_ASYNC_VOID = async () => undefined;
const NOOP_REFRESH_MODELS = async (): Promise<RefreshProviderModelsOutcome> => ({
  status: "stale",
});

interface SearchCategoryHeaderProps {
  tabId: SettingsTabId;
  label: string;
  onJump: (tabId: SettingsTabId) => void;
}

function SearchCategoryHeader({ tabId, label, onJump }: SearchCategoryHeaderProps) {
  return (
    <div className="mb-2 flex items-center justify-between gap-2 px-1">
      <span className="inline-flex items-center gap-1.5 text-meta font-medium text-fg-secondary">
        <SettingsTabIcon tabId={tabId} />
        <span>{label}</span>
      </span>
      <Button
        variant="plain"
        size="xs"
        aria-label={`进入${label}分类`}
        title={`进入${label}`}
        className="gap-0.5 px-1.5"
        onClick={() => onJump(tabId)}
      >
        <span>查看全部</span>
        <ChevronRight size={13} strokeWidth={1.6} aria-hidden />
      </Button>
    </div>
  );
}

// 独立全页设置视图（patterns.md 第 7 节、T-062）：
// 右栏顶栏不再重复分类标题，正文保留单一清晰的大标题与单列分组内容；
// 5 个分类区块按需懒挂（首次访问或搜索命中时才挂载），挂载后以 hidden 保活以保留切 Tab 与搜索期间的未保存草稿。
export function SettingsView({
  isDesktop,
  platform = null,
  activeTab: controlledTab,
  initialTab = "general",
  onTabChange,
  onBack,
  renderTopBar,
  appearance,
  runtime,
  prompts,
  security,
  terminal,
  aboutSlot,
}: SettingsViewProps) {
  const [internalTab, setInternalTab] = useState<SettingsTabId>(initialTab);
  const [promptSubTab, setPromptSubTab] = useState<PromptAssetsSubTab>("presets");
  const [searchQuery, setSearchQuery] = useState("");
  const [visitedTabsStore] = useState(() => createVisitedTabsStore(controlledTab ?? initialTab));
  const visitedTabs = useSyncExternalStore(
    visitedTabsStore.subscribe,
    visitedTabsStore.getSnapshot,
  );
  const baseId = useId();

  const runtimeStatus = runtime.status;
  const runtimeLoading = runtime.loading ?? false;
  const runtimeError = runtime.error ?? null;
  const securityPolicy = security.policy;
  const securityPolicyLoading = security.loading ?? false;
  const securityPolicyError = security.error ?? null;
  const terminalShells = terminal?.shells ?? null;
  const terminalShellsLoading = terminal?.loading ?? false;
  const terminalShellsError = terminal?.error ?? null;

  const currentTab = controlledTab ?? internalTab;
  const trimmedQuery = searchQuery.trim();
  const isSearching = tokenizeQuery(searchQuery).length > 0;

  const profiles = useMemo(() => runtimeStatus?.profiles ?? [], [runtimeStatus]);
  const promptSnapshot = prompts?.snapshot ?? null;
  const searchMatch = useMemo(
    () => evaluateSettingsSearch(searchQuery, profiles, securityPolicy, promptSnapshot),
    [searchQuery, profiles, securityPolicy, promptSnapshot],
  );

  const showGeneral = isSearching ? searchMatch.general : currentTab === "general";
  const showGeneralAppearance = isSearching
    ? searchMatch.generalAppearance
    : currentTab === "general";
  const showGeneralExecution = isSearching
    ? searchMatch.generalExecution
    : currentTab === "general";
  const showGeneralCompaction = isSearching
    ? searchMatch.generalCompaction
    : currentTab === "general";
  const showGeneralTerminal = isSearching
    ? searchMatch.generalTerminal
    : currentTab === "general";
  const showProviders = isSearching ? searchMatch.providers : currentTab === "providers";
  const showPrompts = isSearching ? searchMatch.prompts : currentTab === "prompts";
  const showSecurity = isSearching
    ? searchMatch.securityMode ||
      searchMatch.securityProtectedPaths ||
      searchMatch.securityWorkspaceTrust
    : currentTab === "security";
  const showAbout = isSearching ? searchMatch.about : currentTab === "about";

  const mountGeneral = visitedTabs.has("general") || showGeneral;
  const mountProviders = visitedTabs.has("providers") || showProviders;
  const mountPrompts = visitedTabs.has("prompts") || showPrompts;
  const mountSecurity = visitedTabs.has("security") || showSecurity;
  const mountAbout = visitedTabs.has("about") || showAbout;

  useEffect(() => {
    const visibleTabs: SettingsTabId[] = [];
    if (showGeneral) visibleTabs.push("general");
    if (showProviders) visibleTabs.push("providers");
    if (showPrompts) visibleTabs.push("prompts");
    if (showSecurity) visibleTabs.push("security");
    if (showAbout) visibleTabs.push("about");
    if (visibleTabs.length > 0) {
      visitedTabsStore.markVisited(visibleTabs);
    }
  }, [visitedTabsStore, showGeneral, showProviders, showPrompts, showSecurity, showAbout]);

  const matchedCategoryCount =
    Number(showGeneral) +
    Number(showProviders) +
    Number(showPrompts) +
    Number(showSecurity) +
    Number(showAbout);
  const currentTabMeta =
    SETTINGS_TABS.find((tab) => tab.id === currentTab) ?? SETTINGS_TABS[0];

  function handleSearchQueryChange(nextQuery: string) {
    setSearchQuery(nextQuery);
    if (tokenizeQuery(nextQuery).length === 0) return;
    const matchedTabs = collectMatchedSettingsTabs(
      evaluateSettingsSearch(nextQuery, profiles, securityPolicy, promptSnapshot),
    );
    if (matchedTabs.length > 0) {
      visitedTabsStore.markVisited(matchedTabs);
    }
  }

  function selectTab(nextTab: SettingsTabId) {
    if (searchQuery !== "") {
      setSearchQuery("");
    }
    visitedTabsStore.markVisited([nextTab]);
    if (controlledTab === undefined) {
      setInternalTab(nextTab);
    }
    onTabChange?.(nextTab);
  }

  const leadingHeader = (
    <>
      {onBack && (
        <Button
          size="icon-md"
          aria-label="返回对话"
          title="返回对话"
          className="shrink-0"
          onClick={onBack}
        >
          <ArrowLeft size={16} strokeWidth={1.6} aria-hidden />
        </Button>
      )}
      <span data-tauri-drag-region className="truncate text-ui font-medium text-fg">
        设置
      </span>
    </>
  );

  return (
    <div className="flex h-full min-h-0 w-full flex-col overflow-hidden bg-surface-sidebar text-fg">
      {renderTopBar ? (
        renderTopBar(leadingHeader)
      ) : (
        <header
          data-tauri-drag-region
          className="flex h-10 shrink-0 items-center bg-surface-sidebar select-none"
        >
          <div
            data-tauri-drag-region
            className={cn(
              "flex h-full w-[220px] shrink-0 items-center gap-1.5 pr-2.5",
              platform === "macos" ? "pl-[72px]" : "pl-2.5",
            )}
          >
            {leadingHeader}
          </div>
        </header>
      )}

      <div className="flex min-h-0 min-w-0 flex-1 overflow-hidden">
        <SettingsSidebar
          baseId={baseId}
          currentTab={currentTab}
          isSearching={isSearching}
          searchQuery={searchQuery}
          onSearchQueryChange={handleSearchQueryChange}
          onSelectTab={selectTab}
        />

        {/* 与对话页同构的等高圆角嵌面（patterns.md 第 1、7 节）：顶栏位于外部，切页零跳动。 */}
        <div className="flex min-h-0 min-w-0 flex-1 pr-1.5 pb-1.5">
          <div
            data-canvas-sheet
            className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden rounded-sm bg-surface-canvas shadow-sheet"
          >
            <div
              data-canvas-scroll
              className="relative flex min-h-0 min-w-0 flex-1 flex-col overflow-y-auto"
            >
          <main className="flex flex-1 flex-col">
            <section
              aria-label="设置"
              className="mx-auto flex w-full max-w-[760px] flex-1 flex-col gap-6 px-6 pt-5 pb-12"
            >
              <header>
                <h1 className="text-title text-fg">
                  {isSearching ? "搜索结果" : (currentTabMeta?.label ?? "设置")}
                </h1>
                {isSearching && (
                  <p role="status" className="mt-1 text-ui text-fg-secondary">
                    {matchedCategoryCount > 0
                      ? `找到 ${matchedCategoryCount} 组与“${trimmedQuery}”相关的设置`
                      : `未找到与“${trimmedQuery}”相关的设置`}
                  </p>
                )}
              </header>

              {isSearching && matchedCategoryCount === 0 && (
                <div className="flex flex-1 flex-col items-center justify-center py-12 text-center">
                  <Search size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
                  <h2 className="mt-3 text-heading text-fg">未找到匹配的设置项</h2>
                  <p className="mt-1.5 max-w-[380px] text-ui text-fg-secondary">
                    可尝试搜索
                    {SEARCH_EXAMPLE_KEYWORDS.map((word) => `“${word}”`).join("、")}
                    等关键词
                  </p>
                  <Button
                    variant="outline"
                    size="md"
                    className="mt-4"
                    onClick={() => setSearchQuery("")}
                  >
                    清除搜索
                  </Button>
                </div>
              )}

              <div
                id={`${baseId}-panel-general`}
                role="tabpanel"
                aria-labelledby={`${baseId}-tab-general`}
                hidden={!showGeneral}
                className="space-y-6"
              >
                {mountGeneral && (
                  <>
                    {isSearching && (
                      <SearchCategoryHeader tabId="general" label="通用" onJump={selectTab} />
                    )}
                    {/* 通用页首次挂载后各分组以 hidden 切换显隐，确保搜索过滤与切 Tab 期间不丢失未保存状态。 */}
                    <div hidden={!showGeneralAppearance}>
                      <SettingsGroup title="外观">
                        <ThemePicker value={appearance.theme} onChange={appearance.onThemeChange} />
                      </SettingsGroup>
                    </div>
                    <div hidden={!showGeneralExecution}>
                      <ExecutionStepsGroup
                        isDesktop={isDesktop}
                        runtimeStatus={runtimeStatus}
                        runtimeLoading={runtimeLoading}
                        onSetMaxSteps={runtime.onSetMaxSteps ?? NOOP_ASYNC_VOID}
                      />
                    </div>
                    <div hidden={!showGeneralCompaction}>
                      <CompactionSettingsGroup
                        isDesktop={isDesktop}
                        runtimeStatus={runtimeStatus}
                        runtimeLoading={runtimeLoading}
                        onSetCompactionSettings={runtime.onSetCompactionSettings ?? NOOP_ASYNC_VOID}
                      />
                    </div>
                    <div hidden={!showGeneralTerminal}>
                      <TerminalShellGroup
                        isDesktop={isDesktop}
                        terminalShells={terminalShells}
                        terminalShellsLoading={terminalShellsLoading}
                        terminalShellsError={terminalShellsError}
                        onSetTerminalShell={terminal?.onSetShell ?? NOOP_ASYNC_VOID}
                      />
                    </div>
                  </>
                )}
              </div>

              <div
                id={`${baseId}-panel-providers`}
                role="tabpanel"
                aria-labelledby={`${baseId}-tab-providers`}
                hidden={!showProviders}
              >
                {mountProviders && (
                  <>
                    {isSearching && (
                      <SearchCategoryHeader tabId="providers" label="模型广场" onJump={selectTab} />
                    )}
                    <ProviderProfilesSection
                      isDesktop={isDesktop}
                      runtimeStatus={runtimeStatus}
                      runtimeLoading={runtimeLoading}
                      runtimeError={runtimeError}
                      searchQuery={isSearching ? searchQuery : ""}
                      onSaveProfile={runtime.onSaveProfile}
                      onDeleteProfile={runtime.onDeleteProfile}
                      onSyncModels={runtime.onSyncModels}
                      onRefreshModels={runtime.onRefreshModels ?? NOOP_REFRESH_MODELS}
                      {...(runtime.onTestModel ? { onTestModel: runtime.onTestModel } : {})}
                      onSetDefaultModelPolicy={runtime.onSetDefaultModelPolicy ?? NOOP_ASYNC_VOID}
                      onSetDefaultReasoningEffort={
                        runtime.onSetDefaultReasoningEffort ?? NOOP_ASYNC_VOID
                      }
                    />
                  </>
                )}
              </div>

              <div
                id={`${baseId}-panel-prompts`}
                role="tabpanel"
                aria-labelledby={`${baseId}-tab-prompts`}
                hidden={!showPrompts}
              >
                {mountPrompts && (
                  <>
                    {isSearching && (
                      <SearchCategoryHeader
                        tabId="prompts"
                        label="指令与技能"
                        onJump={() => {
                          const matchedSubTabs: PromptAssetsSubTab[] = [];
                          if (searchMatch.promptsPresets) matchedSubTabs.push("presets");
                          if (searchMatch.promptsRules) matchedSubTabs.push("rules");
                          if (searchMatch.promptsSkills) matchedSubTabs.push("skills");
                          if (searchMatch.promptsTemplates) matchedSubTabs.push("templates");
                          const targetSubTab = matchedSubTabs[0];
                          if (targetSubTab && !matchedSubTabs.includes(promptSubTab)) {
                            setPromptSubTab(targetSubTab);
                          }
                          selectTab("prompts");
                        }}
                      />
                    )}
                    <PromptAssetsSection
                      controller={prompts}
                      isDesktop={isDesktop}
                      active={showPrompts}
                      subTab={promptSubTab}
                      onSubTabChange={setPromptSubTab}
                      searchMatchHint={
                        isSearching
                          ? {
                              presets: searchMatch.promptsPresets,
                              rules: searchMatch.promptsRules,
                              skills: searchMatch.promptsSkills,
                              templates: searchMatch.promptsTemplates,
                            }
                          : null
                      }
                    />
                  </>
                )}
              </div>

              <div
                id={`${baseId}-panel-security`}
                role="tabpanel"
                aria-labelledby={`${baseId}-tab-security`}
                hidden={!showSecurity}
              >
                {mountSecurity && (
                  <>
                    {isSearching && (
                      <SearchCategoryHeader
                        tabId="security"
                        label="安全与权限"
                        onJump={selectTab}
                      />
                    )}
                    <SecurityPolicySection
                      isDesktop={isDesktop}
                      policy={securityPolicy}
                      policyLoading={securityPolicyLoading}
                      policyError={securityPolicyError}
                      searchQuery={isSearching ? searchQuery : ""}
                      onSavePolicy={security.onSavePolicy}
                      {...(security.onRevokeWorkspaceTrust
                        ? { onRevokeWorkspaceTrust: security.onRevokeWorkspaceTrust }
                        : {})}
                      {...(security.onSetWorkspaceContentTrust
                        ? { onSetWorkspaceContentTrust: security.onSetWorkspaceContentTrust }
                        : {})}
                    />
                  </>
                )}
              </div>

              <div
                id={`${baseId}-panel-about`}
                role="tabpanel"
                aria-labelledby={`${baseId}-tab-about`}
                hidden={!showAbout}
              >
                {mountAbout && (
                  <>
                    {isSearching && (
                      <SearchCategoryHeader tabId="about" label="关于" onJump={selectTab} />
                    )}
                    {aboutSlot}
                  </>
                )}
              </div>
            </section>
          </main>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
