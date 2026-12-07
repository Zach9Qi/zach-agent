import {
  ArrowLeft,
  ChevronRight,
  Info,
  Plug,
  Search,
  Shield,
  SlidersHorizontal,
  X,
} from "lucide-react";
import { useId, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from "react";

import { cn } from "@/lib/cn";
import type { ThemePreference } from "@/lib/theme";
import { Button } from "@/lib/ui/button";
import { Select, type SelectOption } from "@/lib/ui/select";
import { SettingsGroup, SettingsRow } from "@/lib/ui/settings-group";
import { normalizeIpcError } from "@/services/chat";
import type { IpcError, Platform } from "@/types/ipc-common";
import type { SaveSecurityPolicyInput, SecurityPolicyDto } from "@/types/ipc-policy";
import type {
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SyncProviderModelsInput,
  SyncProviderModelsResult,
} from "@/types/ipc-provider";

import { ProviderProfilesSection } from "./ProviderProfilesSection";
import { SecurityPolicySection } from "./SecurityPolicySection";
import {
  evaluateSettingsSearch,
  SEARCH_EXAMPLE_KEYWORDS,
  SETTINGS_TABS,
  tokenizeQuery,
  type SettingsTabId,
} from "./settings-index";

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
  onSaveProfile: (input: SaveProviderProfileInput) => Promise<void>;
  onDeleteProfile: (profileId: string) => Promise<void>;
  onSyncModels: (input: SyncProviderModelsInput) => Promise<SyncProviderModelsResult>;
  onSelectActiveModel: (profileId: string, model: string) => Promise<void>;
  onSetMaxSteps?: (maxSteps: number | null) => Promise<void>;
  onSaveSecurityPolicy: (input: SaveSecurityPolicyInput) => Promise<void>;
  // 由 src/app/ 经 slot 注入 AppInfoPanel，遵守 features 之间互不依赖的分层约束。
  aboutSlot: ReactNode;
}

const MIN_MAX_STEPS = 1;
const MAX_MAX_STEPS = 1000;
const NOOP_ASYNC_VOID = async () => undefined;

const THEME_OPTIONS: readonly SelectOption<ThemePreference>[] = [
  { value: "system", label: "跟随系统" },
  { value: "light", label: "浅色" },
  { value: "dark", label: "深色" },
];

interface ExecutionStepsGroupProps {
  isDesktop: boolean;
  runtimeStatus: RuntimeStatusDto | null;
  runtimeLoading: boolean;
  onSetMaxSteps: (maxSteps: number | null) => Promise<void>;
}

function parseMaxStepsInput(
  raw: string,
): { ok: true; value: number } | { ok: false; message: string } {
  const trimmed = raw.trim();
  if (!/^\d+$/.test(trimmed)) {
    return {
      ok: false,
      message: `单轮最大步数须为 ${MIN_MAX_STEPS} 到 ${MAX_MAX_STEPS} 之间的整数`,
    };
  }
  const parsed = Number(trimmed);
  if (!Number.isSafeInteger(parsed) || parsed < MIN_MAX_STEPS || parsed > MAX_MAX_STEPS) {
    return {
      ok: false,
      message: `单轮最大步数须为 ${MIN_MAX_STEPS} 到 ${MAX_MAX_STEPS} 之间的整数`,
    };
  }
  return { ok: true, value: parsed };
}

function ExecutionStepsGroup({
  isDesktop,
  runtimeStatus,
  runtimeLoading,
  onSetMaxSteps,
}: ExecutionStepsGroupProps) {
  const persistedMaxSteps = runtimeStatus?.maxSteps ?? null;
  const hasRuntime = runtimeStatus !== null;
  const sourceKey = `${hasRuntime ? "1" : "0"}:${persistedMaxSteps ?? "null"}`;
  const [draft, setDraft] = useState<{
    sourceKey: string;
    unlimited: boolean;
    stepsInput: string;
  } | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<IpcError | null>(null);
  const [feedback, setFeedback] = useState<string | null>(null);

  // 以上游 runtimeStatus 版本为作用域派生本地草稿态，上游变化时自动回落最新持久化值，零渲染期 setState。
  const activeDraft = draft && draft.sourceKey === sourceKey ? draft : null;
  const unlimited = activeDraft ? activeDraft.unlimited : persistedMaxSteps === null;
  const stepsInput = activeDraft
    ? activeDraft.stepsInput
    : persistedMaxSteps !== null
      ? String(persistedMaxSteps)
      : "";

  const configReady = isDesktop && hasRuntime;

  async function handleToggleUnlimited() {
    if (!configReady || saving) return;
    setError(null);
    setFeedback(null);
    if (unlimited) {
      setDraft({ sourceKey, unlimited: false, stepsInput });
      return;
    }
    setDraft({ sourceKey, unlimited: true, stepsInput });
    setSaving(true);
    try {
      await onSetMaxSteps(null);
      setFeedback("单轮最大步数已设为不限");
    } catch (err) {
      setDraft({ sourceKey, unlimited: persistedMaxSteps === null, stepsInput });
      setError(normalizeIpcError(err));
    } finally {
      setSaving(false);
    }
  }

  async function handleSaveSteps() {
    if (!configReady || saving || unlimited) return;
    const parsed = parseMaxStepsInput(stepsInput);
    if (!parsed.ok) {
      setError({ code: "INVALID_INPUT", message: parsed.message, retryable: false });
      setFeedback(null);
      return;
    }
    setSaving(true);
    setError(null);
    setFeedback(null);
    try {
      await onSetMaxSteps(parsed.value);
      setDraft({ sourceKey, unlimited: false, stepsInput: String(parsed.value) });
      setFeedback(`单轮最大步数已保存为 ${parsed.value} 步`);
    } catch (err) {
      setError(normalizeIpcError(err));
    } finally {
      setSaving(false);
    }
  }

  const statusNote = !isDesktop
    ? "浏览器预览模式下不可读取或保存执行步数上限"
    : runtimeLoading && !hasRuntime
      ? "正在读取执行步数配置"
      : null;

  return (
    <div className="space-y-2">
      <SettingsGroup title="执行">
        {statusNote && (
          <div className="px-4 py-3 text-ui text-fg-secondary" role="status">
            {statusNote}
          </div>
        )}
        <SettingsRow
          label="单轮最大步数"
          description="默认不设上限；关闭“不限”后可设定 1–1000 步上限，仅对后续发送生效"
          control={(ids) => (
            <div className="flex items-center gap-2">
              <button
                type="button"
                role="switch"
                aria-checked={unlimited}
                disabled={!configReady || saving}
                onClick={() => void handleToggleUnlimited()}
                className="inline-flex h-8 items-center gap-2 rounded-sm px-1 text-ui text-fg transition-colors duration-140 ease-apple focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50"
              >
                <span className="text-ui text-fg-secondary">不限</span>
                <span
                  aria-hidden
                  className={cn(
                    "inline-flex h-5 w-9 shrink-0 items-center rounded-full border p-0.5 transition-colors duration-140 ease-apple",
                    unlimited
                      ? "border-ink bg-ink"
                      : "border-border-strong bg-fill-selected",
                  )}
                >
                  <span
                    className={cn(
                      "size-3.5 rounded-full transition-transform duration-140 ease-apple",
                      unlimited
                        ? "translate-x-4 bg-on-ink"
                        : "translate-x-0 bg-fg-secondary",
                    )}
                  />
                </span>
              </button>
              <input
                {...ids}
                type="text"
                inputMode="numeric"
                value={stepsInput}
                disabled={!configReady || saving || unlimited}
                onChange={(event) => {
                  setDraft({ sourceKey, unlimited, stepsInput: event.target.value });
                  setError(null);
                  setFeedback(null);
                }}
                onKeyDown={(event) => {
                  if (event.key === "Enter") {
                    event.preventDefault();
                    void handleSaveSteps();
                  }
                }}
                placeholder={unlimited ? "不限" : "1–1000"}
                className="h-8 w-24 rounded-sm border border-border-strong bg-surface-canvas px-2.5 text-ui text-fg placeholder:text-fg-tertiary focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50"
              />
              <Button
                variant="outline"
                className="h-8 px-3"
                disabled={!configReady || saving || unlimited}
                onClick={() => void handleSaveSteps()}
              >
                {saving ? "保存中..." : "保存"}
              </Button>
            </div>
          )}
        />
      </SettingsGroup>
      {error && (
        <div role="alert" className="rounded-sm bg-danger-soft px-3 py-2 text-ui text-danger">
          {error.message}
        </div>
      )}
      {feedback && (
        <p role="status" className="px-1 text-ui text-fg-secondary">
          {feedback}
        </p>
      )}
    </div>
  );
}

const NAV_ICON = { size: 16, strokeWidth: 1.6, "aria-hidden": true } as const;

function renderTabIcon(tabId: SettingsTabId): ReactNode {
  switch (tabId) {
    case "general":
      return <SlidersHorizontal {...NAV_ICON} />;
    case "providers":
      return <Plug {...NAV_ICON} />;
    case "security":
      return <Shield {...NAV_ICON} />;
    case "about":
      return <Info {...NAV_ICON} />;
  }
}

interface SearchCategoryHeaderProps {
  tabId: SettingsTabId;
  label: string;
  onJump: (tabId: SettingsTabId) => void;
}

function SearchCategoryHeader({ tabId, label, onJump }: SearchCategoryHeaderProps) {
  return (
    <div className="mb-2 flex items-center justify-between gap-2 px-1">
      <span className="inline-flex items-center gap-1.5 text-meta font-medium text-fg-secondary">
        {renderTabIcon(tabId)}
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
  onSelectActiveModel,
  onSetMaxSteps = NOOP_ASYNC_VOID,
  onSaveSecurityPolicy,
  aboutSlot,
}: SettingsViewProps) {
  const [internalTab, setInternalTab] = useState<SettingsTabId>(initialTab);
  const [searchQuery, setSearchQuery] = useState("");
  const tabRefs = useRef<Record<SettingsTabId, HTMLButtonElement | null>>({
    general: null,
    providers: null,
    security: null,
    about: null,
  });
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
    selectTab(target.id);
    tabRefs.current[target.id]?.focus();
  }

  return (
    <div className="flex h-full min-h-0 w-full overflow-hidden bg-surface-canvas text-fg">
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
              onChange={(event) => setSearchQuery(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Escape" && searchQuery !== "") {
                  event.preventDefault();
                  event.stopPropagation();
                  setSearchQuery("");
                }
              }}
              placeholder="搜索设置"
              className="h-8 w-full rounded-sm border border-border-strong bg-surface-canvas pr-7 pl-8 text-ui text-fg placeholder:text-fg-tertiary focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
            />
            {searchQuery !== "" && (
              <Button
                aria-label="清空搜索词"
                title="清空搜索词"
                className="absolute right-1 size-6 rounded-xs"
                onClick={() => setSearchQuery("")}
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
                onClick={() => selectTab(tab.id)}
                onKeyDown={(event) => handleTabKeyDown(event, index)}
                className={cn(
                  "flex h-[34px] w-full min-w-0 items-center gap-2 rounded-sm px-2.5 text-left text-ui transition-colors duration-140 ease-apple",
                  "focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none",
                  selected
                    ? "bg-fill-selected font-medium text-fg"
                    : "text-fg-secondary hover:bg-fill-hover hover:text-fg",
                )}
              >
                {renderTabIcon(tab.id)}
                <span className="min-w-0 flex-1 truncate">{tab.label}</span>
              </button>
            );
          })}
        </div>
      </nav>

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
