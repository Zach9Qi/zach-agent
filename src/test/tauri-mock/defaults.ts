// Tauri 模拟内核的默认构造器、深拷贝与 Channel 解析工具（薄测试替身）。

import type { IpcError, Platform } from "../../types/ipc-common";
import type { SecurityPolicyDto } from "../../types/ipc-policy";
import type {
  ModelRefDto,
  ProviderPresetDto,
  ProviderProfileDto,
  ReasoningEffort,
  RuntimeStatusDto,
} from "../../types/ipc-provider";
import type { TerminalShellOptionDto, TerminalShellsDto } from "../../types/ipc-terminal";

export const DEFAULT_DENIED_PATTERNS: readonly string[] = [
  "**/.env",
  "**/.env.*",
  "**/secrets/**",
  "secrets/**",
  "**/*.pem",
  "**/*.key",
  "**/*.p12",
  "**/*.pfx",
  "**/.git/credentials",
];

export const UNIVERSAL_EFFORTS: readonly ReasoningEffort[] = [
  "low",
  "medium",
  "high",
  "xhigh",
  "max",
];

export const DEFAULT_SYNCED_MODELS: readonly string[] = [
  "claude-sonnet-4-5",
  "claude-opus-4-1",
];

export function invalidInput(message: string): IpcError {
  return { code: "INVALID_INPUT", message, retryable: false };
}

export function isIpcErrorLike(value: unknown): value is IpcError {
  return (
    typeof value === "object" &&
    value !== null &&
    "code" in value &&
    "message" in value &&
    "retryable" in value
  );
}

export function cloneDto<T>(value: T): T {
  return structuredClone(value);
}

export function resolveAutoShellOption(
  platform: Platform,
  options: readonly TerminalShellOptionDto[],
): TerminalShellOptionDto | null {
  if (platform !== "windows") {
    return { id: "sh", label: "/bin/sh", syntax: "posix", available: true, path: "/bin/sh" };
  }
  const matched = options.find((o) => o.id === "pwsh" && o.available) ??
    options.find((o) => o.id === "windowsPowerShell" && o.available);
  return matched ? { ...matched } : null;
}

export function makeDefaultTerminalShells(
  platform: Platform,
  override?: Partial<TerminalShellsDto>,
): TerminalShellsDto {
  const defaultOptions: TerminalShellOptionDto[] =
    platform === "windows"
      ? [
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
        ]
      : [
          { id: "bash", label: "bash", syntax: "posix", available: true, path: "/bin/bash" },
          { id: "zsh", label: "zsh", syntax: "posix", available: true, path: "/usr/bin/zsh" },
        ];

  const options = cloneDto(override?.options ?? defaultOptions);
  return {
    selected: override && "selected" in override ? (override.selected ?? null) : null,
    effective:
      override && "effective" in override
        ? (override.effective ? { ...override.effective } : null)
        : resolveAutoShellOption(platform, options),
    selectedUnavailable: override?.selectedUnavailable ?? false,
    options,
  };
}

export function makeDefaultSecurityPolicy(
  override?: Partial<SecurityPolicyDto>,
): SecurityPolicyDto {
  return {
    defaultMode: override?.defaultMode ?? "auto_edit",
    protectedPaths: [...(override?.protectedPaths ?? DEFAULT_DENIED_PATTERNS)],
    defaultProtectedPaths: [...(override?.defaultProtectedPaths ?? DEFAULT_DENIED_PATTERNS)],
    workspaceTrust: cloneDto(override?.workspaceTrust ?? {}),
  };
}

export function makeDefaultStatus(options: {
  platform: Platform;
  providerPresets: readonly ProviderPresetDto[];
  apiKeyConfigured?: boolean;
  runtimeStatus?: Partial<RuntimeStatusDto>;
}): RuntimeStatusDto {
  const providerPresets = cloneDto(options.runtimeStatus?.providerPresets ?? options.providerPresets);
  const defaultAnthropicPreset =
    providerPresets.find((preset) => preset.id === "anthropic") ?? providerPresets[0];
  if (!defaultAnthropicPreset) {
    throw new Error("黄金夹具缺少默认服务商预设");
  }

  const fallbackProfiles: ProviderProfileDto[] =
    options.apiKeyConfigured !== undefined
      ? [
          {
            id: "anthropic-default",
            name: "Anthropic 默认",
            preset: defaultAnthropicPreset.id,
            protocol: defaultAnthropicPreset.protocol,
            baseUrl: defaultAnthropicPreset.baseUrl,
            maxOutputTokens: null,
            syncedModels: ["claude-sonnet-4-5"],
            customModels: [],
            supportsModelListing: defaultAnthropicPreset.supportsModelListing,
            apiKeyConfigured: options.apiKeyConfigured,
            modelOverrides: {},
            resolvedModels: {},
          },
        ]
      : [];

  const initialProfiles = cloneDto(options.runtimeStatus?.profiles ?? fallbackProfiles);
  const defaultActiveProfile = initialProfiles[0] ?? null;
  const defaultActiveModel =
    defaultActiveProfile?.syncedModels[0] ?? defaultActiveProfile?.customModels[0] ?? null;

  return {
    platform: options.platform,
    activeProfileId:
      options.runtimeStatus && "activeProfileId" in options.runtimeStatus
        ? (options.runtimeStatus.activeProfileId ?? null)
        : (defaultActiveProfile?.id ?? null),
    activeModel:
      options.runtimeStatus && "activeModel" in options.runtimeStatus
        ? (options.runtimeStatus.activeModel ?? null)
        : defaultActiveModel,
    defaultModelMode: options.runtimeStatus?.defaultModelMode ?? "recent",
    defaultModel:
      options.runtimeStatus && "defaultModel" in options.runtimeStatus
        ? cloneDto(options.runtimeStatus.defaultModel ?? null)
        : null,
    reasoningEffort:
      options.runtimeStatus && "reasoningEffort" in options.runtimeStatus
        ? (options.runtimeStatus.reasoningEffort ?? null)
        : "high",
    defaultReasoningEffort:
      options.runtimeStatus && "defaultReasoningEffort" in options.runtimeStatus
        ? (options.runtimeStatus.defaultReasoningEffort ?? null)
        : "high",
    supportedReasoningEfforts: [...(options.runtimeStatus?.supportedReasoningEfforts ?? UNIVERSAL_EFFORTS)],
    maxSteps:
      options.runtimeStatus && "maxSteps" in options.runtimeStatus
        ? (options.runtimeStatus.maxSteps ?? null)
        : null,
    autoCompactEnabled:
      options.runtimeStatus && "autoCompactEnabled" in options.runtimeStatus
        ? (options.runtimeStatus.autoCompactEnabled ?? true)
        : true,
    autoCompactThresholdPercent:
      options.runtimeStatus && "autoCompactThresholdPercent" in options.runtimeStatus
        ? (options.runtimeStatus.autoCompactThresholdPercent ?? 85)
        : 85,
    providerPresets: [...providerPresets],
    favoriteModels: cloneDto(options.runtimeStatus?.favoriteModels ?? []),
    recentModels: cloneDto(options.runtimeStatus?.recentModels ?? []),
    profiles: initialProfiles,
  };
}

export function convergeModelRefs(
  profiles: readonly ProviderProfileDto[],
  refs: readonly ModelRefDto[],
  limit?: number,
): ModelRefDto[] {
  const out: ModelRefDto[] = [];
  const seen = new Set<string>();
  for (const item of refs) {
    if (limit !== undefined && out.length >= limit) break;
    const prof = profiles.find((p) => p.id === item.profileId);
    const valid = Boolean(
      prof && (prof.syncedModels.includes(item.model) || prof.customModels.includes(item.model)),
    );
    const key = `${item.profileId}:${item.model}`;
    if (valid && !seen.has(key)) {
      seen.add(key);
      out.push({ ...item });
    }
  }
  return out;
}

export function recordRecentModel(
  refs: readonly ModelRefDto[],
  profileId: string,
  model: string,
): ModelRefDto[] {
  return [
    { profileId, model },
    ...refs.filter((item) => !(item.profileId === profileId && item.model === model)),
  ].slice(0, 10);
}

export function parseChannelToken(raw: unknown): { token: string; id: number } {
  const serialized =
    typeof raw === "string"
      ? raw
      : raw && typeof raw === "object" && "toJSON" in raw && typeof raw.toJSON === "function"
        ? String(raw.toJSON())
        : "";
  const match = /^__CHANNEL__:(\d+)$/.exec(serialized);
  if (!match?.[1]) {
    throw new Error(`send_message 缺少有效 Channel 参数：${serialized}`);
  }
  return { token: serialized, id: Number(match[1]) };
}
