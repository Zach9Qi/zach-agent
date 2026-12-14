import { render, screen, within } from "@testing-library/react";
import type userEvent from "@testing-library/user-event";
import type { ReactNode } from "react";
import { vi } from "vitest";

import type { ThemePreference } from "@/lib/theme";
import type { IpcError, Platform } from "@/types/ipc-common";
import type {
  RevokeWorkspaceTrustInput,
  SaveSecurityPolicyInput,
  SecurityPolicyDto,
  SetWorkspaceContentTrustInput,
} from "@/types/ipc-policy";
import type {
  ProviderPresetDto,
  ProviderProfileDto,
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

import type { RefreshProviderModelsOutcome } from "../provider-profile-draft";
import type { PromptAssetsController } from "../prompts/use-prompt-assets";
import { SettingsView, type SettingsTabId, type SettingsViewProps } from "../SettingsView";

export const UNIVERSAL_EFFORTS: ReasoningEffort[] = ["low", "medium", "high", "xhigh", "max"];

export const TEST_PROVIDER_PRESETS: ProviderPresetDto[] = [
  { id: "anthropic", name: "Anthropic", protocol: "anthropic_messages", baseUrl: "https://api.anthropic.com", supportsModelListing: true, defaultModels: [] },
  { id: "openai", name: "OpenAI", protocol: "openai_responses", baseUrl: "https://api.openai.com", supportsModelListing: true, defaultModels: [] },
  { id: "deepseek", name: "DeepSeek", protocol: "openai_chat_completions", baseUrl: "https://api.deepseek.com", supportsModelListing: true, defaultModels: [] },
  { id: "openrouter", name: "OpenRouter", protocol: "openai_chat_completions", baseUrl: "https://openrouter.ai/api", supportsModelListing: true, defaultModels: [] },
  { id: "moonshot", name: "Moonshot（Kimi）", protocol: "openai_chat_completions", baseUrl: "https://api.moonshot.cn", supportsModelListing: true, defaultModels: [] },
  { id: "zhipu", name: "智谱", protocol: "openai_chat_completions", baseUrl: "https://open.bigmodel.cn/api/paas", supportsModelListing: false, defaultModels: ["glm-5.4"] },
  { id: "dashscope", name: "通义（DashScope）", protocol: "openai_chat_completions", baseUrl: "https://dashscope.aliyuncs.com/compatible-mode", supportsModelListing: false, defaultModels: ["qwen4-max", "qwen3.7-plus", "qwen3.8-flash"] },
];

export const baseStatus: RuntimeStatusDto = {
  platform: "windows",
  activeProfileId: "ant-main",
  activeModel: "claude-sonnet-4-5",
  defaultModelMode: "recent",
  defaultModel: null,
  reasoningEffort: null,
  defaultReasoningEffort: "high",
  supportedReasoningEfforts: UNIVERSAL_EFFORTS,
  maxSteps: null,
  autoCompactEnabled: true,
  autoCompactThresholdPercent: 85,
  providerPresets: TEST_PROVIDER_PRESETS,
  favoriteModels: [],
  recentModels: [],
  profiles: [
    {
      id: "ant-main",
      name: "Anthropic 官方",
      preset: "anthropic",
      protocol: "anthropic_messages",
      baseUrl: "https://api.anthropic.com",
      maxOutputTokens: null,
      syncedModels: ["claude-sonnet-4-5", "claude-3-7-sonnet"],
      customModels: ["claude-custom-preview"],
      supportsModelListing: true,
      apiKeyConfigured: true,
      modelOverrides: {},
    resolvedModels: {},
    },
    {
      id: "ant-relay",
      name: "Anthropic 公司中转",
      preset: "custom",
      protocol: "anthropic_messages",
      baseUrl: "https://relay.example.com",
      custom: {
        protocol: "anthropic_messages",
        baseUrl: "https://relay.example.com",
        authMode: "bearer",
      },
      maxOutputTokens: 8192,
      syncedModels: ["claude-sonnet-4-5"],
      customModels: [],
      supportsModelListing: true,
      apiKeyConfigured: false,
      modelOverrides: {},
    resolvedModels: {},
    },
    {
      id: "chat-gateway",
      name: "OpenAI Chat 网关",
      preset: "custom",
      protocol: "openai_chat_completions",
      baseUrl: "https://chat-gw.example.com",
      custom: {
        protocol: "openai_chat_completions",
        baseUrl: "https://chat-gw.example.com",
        includeUsage: true,
      },
      maxOutputTokens: null,
      syncedModels: ["deepseek-chat"],
      customModels: [],
      supportsModelListing: true,
      apiKeyConfigured: true,
      modelOverrides: {},
    resolvedModels: {},
    },
  ],
};

export const basePolicy: SecurityPolicyDto = {
  defaultMode: "auto_edit",
  protectedPaths: ["**/.env", "**/.env.*", "**/*.pem"],
  defaultProtectedPaths: [
    "**/.env",
    "**/.env.*",
    "**/secrets/**",
    "secrets/**",
    "**/*.pem",
    "**/*.key",
    "**/*.p12",
    "**/*.pfx",
    "**/.git/credentials",
  ],
  workspaceTrust: {},
};

export const baseTerminalShells: TerminalShellsDto = {
  selected: null,
  effective: {
    id: "pwsh",
    label: "PowerShell 7",
    syntax: "powerShell",
    available: true,
    path: "C:\\Program Files\\PowerShell\\7\\pwsh.exe",
  },
  selectedUnavailable: false,
  options: [
    {
      id: "pwsh",
      label: "PowerShell 7",
      syntax: "powerShell",
      available: true,
      path: "C:\\Program Files\\PowerShell\\7\\pwsh.exe",
    },
    {
      id: "windowsPowerShell",
      label: "Windows PowerShell 5.1",
      syntax: "powerShell",
      available: true,
      path: "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe",
    },
    {
      id: "gitBash",
      label: "Git Bash",
      syntax: "posix",
      available: true,
      path: "C:\\Program Files\\Git\\bin\\bash.exe",
    },
  ],
};

export async function pickCustomSelectOption(
  user: ReturnType<typeof userEvent.setup>,
  label: string,
  optionLabel: string,
) {
  const trigger = screen.getByRole("combobox", { name: label });
  await user.click(trigger);
  const listbox = screen.getByRole("listbox");
  await user.click(within(listbox).getByRole("option", { name: optionLabel }));
}

export function buildSavedStatus(
  status: RuntimeStatusDto,
  input: SaveProviderProfileInput,
): RuntimeStatusDto {
  const existing = status.profiles.find((p) => p.id === input.id);
  const presetMeta =
    input.preset === "custom"
      ? undefined
      : status.providerPresets.find((p) => p.id === input.preset);
  const protocol =
    input.preset === "custom"
      ? (input.custom?.protocol ?? "anthropic_messages")
      : (presetMeta?.protocol ?? "anthropic_messages");
  const baseUrl =
    input.preset === "custom" ? (input.custom?.baseUrl ?? "") : (presetMeta?.baseUrl ?? "");
  const supportsModelListing =
    input.preset === "custom" ? true : (presetMeta?.supportsModelListing ?? true);
  const apiKeyConfigured = input.clearApiKey
    ? false
    : typeof input.apiKey === "string" && input.apiKey.trim() !== ""
      ? true
      : (existing?.apiKeyConfigured ?? false);
  const nextProfile: ProviderProfileDto = {
    id: input.id,
    name: input.name,
    preset: input.preset,
    protocol,
    baseUrl,
    ...(input.preset === "custom" && input.custom ? { custom: { ...input.custom } } : {}),
    maxOutputTokens: protocol === "anthropic_messages" ? (input.maxOutputTokens ?? null) : null,
    syncedModels: [...input.syncedModels],
    customModels: [...input.customModels],
    supportsModelListing,
    apiKeyConfigured,
    modelOverrides: { ...input.modelOverrides },
    resolvedModels: existing ? { ...existing.resolvedModels } : {},
  };
  const nextProfiles = existing
    ? status.profiles.map((p) => (p.id === input.id ? nextProfile : p))
    : [...status.profiles, nextProfile];
  return {
    ...status,
    profiles: nextProfiles,
  };
}

export interface RenderSettingsOverrides {
  theme?: ThemePreference;
  onThemeChange?: (theme: ThemePreference) => void;
  isDesktop?: boolean;
  platform?: Platform | null;
  activeTab?: SettingsTabId;
  initialTab?: SettingsTabId;
  onTabChange?: (tab: SettingsTabId) => void;
  onBack?: () => void;
  renderTopBar?: (leadingAction: ReactNode) => ReactNode;
  prompts?: PromptAssetsController;
  runtimeStatus?: RuntimeStatusDto | null;
  runtimeLoading?: boolean;
  runtimeError?: IpcError | null;
  securityPolicy?: SecurityPolicyDto | null;
  securityPolicyLoading?: boolean;
  securityPolicyError?: IpcError | null;
  terminalShells?: TerminalShellsDto | null;
  terminalShellsLoading?: boolean;
  terminalShellsError?: IpcError | null;
  onSaveProfile?: (input: SaveProviderProfileInput) => Promise<RuntimeStatusDto>;
  onDeleteProfile?: (profileId: string) => Promise<void>;
  onSyncModels?: (input: SyncProviderModelsInput) => Promise<SyncProviderModelsResult>;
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
  onSetTerminalShell?: (
    shell: TerminalShellPreference | null,
  ) => Promise<TerminalShellsDto | undefined>;
  onSaveSecurityPolicy?: (input: SaveSecurityPolicyInput) => Promise<void>;
  onRevokeWorkspaceTrust?: (input: RevokeWorkspaceTrustInput) => Promise<SecurityPolicyDto>;
  onSetWorkspaceContentTrust?: (
    input: SetWorkspaceContentTrustInput,
  ) => Promise<SecurityPolicyDto>;
  aboutSlot?: ReactNode;
}

export function applyMockWorkspaceTrustRevoke(
  policy: SecurityPolicyDto,
  input: RevokeWorkspaceTrustInput,
): SecurityPolicyDto {
  const entry = policy.workspaceTrust[input.workspaceKey];
  if (!entry) return policy;

  const withoutKey = () =>
    Object.fromEntries(
      Object.entries(policy.workspaceTrust).filter(([key]) => key !== input.workspaceKey),
    );

  if (input.target.kind === "all") {
    return { ...policy, workspaceTrust: withoutKey() };
  }

  const nextEntry = {
    commandPrefixes: [...entry.commandPrefixes],
    extraDirs: [...entry.extraDirs],
    allowedTools: [...entry.allowedTools],
    ...(entry.contentTrust !== undefined ? { contentTrust: entry.contentTrust } : {}),
  };
  if (input.target.kind === "command_prefix") {
    const target = input.target;
    nextEntry.commandPrefixes = nextEntry.commandPrefixes.filter(
      (rule) =>
        !(
          rule.shell === target.shell &&
          rule.prefix.length === target.prefix.length &&
          rule.prefix.every((seg, idx) => seg === target.prefix[idx])
        ),
    );
  } else if (input.target.kind === "extra_dir") {
    const target = input.target;
    nextEntry.extraDirs = nextEntry.extraDirs.filter(
      (dir) => dir.canonicalDir !== target.canonicalDir,
    );
  } else if (input.target.kind === "tool") {
    const target = input.target;
    nextEntry.allowedTools = nextEntry.allowedTools.filter(
      (toolName) => toolName !== target.toolName,
    );
  } else if (input.target.kind === "content_trust") {
    Reflect.deleteProperty(nextEntry, "contentTrust");
  }

  if (
    nextEntry.commandPrefixes.length === 0 &&
    nextEntry.extraDirs.length === 0 &&
    nextEntry.allowedTools.length === 0 &&
    nextEntry.contentTrust === undefined
  ) {
    return { ...policy, workspaceTrust: withoutKey() };
  }

  return {
    ...policy,
    workspaceTrust: { ...policy.workspaceTrust, [input.workspaceKey]: nextEntry },
  };
}

export function buildSettingsProps(overrides?: RenderSettingsOverrides): {
  props: SettingsViewProps;
  spies: {
    onThemeChange: (theme: ThemePreference) => void;
    onSaveProfile: (input: SaveProviderProfileInput) => Promise<RuntimeStatusDto>;
    onDeleteProfile: (profileId: string) => Promise<void>;
    onSyncModels: (input: SyncProviderModelsInput) => Promise<SyncProviderModelsResult>;
    onRefreshModels: (profileId: string) => Promise<RefreshProviderModelsOutcome>;
    onTestModel: (input: TestProviderModelInput) => Promise<TestProviderModelResult>;
    onSetMaxSteps: (maxSteps: number | null) => Promise<void>;
    onSetCompactionSettings: (
      input: SetCompactionSettingsInput,
    ) => Promise<RuntimeStatusDto | undefined>;
    onSetDefaultModelPolicy: (
      input: SetDefaultModelPolicyInput,
    ) => Promise<RuntimeStatusDto | undefined>;
    onSetDefaultReasoningEffort: (
      effort: ReasoningEffort | null,
    ) => Promise<RuntimeStatusDto | undefined>;
    onSetTerminalShell: (
      shell: TerminalShellPreference | null,
    ) => Promise<TerminalShellsDto | undefined>;
    onSaveSecurityPolicy: (input: SaveSecurityPolicyInput) => Promise<void>;
    onRevokeWorkspaceTrust: (input: RevokeWorkspaceTrustInput) => Promise<SecurityPolicyDto>;
    onSetWorkspaceContentTrust: (
      input: SetWorkspaceContentTrustInput,
    ) => Promise<SecurityPolicyDto>;
    onBack: () => void;
  };
} {
  const initialStatus =
    overrides && "runtimeStatus" in overrides ? (overrides.runtimeStatus ?? null) : baseStatus;
  const onThemeChange = overrides?.onThemeChange ?? vi.fn();
  const onSaveProfile =
    overrides?.onSaveProfile ??
    vi.fn(async (input: SaveProviderProfileInput) =>
      buildSavedStatus(initialStatus ?? baseStatus, input),
    );
  const onDeleteProfile = overrides?.onDeleteProfile ?? vi.fn().mockResolvedValue(undefined);
  const onSyncModels =
    overrides?.onSyncModels ??
    vi.fn().mockResolvedValue({
      models: ["claude-sonnet-4-5", "claude-opus-4-1"],
      resolvedModels: {},
    });
  const onRefreshModels =
    overrides?.onRefreshModels ??
    vi.fn(
      async (profileId: string): Promise<RefreshProviderModelsOutcome> => ({
        status: "updated",
        runtimeStatus: {
          ...(initialStatus ?? baseStatus),
          profiles: (initialStatus ?? baseStatus).profiles.map((p) =>
            p.id === profileId
              ? { ...p, syncedModels: ["claude-sonnet-4-5", "claude-opus-4-1"] }
              : p,
          ),
        },
      }),
    );
  const onTestModel =
    overrides?.onTestModel ??
    vi.fn(async (input: TestProviderModelInput) => ({ model: input.model, latencyMs: 128 }));
  const initialShells =
    overrides && "terminalShells" in overrides
      ? (overrides.terminalShells ?? null)
      : baseTerminalShells;
  const onSetMaxSteps = overrides?.onSetMaxSteps ?? vi.fn().mockResolvedValue(undefined);
  const onSetCompactionSettings =
    overrides?.onSetCompactionSettings ??
    vi.fn(
      async (input: SetCompactionSettingsInput): Promise<RuntimeStatusDto> => ({
        ...(initialStatus ?? baseStatus),
        autoCompactEnabled: input.autoCompactEnabled,
        autoCompactThresholdPercent: input.autoCompactThresholdPercent,
      }),
    );
  const onSetDefaultModelPolicy =
    overrides?.onSetDefaultModelPolicy ??
    vi.fn(
      async (input: SetDefaultModelPolicyInput): Promise<RuntimeStatusDto> => ({
        ...(initialStatus ?? baseStatus),
        defaultModelMode: input.mode,
        defaultModel: input.defaultModel,
      }),
    );
  const onSetDefaultReasoningEffort =
    overrides?.onSetDefaultReasoningEffort ??
    vi.fn(
      async (effort: ReasoningEffort | null): Promise<RuntimeStatusDto> => ({
        ...(initialStatus ?? baseStatus),
        defaultReasoningEffort: effort,
      }),
    );
  const onSetTerminalShell =
    overrides?.onSetTerminalShell ??
    vi.fn(async (shell: TerminalShellPreference | null): Promise<TerminalShellsDto> => {
      const source = initialShells ?? baseTerminalShells;
      const effective =
        shell === null
          ? (source.options.find((opt) => opt.id === "pwsh" && opt.available) ??
            source.options.find((opt) => opt.id === "windowsPowerShell" && opt.available) ??
            null)
          : (source.options.find((opt) => opt.id === shell && opt.available) ?? null);
      return {
        ...source,
        selected: shell,
        effective,
        selectedUnavailable: false,
      };
    });
  const initialPolicy =
    overrides && "securityPolicy" in overrides ? (overrides.securityPolicy ?? null) : basePolicy;
  const onSaveSecurityPolicy =
    overrides?.onSaveSecurityPolicy ?? vi.fn().mockResolvedValue(undefined);
  const onRevokeWorkspaceTrust =
    overrides?.onRevokeWorkspaceTrust ??
    vi.fn(async (input: RevokeWorkspaceTrustInput): Promise<SecurityPolicyDto> => {
      return applyMockWorkspaceTrustRevoke(initialPolicy ?? basePolicy, input);
    });
  const onSetWorkspaceContentTrust =
    overrides?.onSetWorkspaceContentTrust ??
    vi.fn(async (input: SetWorkspaceContentTrustInput): Promise<SecurityPolicyDto> => {
      const base = initialPolicy ?? basePolicy;
      const existing = base.workspaceTrust[input.workspaceRoot] ?? {
        commandPrefixes: [],
        extraDirs: [],
        allowedTools: [],
      };
      return {
        ...base,
        workspaceTrust: {
          ...base.workspaceTrust,
          [input.workspaceRoot]: { ...existing, contentTrust: input.decision },
        },
      };
    });
  const onBack = overrides?.onBack ?? vi.fn();

  const props: SettingsViewProps = {
    isDesktop: overrides?.isDesktop ?? true,
    platform: overrides?.platform ?? "windows",
    ...(overrides?.activeTab !== undefined ? { activeTab: overrides.activeTab } : {}),
    ...(overrides?.initialTab !== undefined ? { initialTab: overrides.initialTab } : {}),
    ...(overrides?.onTabChange !== undefined ? { onTabChange: overrides.onTabChange } : {}),
    ...(overrides?.renderTopBar !== undefined ? { renderTopBar: overrides.renderTopBar } : {}),
    onBack,
    appearance: {
      theme: overrides?.theme ?? "system",
      onThemeChange,
    },
    runtime: {
      status: initialStatus,
      loading: overrides?.runtimeLoading ?? false,
      error: overrides?.runtimeError ?? null,
      onSaveProfile,
      onDeleteProfile,
      onSyncModels,
      onRefreshModels,
      onTestModel,
      onSetMaxSteps,
      onSetCompactionSettings,
      onSetDefaultModelPolicy,
      onSetDefaultReasoningEffort,
    },
    ...(overrides?.prompts !== undefined ? { prompts: overrides.prompts } : {}),
    security: {
      policy: initialPolicy,
      loading: overrides?.securityPolicyLoading ?? false,
      error: overrides?.securityPolicyError ?? null,
      onSavePolicy: onSaveSecurityPolicy,
      onRevokeWorkspaceTrust,
      onSetWorkspaceContentTrust,
    },
    terminal: {
      shells: initialShells,
      loading: overrides?.terminalShellsLoading ?? false,
      error: overrides?.terminalShellsError ?? null,
      onSetShell: onSetTerminalShell,
    },
    aboutSlot: overrides && "aboutSlot" in overrides ? overrides.aboutSlot : <p>版本槽位内容</p>,
  };

  return {
    props,
    spies: {
      onThemeChange,
      onSaveProfile,
      onDeleteProfile,
      onSyncModels,
      onRefreshModels,
      onTestModel,
      onSetMaxSteps,
      onSetCompactionSettings,
      onSetDefaultModelPolicy,
      onSetDefaultReasoningEffort,
      onSetTerminalShell,
      onSaveSecurityPolicy,
      onRevokeWorkspaceTrust,
      onSetWorkspaceContentTrust,
      onBack,
    },
  };
}

export function renderSettings(overrides?: RenderSettingsOverrides) {
  const { props, spies } = buildSettingsProps(overrides);
  const result = render(<SettingsView {...props} />);
  return {
    ...result,
    ...spies,
  };
}

/** 用单次 click + paste 替代逐字符 user.type，保留真实交互与禁用态校验同时避免长串引发数十次重渲染。 */
export async function pasteInto(
  user: ReturnType<typeof userEvent.setup>,
  element: Element,
  value: string,
) {
  await user.click(element);
  if (value) {
    await user.paste(value);
  }
}
