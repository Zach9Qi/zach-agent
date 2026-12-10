import { ChevronRight, Search } from "lucide-react";
import { useId, useMemo, useState, type ReactNode } from "react";

import { tokenizeQuery } from "@/lib/search-query";
import type { ThemePreference } from "@/lib/theme";
import { Button } from "@/lib/ui/button";
import { SettingsGroup } from "@/shared/settings-group";
import type { IpcError, Platform } from "@/types/ipc-common";
import type { SaveSecurityPolicyInput, SecurityPolicyDto } from "@/types/ipc-policy";
import type {
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SyncProviderModelsInput,
  SyncProviderModelsResult,
  TestProviderModelInput,
  TestProviderModelResult,
} from "@/types/ipc-provider";
import type { TerminalShellPreference, TerminalShellsDto } from "@/types/ipc-terminal";

import { ExecutionStepsGroup } from "./ExecutionStepsGroup";
import type { RefreshProviderModelsOutcome } from "./provider-profile-draft";
import { ProviderProfilesSection } from "./ProviderProfilesSection";
import { SecurityPolicySection } from "./SecurityPolicySection";
import {
  evaluateSettingsSearch,
  SEARCH_EXAMPLE_KEYWORDS,
  SETTINGS_TABS,
  type SettingsTabId,
} from "./settings-index";
import { SettingsSidebar, SettingsTabIcon } from "./SettingsSidebar";
import { TerminalShellGroup } from "./TerminalShellGroup";
import { ThemePicker } from "./ThemePicker";

export type { SettingsTabId };

export interface SettingsViewProps {
  theme: ThemePreference;
  onThemeChange: (theme: ThemePreference) => void;
  isDesktop: boolean;
  platform?: Platform | null;
  activeTab?: SettingsTabId;
  initialTab?: SettingsTabId;
  onTabChange?: (tab: SettingsTabId) => void;
  onBack?: () => void;
  // 由 src/app/ 经 slot 注入 TitleBar，遵守 features 之间互不依赖的分层约束。
  renderTopBar?: (title: string) => ReactNode;
  runtimeStatus: RuntimeStatusDto | null;
  runtimeLoading?: boolean;
  runtimeError?: IpcError | null;
  securityPolicy: SecurityPolicyDto | null;
  securityPolicyLoading?: boolean;
  securityPolicyError?: IpcError | null;
  terminalShells?: TerminalShellsDto | null;
  terminalShellsLoading?: boolean;
  terminalShellsError?: IpcError | null;
  onSaveProfile: (input: SaveProviderProfileInput) => Promise<RuntimeStatusDto>;
  onDeleteProfile: (profileId: string) => Promise<void>;
  onSyncModels: (input: SyncProviderModelsInput) => Promise<SyncProviderModelsResult>;
  onRefreshModels?: (profileId: string) => Promise<RefreshProviderModelsOutcome>;
  onTestModel?: (input: TestProviderModelInput) => Promise<TestProviderModelResult>;
  onSetMaxSteps?: (maxSteps: number | null) => Promise<void>;
  onSetTerminalShell?: (
    shell: TerminalShellPreference | null,
  ) => Promise<TerminalShellsDto | undefined>;
  onSaveSecurityPolicy: (input: SaveSecurityPolicyInput) => Promise<void>;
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
// 右栏顶栏不再重复分类标题，正文保留单一清晰的大标题与 680px 单列分组内容；
// 4 个分类区块常驻挂载以保留切 Tab 与搜索过程中的未保存草稿。
export function SettingsView({
  theme,
  onThemeChange,
  isDesktop,
  platform = null,
  activeTab: controlledTab,
  initialTab = "general",
  onTabChange,
  onBack,
  renderTopBar,
  runtimeStatus,
  runtimeLoading = false,
  runtimeError = null,
  securityPolicy,
  securityPolicyLoading = false,
  securityPolicyError = null,
  terminalShells = null,
  terminalShellsLoading = false,
  terminalShellsError = null,
  onSaveProfile,
  onDeleteProfile,
  onSyncModels,
  onRefreshModels = NOOP_REFRESH_MODELS,
  onTestModel,
  onSetMaxSteps = NOOP_ASYNC_VOID,
  onSetTerminalShell = NOOP_ASYNC_VOID,
  onSaveSecurityPolicy,
  aboutSlot,
}: SettingsViewProps) {
  const [internalTab, setInternalTab] = useState<SettingsTabId>(initialTab);
  const [searchQuery, setSearchQuery] = useState("");
  const baseId = useId();

  const currentTab = controlledTab ?? internalTab;
  const trimmedQuery = searchQuery.trim();
  const isSearching = tokenizeQuery(searchQuery).length > 0;

  const profiles = useMemo(() => runtimeStatus?.profiles ?? [], [runtimeStatus]);
  const searchMatch = useMemo(
    () => evaluateSettingsSearch(searchQuery, profiles, securityPolicy),
    [searchQuery, profiles, securityPolicy],
  );

  const showGeneral = isSearching ? searchMatch.general : currentTab === "general";
  const showGeneralAppearance = isSearching
    ? searchMatch.generalAppearance
    : currentTab === "general";
  const showGeneralExecution = isSearching
    ? searchMatch.generalExecution
    : currentTab === "general";
  const showGeneralTerminal = isSearching
    ? searchMatch.generalTerminal
    : currentTab === "general";
  const showProviders = isSearching ? searchMatch.providers : currentTab === "providers";
  const showSecurity = isSearching
    ? searchMatch.securityBuiltin ||
      searchMatch.securityCustomRules ||
      searchMatch.securityDeniedPaths
    : currentTab === "security";
  const showAbout = isSearching ? searchMatch.about : currentTab === "about";

  const matchedCategoryCount =
    Number(showGeneral) + Number(showProviders) + Number(showSecurity) + Number(showAbout);
  const currentTabMeta =
    SETTINGS_TABS.find((tab) => tab.id === currentTab) ?? SETTINGS_TABS[0];

  function selectTab(nextTab: SettingsTabId) {
    if (searchQuery !== "") {
      setSearchQuery("");
    }
    if (controlledTab === undefined) {
      setInternalTab(nextTab);
    }
    onTabChange?.(nextTab);
  }

  return (
    <div className="flex h-full min-h-0 w-full overflow-hidden bg-surface-sidebar text-fg">
      <SettingsSidebar
        baseId={baseId}
        platform={platform}
        currentTab={currentTab}
        isSearching={isSearching}
        searchQuery={searchQuery}
        onSearchQueryChange={setSearchQuery}
        onSelectTab={selectTab}
        {...(onBack ? { onBack } : {})}
      />

      {/* 与对话页同构（patterns.md 第 1 节）：画布贴齐窗口边缘，顶栏固定在滚动区之外。 */}
      <div
        data-canvas-sheet
        className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-surface-canvas shadow-sheet"
      >
        {/* 右栏顶栏保持简洁，仅承接窗口拖拽与系统三键，不与正文大标题重复显示分类名。 */}
        {renderTopBar?.("")}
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
            {isSearching && (
              <SearchCategoryHeader tabId="general" label="通用" onJump={selectTab} />
            )}
            {/* 通用页各分组常驻挂载并用 hidden 切换显隐，确保搜索过滤与切 Tab 期间不丢失未保存状态。 */}
            <div hidden={!showGeneralAppearance}>
              <SettingsGroup title="外观">
                <ThemePicker value={theme} onChange={onThemeChange} />
              </SettingsGroup>
            </div>
            <div hidden={!showGeneralExecution}>
              <ExecutionStepsGroup
                isDesktop={isDesktop}
                runtimeStatus={runtimeStatus}
                runtimeLoading={runtimeLoading}
                onSetMaxSteps={onSetMaxSteps}
              />
            </div>
            <div hidden={!showGeneralTerminal}>
              <TerminalShellGroup
                isDesktop={isDesktop}
                terminalShells={terminalShells}
                terminalShellsLoading={terminalShellsLoading}
                terminalShellsError={terminalShellsError}
                onSetTerminalShell={onSetTerminalShell}
              />
            </div>
          </div>

          <div
            id={`${baseId}-panel-providers`}
            role="tabpanel"
            aria-labelledby={`${baseId}-tab-providers`}
            hidden={!showProviders}
          >
            {isSearching && (
              <SearchCategoryHeader tabId="providers" label="模型广场" onJump={selectTab} />
            )}
            <ProviderProfilesSection
              isDesktop={isDesktop}
              runtimeStatus={runtimeStatus}
              runtimeLoading={runtimeLoading}
              runtimeError={runtimeError}
              searchQuery={isSearching ? searchQuery : ""}
              onSaveProfile={onSaveProfile}
              onDeleteProfile={onDeleteProfile}
              onSyncModels={onSyncModels}
              onRefreshModels={onRefreshModels}
              {...(onTestModel ? { onTestModel } : {})}
            />
          </div>

          <div
            id={`${baseId}-panel-security`}
            role="tabpanel"
            aria-labelledby={`${baseId}-tab-security`}
            hidden={!showSecurity}
          >
            {isSearching && (
              <SearchCategoryHeader tabId="security" label="安全与权限" onJump={selectTab} />
            )}
            <SecurityPolicySection
              isDesktop={isDesktop}
              policy={securityPolicy}
              policyLoading={securityPolicyLoading}
              policyError={securityPolicyError}
              searchQuery={isSearching ? searchQuery : ""}
              onSavePolicy={onSaveSecurityPolicy}
            />
          </div>

          <div
            id={`${baseId}-panel-about`}
            role="tabpanel"
            aria-labelledby={`${baseId}-tab-about`}
            hidden={!showAbout}
          >
            {isSearching && (
              <SearchCategoryHeader tabId="about" label="关于" onJump={selectTab} />
            )}
            {aboutSlot}
          </div>
          </section>
          </main>
        </div>
      </div>
    </div>
  );
}
