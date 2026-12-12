// Tauri 模拟内核的默认构造器、深拷贝与通用边界校验原语。

import type { IpcError, Platform } from "../../types/ipc-common";
import type { SecurityPolicyDto, WorkspaceTrustEntryDto } from "../../types/ipc-policy";
import type {
  ModelOverrideDto,
  ModelRefDto,
  ProviderPresetDto,
  ProviderProfileDto,
  ReasoningEffort,
  ResolvedModelMetaDto,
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

export function hasControlChar(text: string): boolean {
  for (const ch of text) {
    const code = ch.codePointAt(0) ?? 0;
    if (code <= 0x1f || (code >= 0x7f && code <= 0x9f)) return true;
  }
  return false;
}

export function cloneModelOverrides(
  raw: Readonly<Record<string, ModelOverrideDto>> | undefined,
): Record<string, ModelOverrideDto> {
  const out: Record<string, ModelOverrideDto> = {};
  if (!raw) return out;
  for (const [key, entry] of Object.entries(raw)) {
    out[key] = entry.pricing ? { ...entry, pricing: { ...entry.pricing } } : { ...entry };
  }
  return out;
}

export function cloneResolvedModels(
  raw: Readonly<Record<string, ResolvedModelMetaDto>> | undefined,
): Record<string, ResolvedModelMetaDto> {
  const out: Record<string, ResolvedModelMetaDto> = {};
  if (!raw) return out;
  for (const [key, entry] of Object.entries(raw)) {
    out[key] = entry.pricing
      ? {
          ...entry,
          pricing: {
            ...entry.pricing,
            ...(entry.pricing.contextTiers
              ? { contextTiers: entry.pricing.contextTiers.map((t) => ({ ...t })) }
              : {}),
          },
        }
      : { ...entry };
  }
  return out;
}

/**
 * 对齐 ADR-0022 第 1、7 节与 `crates/terminal-pty/src/shell/mod.rs:368-371`：
 * - 非 Windows 平台“自动”恒解析为 `/bin/sh`（`sh` 不列在用户偏好列表 `options` 的 `bash`/`zsh` 中）；
 * - Windows 平台依次优先可用 `pwsh`，否则回退可用 `windowsPowerShell`，皆不可用返回 `null`。
 */
export function resolveAutoShellOption(
  platform: Platform,
  options: readonly TerminalShellOptionDto[],
): TerminalShellOptionDto | null {
  if (platform !== "windows") {
    return {
      id: "sh",
      label: "/bin/sh",
      syntax: "posix",
      available: true,
      path: "/bin/sh",
    };
  }
  const pwsh = options.find((o) => o.id === "pwsh" && o.available);
  if (pwsh) return { ...pwsh };
  const ps51 = options.find((o) => o.id === "windowsPowerShell" && o.available);
  return ps51 ? { ...ps51 } : null;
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
          {
            id: "bash",
            label: "bash",
            syntax: "posix",
            available: true,
            path: "/bin/bash",
          },
          {
            id: "zsh",
            label: "zsh",
            syntax: "posix",
            available: true,
            path: "/usr/bin/zsh",
          },
        ];

  const options = (override?.options ?? defaultOptions).map((o) => ({ ...o }));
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

export function cloneWorkspaceTrust(
  trust: Record<string, WorkspaceTrustEntryDto>,
): Record<string, WorkspaceTrustEntryDto> {
  const out: Record<string, WorkspaceTrustEntryDto> = {};
  for (const [key, entry] of Object.entries(trust)) {
    out[key] = {
      commandPrefixes: entry.commandPrefixes.map((rule) => ({
        shell: rule.shell,
        prefix: [...rule.prefix],
      })),
      extraDirs: entry.extraDirs.map((dir) => ({ ...dir })),
      allowedTools: [...entry.allowedTools],
    };
  }
  return out;
}

export function makeDefaultSecurityPolicy(
  override?: Partial<SecurityPolicyDto>,
): SecurityPolicyDto {
  return {
    defaultMode: override?.defaultMode ?? "auto_edit",
    protectedPaths: [...(override?.protectedPaths ?? DEFAULT_DENIED_PATTERNS)],
    defaultProtectedPaths: [...(override?.defaultProtectedPaths ?? DEFAULT_DENIED_PATTERNS)],
    workspaceTrust: cloneWorkspaceTrust(override?.workspaceTrust ?? {}),
  };
}

export function makeDefaultStatus(options: {
  platform: Platform;
  providerPresets: readonly ProviderPresetDto[];
  apiKeyConfigured?: boolean;
  runtimeStatus?: Partial<RuntimeStatusDto>;
}): RuntimeStatusDto {
  const providerPresets: ProviderPresetDto[] = (
    options.runtimeStatus?.providerPresets ?? options.providerPresets
  ).map((preset) => ({
    ...preset,
    defaultModels: [...preset.defaultModels],
  }));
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

  const initialProfiles: ProviderProfileDto[] = options.runtimeStatus?.profiles
    ? options.runtimeStatus.profiles.map((p) => ({
        ...p,
        ...(p.custom ? { custom: { ...p.custom } } : {}),
        syncedModels: [...p.syncedModels],
        customModels: [...p.customModels],
        modelOverrides: cloneModelOverrides(p.modelOverrides),
        resolvedModels: cloneResolvedModels(p.resolvedModels),
      }))
    : fallbackProfiles;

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
    reasoningEffort:
      options.runtimeStatus && "reasoningEffort" in options.runtimeStatus
        ? (options.runtimeStatus.reasoningEffort ?? null)
        : null,
    supportedReasoningEfforts: options.runtimeStatus?.supportedReasoningEfforts
      ? [...options.runtimeStatus.supportedReasoningEfforts]
      : [...UNIVERSAL_EFFORTS],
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
    attachmentRetentionDays:
      options.runtimeStatus && "attachmentRetentionDays" in options.runtimeStatus
        ? (options.runtimeStatus.attachmentRetentionDays ?? 30)
        : 30,
    providerPresets,
    favoriteModels: (options.runtimeStatus?.favoriteModels ?? []).map((item) => ({ ...item })),
    recentModels: (options.runtimeStatus?.recentModels ?? []).map((item) => ({ ...item })),
    profiles: initialProfiles,
  };
}

export function cloneStatus(status: RuntimeStatusDto): RuntimeStatusDto {
  return {
    ...status,
    supportedReasoningEfforts: [...status.supportedReasoningEfforts],
    providerPresets: status.providerPresets.map((preset) => ({
      ...preset,
      defaultModels: [...preset.defaultModels],
    })),
    favoriteModels: status.favoriteModels.map((item) => ({ ...item })),
    recentModels: status.recentModels.map((item) => ({ ...item })),
    profiles: status.profiles.map((p) => ({
      ...p,
      ...(p.custom ? { custom: { ...p.custom } } : {}),
      syncedModels: [...p.syncedModels],
      customModels: [...p.customModels],
      modelOverrides: cloneModelOverrides(p.modelOverrides),
      resolvedModels: cloneResolvedModels(p.resolvedModels),
    })),
  };
}

export function clonePolicy(policy: SecurityPolicyDto): SecurityPolicyDto {
  return {
    defaultMode: policy.defaultMode,
    protectedPaths: [...policy.protectedPaths],
    defaultProtectedPaths: [...policy.defaultProtectedPaths],
    workspaceTrust: cloneWorkspaceTrust(policy.workspaceTrust),
  };
}

export function cloneTerminalShells(shells: TerminalShellsDto): TerminalShellsDto {
  return {
    selected: shells.selected,
    effective: shells.effective ? { ...shells.effective } : null,
    selectedUnavailable: shells.selectedUnavailable,
    options: shells.options.map((o) => ({ ...o })),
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

export function dedupeModelNames(models: readonly string[]): string[] {
  const out: string[] = [];
  const seen = new Set<string>();
  for (const raw of models) {
    const normalized = raw.trim();
    if (normalized && !seen.has(normalized)) {
      seen.add(normalized);
      out.push(normalized);
    }
  }
  return out;
}

/** 对齐 `crates/agent-runtime/src/provider_config.rs#validate_base_url`。 */
export function validateBaseUrl(raw: string): IpcError | null {
  if (hasControlChar(raw)) {
    return invalidInput("Base URL 不能包含控制字符");
  }
  const trimmed = raw.trim();
  if (!trimmed) {
    return invalidInput("Base URL 不能为空");
  }
  if (trimmed.includes("\\")) {
    return invalidInput("Base URL 不能包含反斜杠");
  }
  const schemeSep = trimmed.indexOf("://");
  if (schemeSep < 0) {
    return invalidInput("baseUrl 仅允许 http:// 或 https:// 协议");
  }
  const afterScheme = trimmed.slice(schemeSep + 3);
  if (afterScheme.startsWith("/") || afterScheme.startsWith("\\")) {
    return invalidInput("baseUrl 缺少有效主机名");
  }
  const authority = afterScheme.split(/[/?#]/, 1)[0] ?? "";
  if (!authority.trim()) {
    return invalidInput("baseUrl 缺少有效主机名");
  }
  if (authority.includes("@")) {
    return invalidInput("baseUrl 不允许内嵌凭据");
  }

  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return invalidInput("baseUrl 格式无效");
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    return invalidInput("baseUrl 仅允许 http:// 或 https:// 协议");
  }
  if (!parsed.hostname) {
    return invalidInput("baseUrl 缺少有效主机名");
  }
  if (parsed.username || parsed.password) {
    return invalidInput("baseUrl 不允许内嵌凭据");
  }
  if (trimmed.includes("?") || trimmed.includes("#") || parsed.search || parsed.hash) {
    return invalidInput("Base URL 不能包含查询参数或片段");
  }
  return null;
}

/** 提取归一化源三元组 `scheme//host:port`（对齐 `provider_config.rs#extract_normalized_origin`）。 */
export function extractNormalizedOrigin(
  raw: string,
): { ok: true; value: string } | { ok: false; error: IpcError } {
  const err = validateBaseUrl(raw);
  if (err) return { ok: false, error: err };
  const parsed = new URL(raw.trim());
  const port = parsed.port ? Number(parsed.port) : parsed.protocol === "http:" ? 80 : 443;
  return {
    ok: true,
    value: `${parsed.protocol.toLowerCase()}//${parsed.hostname.toLowerCase()}:${port}`,
  };
}

export function validateWorkspacePath(
  raw: string,
  invalidWorkspaces?: ReadonlySet<string>,
): IpcError | null {
  if (raw.includes("\0") || hasControlChar(raw)) {
    return {
      code: "INVALID_WORKSPACE",
      message: "工作区路径无效或包含非法字符",
      retryable: false,
    };
  }
  const trimmed = raw.trim();
  if (!trimmed) {
    return {
      code: "INVALID_WORKSPACE",
      message: "工作区路径无效或包含非法字符",
      retryable: false,
    };
  }
  const isAbsolute = trimmed.startsWith("/") || /^[A-Za-z]:[\\/]/.test(trimmed);
  if (!isAbsolute || trimmed.startsWith("\\\\") || trimmed.startsWith("//")) {
    return {
      code: "INVALID_WORKSPACE",
      message: `工作区路径必须为本地绝对目录：${trimmed}`,
      retryable: false,
    };
  }
  if (invalidWorkspaces?.has(trimmed)) {
    return {
      code: "INVALID_WORKSPACE",
      message: `工作区目录不存在或不可访问：${trimmed}`,
      retryable: false,
    };
  }
  return null;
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
