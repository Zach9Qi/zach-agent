import { ChevronRight, Search } from "lucide-react";
import { useId, useMemo, useState, type ReactNode } from "react";

import type { ThemePreference } from "@/lib/theme";
import { Button } from "@/lib/ui/button";
import { Select, type SelectOption } from "@/lib/ui/select";
import { SettingsGroup, SettingsRow } from "@/lib/ui/settings-group";
import type { IpcError, Platform } from "@/types/ipc-common";
import type { SaveSecurityPolicyInput, SecurityPolicyDto } from "@/types/ipc-policy";
import type {
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SyncProviderModelsInput,
  SyncProviderModelsResult,
} from "@/types/ipc-provider";

import { ExecutionStepsGroup } from "./ExecutionStepsGroup";
import type { RefreshProviderModelsOutcome } from "./provider-profile-draft";
import { ProviderProfilesSection } from "./ProviderProfilesSection";
import { SecurityPolicySection } from "./SecurityPolicySection";
import {
  evaluateSettingsSearch,
  SEARCH_EXAMPLE_KEYWORDS,
  SETTINGS_TABS,
  tokenizeQuery,
  type SettingsTabId,
} from "./settings-index";
import { SettingsSidebar, SettingsTabIcon } from "./SettingsSidebar";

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
  // 由 src/app/ 经 slot 注入 TitleBar，遵守 features 之间互不依赖的分层约束；支持按当前标题（含搜索态）动态渲染。
  renderTopBar?: (title: string) => ReactNode;
  runtimeStatus: RuntimeStatusDto | null;
  runtimeLoading?: boolean;
  runtimeError?: IpcError | null;
  securityPolicy: SecurityPolicyDto | null;
  securityPolicyLoading?: boolean;
  securityPolicyError?: IpcError | null;
  onSaveProfile: (input: SaveProviderProfileInput) => Promise<RuntimeStatusDto>;
  onDeleteProfile: (profileId: string) => Promise<void>;
  onSyncModels: (input: SyncProviderModelsInput) => Promise<SyncProviderModelsResult>;
  onRefreshModels?: (profileId: string) => Promise<RefreshProviderModelsOutcome>;
  onSelectActiveModel: (profileId: string, model: string) => Promise<void>;
  onSetMaxSteps?: (maxSteps: number | null) => Promise<void>;
  onSaveSecurityPolicy: (input: SaveSecurityPolicyInput) => Promise<void>;
  // 由 src/app/ 经 slot 注入 AppInfoPanel，遵守 features 之间互不依赖的分层约束。
  aboutSlot: ReactNode;
}

const NOOP_ASYNC_VOID = async () => undefined;
const NOOP_REFRESH_MODELS = async (): Promise<RefreshProviderModelsOutcome> => ({
  status: "stale",
});

const THEME_OPTIONS: readonly SelectOption<ThemePreference>[] = [
  { value: "system", label: "跟随系统" },
  { value: "light", label: "浅色" },
  { value: "dark", label: "深色" },
];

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
        aria-label={`进入${label}分类`}
        title={`进入${label}`}
        className="h-6 gap-0.5 px-1.5 text-meta"
        onClick={() => onJump(tabId)}
      >
        <span>查看全部</span>
        <ChevronRight size={13} strokeWidth={1.6} aria-hidden />
      </Button>
    </div>
  );
}

// 独立全页设置视图（patterns.md 第 7 节）：
// 左侧设置专属导航（返回图标 + 搜索框 + 4 个分类 Tab），右侧保留窗口顶栏与 640px 单列分组内容；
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
  onSaveProfile,
  onDeleteProfile,
  onSyncModels,
  onRefreshModels = NOOP_REFRESH_MODELS,
  onSelectActiveModel,
  onSetMaxSteps = NOOP_ASYNC_VOID,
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
    <div className="flex h-full min-h-0 w-full overflow-hidden bg-surface-canvas text-fg">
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

      <div className="relative flex min-w-0 flex-1 flex-col overflow-y-auto bg-surface-canvas">
        {renderTopBar?.(isSearching ? "搜索结果" : (currentTabMeta?.label ?? "设置"))}
        <main className="flex flex-1 flex-col">
          <section
            aria-label="设置"
            className="mx-auto flex w-full max-w-[640px] flex-1 flex-col gap-6 px-6 py-8"
          >
            <header>
              <h1 className="text-title text-fg">
                {isSearching ? "搜索结果" : (currentTabMeta?.label ?? "设置")}
              </h1>
              {isSearching ? (
                <p role="status" className="mt-1 text-ui text-fg-secondary">
                  {matchedCategoryCount > 0
                    ? `在 ${matchedCategoryCount} 个分类中找到与“${trimmedQuery}”相关的设置`
                    : `未找到与“${trimmedQuery}”相关的设置`}
                </p>
              ) : (
                currentTabMeta && (
                  <p className="mt-1 text-ui text-fg-secondary">{currentTabMeta.description}</p>
                )
              )}
            </header>

            {isSearching && matchedCategoryCount === 0 && (
              <div className="flex flex-1 flex-col items-center justify-center py-12 text-center">
                <Search size={24} strokeWidth={1.6} aria-hidden className="text-fg-tertiary" />
                <h2 className="mt-3 text-heading text-fg">未找到匹配的设置项</h2>
                <p className="mt-1.5 max-w-[380px] text-ui text-fg-secondary">
                  可尝试搜索
                  {SEARCH_EXAMPLE_KEYWORDS.map((word) => `“${word}”`).join("、")}
                  等关键词。
                </p>
                <Button
                  variant="outline"
                  className="mt-4 h-8 px-3.5"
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
              className="space-y-4"
            >
              {isSearching && (
                <SearchCategoryHeader tabId="general" label="通用" onJump={selectTab} />
              )}
              {/* 外观与执行分组常驻挂载并用 hidden 切换显隐，确保搜索过滤与切 Tab 期间不丢失未保存步数草稿。 */}
              <div hidden={!showGeneralAppearance}>
                <SettingsGroup title="外观">
                  <SettingsRow
                    label="主题外观"
                    description="跟随系统时自动匹配操作系统深浅模式，仅将此项保存在本地"
                    control={(ids) => (
                      <Select
                        {...ids}
                        value={theme}
                        options={THEME_OPTIONS}
                        onValueChange={onThemeChange}
                      />
                    )}
                  />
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
            </div>

            <div
              id={`${baseId}-panel-providers`}
              role="tabpanel"
              aria-labelledby={`${baseId}-tab-providers`}
              hidden={!showProviders}
            >
              {isSearching && (
                <SearchCategoryHeader tabId="providers" label="模型与连接" onJump={selectTab} />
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
                onSelectActiveModel={onSelectActiveModel}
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
              <SettingsGroup title="关于">
                <div className="px-4 py-3">{aboutSlot}</div>
              </SettingsGroup>
            </div>
          </section>
        </main>
      </div>
    </div>
  );
}
