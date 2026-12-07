import type { SelectOption } from "@/lib/ui/select";
import type { IpcError } from "@/types/ipc-common";
import type {
  AuthMode,
  CustomConnectionDto,
  ProtocolKind,
  ProviderPresetDto,
  ProviderPresetId,
  ProviderProfileDto,
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SyncProviderModelsInput,
  TestProviderModelInput,
} from "@/types/ipc-provider";

export const PROTOCOL_OPTIONS: readonly SelectOption<ProtocolKind>[] = [
  { value: "anthropic_messages", label: "Anthropic Messages" },
  { value: "openai_chat_completions", label: "OpenAI Chat Completions" },
  { value: "openai_responses", label: "OpenAI Responses" },
];

export const AUTH_MODE_OPTIONS: readonly SelectOption<AuthMode>[] = [
  { value: "api_key", label: "x-api-key" },
  { value: "bearer", label: "Bearer Token" },
];

export const INCLUDE_USAGE_OPTIONS: readonly SelectOption<"on" | "off">[] = [
  { value: "on", label: "开启" },
  { value: "off", label: "关闭" },
];

export const PROTOCOL_SHORT_LABELS: Record<ProtocolKind, string> = {
  anthropic_messages: "Anthropic",
  openai_chat_completions: "OpenAI Chat",
  openai_responses: "OpenAI Responses",
};

export const ORIGIN_CHANGE_KEY_REQUIRED_MESSAGE =
  "修改服务地址的主机后须重新填写或清除 API 密钥";

export const PROVIDER_FIELD_CLASS =
  "h-8 w-60 max-w-full rounded-sm border border-border-strong bg-surface-canvas px-2.5 text-ui text-fg placeholder:text-fg-tertiary focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50";

export const PROVIDER_INLINE_FIELD_CLASS =
  "h-8 min-w-0 flex-1 rounded-sm border border-border-strong bg-surface-canvas px-2.5 text-ui text-fg placeholder:text-fg-tertiary focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50";

export type RefreshProviderModelsOutcome =
  | { status: "updated"; runtimeStatus: RuntimeStatusDto }
  | { status: "stale" }
  | { status: "error"; error: IpcError };

export interface ProfileDraft {
  isNew: boolean;
  id: string;
  name: string;
  preset: ProviderPresetId;
  protocol: ProtocolKind;
  baseUrl: string;
  authMode: AuthMode;
  maxOutputTokensInput: string;
  includeUsage: boolean;
  supportsModelListing: boolean;
  syncedModels: string[];
  customModels: string[];
  preferredModel: string | null;
  apiKeyInput: string;
  // 仅新建草稿使用：记录当前服务商自动预填的名称，切换服务商时据此判断是否保留用户手改名。
  autoFilledName?: string;
  // 记录编辑前的协议与地址，用于判断是否改主机与保存后是否需要自动同步模型。
  savedProtocol?: ProtocolKind;
  savedBaseUrl?: string;
  savedKeyConfigured: boolean;
}

export interface CombinedModelEntry {
  id: string;
  synced: boolean;
  custom: boolean;
}

export interface NormalizedOrigin {
  scheme: string;
  host: string;
  port: string;
}

export interface AdvancedFieldsVisibility {
  showAuthMode: boolean;
  showMaxOutputTokens: boolean;
  showIncludeUsage: boolean;
  hasAny: boolean;
}

const MIN_MAX_OUTPUT_TOKENS = 1;
const MAX_MAX_OUTPUT_TOKENS = 1_000_000;

export function parseMaxOutputTokensInput(
  raw: string,
): { ok: true; value: number | null } | { ok: false; message: string } {
  const trimmed = raw.trim();
  if (trimmed === "") {
    return { ok: true, value: null };
  }
  if (!/^\d+$/.test(trimmed)) {
    return {
      ok: false,
      message: `最大输出 Token 须为 ${MIN_MAX_OUTPUT_TOKENS} 到 ${MAX_MAX_OUTPUT_TOKENS} 之间的整数`,
    };
  }
  const parsed = Number(trimmed);
  if (
    !Number.isSafeInteger(parsed) ||
    parsed < MIN_MAX_OUTPUT_TOKENS ||
    parsed > MAX_MAX_OUTPUT_TOKENS
  ) {
    return {
      ok: false,
      message: `最大输出 Token 须为 ${MIN_MAX_OUTPUT_TOKENS} 到 ${MAX_MAX_OUTPUT_TOKENS} 之间的整数`,
    };
  }
  return { ok: true, value: parsed };
}

export function generateProfileId(
  target: ProviderPresetId | ProtocolKind,
  existingIds: readonly string[],
): string {
  const prefix =
    target === "anthropic_messages"
      ? "anthropic"
      : target === "openai_chat_completions"
        ? "openai-chat"
        : target === "openai_responses"
          ? "openai-responses"
          : target;
  const used = new Set(existingIds);
  for (let index = 1; index <= 999; index += 1) {
    const candidate = `${prefix}-${index}`;
    if (!used.has(candidate)) return candidate;
  }
  return `${prefix}-${Date.now()}`;
}

export function generatePresetDefaultName(
  baseName: string,
  existingNames: readonly string[],
): string {
  const normalizedBase = baseName.trim();
  const used = new Set(existingNames.map((item) => item.trim()));
  if (!used.has(normalizedBase)) {
    return normalizedBase;
  }
  for (let index = 2; index <= 999; index += 1) {
    const candidate = `${normalizedBase} ${index}`;
    if (!used.has(candidate)) return candidate;
  }
  return `${normalizedBase} ${Date.now()}`;
}

export function combineModels(
  synced: readonly string[],
  custom: readonly string[],
): CombinedModelEntry[] {
  const map = new Map<string, CombinedModelEntry>();
  for (const id of synced) {
    map.set(id, { id, synced: true, custom: false });
  }
  for (const id of custom) {
    const existing = map.get(id);
    if (existing) {
      existing.custom = true;
    } else {
      map.set(id, { id, synced: false, custom: true });
    }
  }
  return [...map.values()];
}

export function getAdvancedFieldsVisibility(
  preset: ProviderPresetId,
  protocol: ProtocolKind,
): AdvancedFieldsVisibility {
  const showAuthMode = preset === "custom" && protocol === "anthropic_messages";
  const showMaxOutputTokens = protocol === "anthropic_messages";
  const showIncludeUsage = preset === "custom" && protocol === "openai_chat_completions";
  return {
    showAuthMode,
    showMaxOutputTokens,
    showIncludeUsage,
    hasAny: showAuthMode || showMaxOutputTokens || showIncludeUsage,
  };
}

export function parseNormalizedOrigin(raw: string): NormalizedOrigin | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return null;
  }
  const scheme = parsed.protocol.toLowerCase();
  if (scheme !== "http:" && scheme !== "https:") return null;
  const host = parsed.hostname.toLowerCase();
  if (!host) return null;
  const port = parsed.port || (scheme === "https:" ? "443" : "80");
  return { scheme, host, port };
}

export function hasCustomOriginChanged(
  savedBaseUrl: string | undefined,
  nextBaseUrl: string,
): boolean {
  if (!savedBaseUrl) return false;
  const savedOrigin = parseNormalizedOrigin(savedBaseUrl);
  const nextOrigin = parseNormalizedOrigin(nextBaseUrl);
  if (!savedOrigin || !nextOrigin) return false;
  return (
    savedOrigin.scheme !== nextOrigin.scheme ||
    savedOrigin.host !== nextOrigin.host ||
    savedOrigin.port !== nextOrigin.port
  );
}

function normalizeComparableBaseUrl(raw: string): string {
  return raw.trim().replace(/\/+$/, "");
}

export function createDraftFromProfile(
  profile: ProviderProfileDto,
  activeProfileId: string | null,
  activeModel: string | null,
): ProfileDraft {
  const available = combineModels(profile.syncedModels, profile.customModels);
  const preferred =
    activeProfileId === profile.id && activeModel && available.some((m) => m.id === activeModel)
      ? activeModel
      : (available[0]?.id ?? null);
  return {
    isNew: false,
    id: profile.id,
    name: profile.name,
    preset: profile.preset,
    protocol: profile.protocol,
    baseUrl: profile.baseUrl,
    authMode: profile.custom?.authMode ?? "api_key",
    maxOutputTokensInput:
      profile.maxOutputTokens != null ? String(profile.maxOutputTokens) : "",
    includeUsage: profile.custom?.includeUsage ?? true,
    supportsModelListing: profile.supportsModelListing,
    syncedModels: [...profile.syncedModels],
    customModels: [...profile.customModels],
    preferredModel: preferred,
    apiKeyInput: "",
    savedProtocol: profile.protocol,
    savedBaseUrl: profile.baseUrl,
    savedKeyConfigured: profile.apiKeyConfigured,
  };
}

export function createNewDraft(
  presets: readonly ProviderPresetDto[],
  existingIds: readonly string[],
  existingNames: readonly string[],
  preferredPreset?: ProviderPresetId,
): ProfileDraft {
  const targetPreset =
    preferredPreset === "custom"
      ? undefined
      : preferredPreset
        ? (presets.find((item) => item.id === preferredPreset) ?? presets[0])
        : presets[0];
  if (targetPreset) {
    const defaultName = generatePresetDefaultName(targetPreset.name, existingNames);
    const defaultModels = [...targetPreset.defaultModels];
    return {
      isNew: true,
      id: generateProfileId(targetPreset.id, existingIds),
      name: defaultName,
      autoFilledName: defaultName,
      preset: targetPreset.id,
      protocol: targetPreset.protocol,
      baseUrl: targetPreset.baseUrl,
      authMode: "api_key",
      maxOutputTokensInput: "",
      includeUsage: true,
      supportsModelListing: targetPreset.supportsModelListing,
      syncedModels: [],
      customModels: defaultModels,
      preferredModel: defaultModels[0] ?? null,
      apiKeyInput: "",
      savedKeyConfigured: false,
    };
  }

  const protocol: ProtocolKind = "anthropic_messages";
  return {
    isNew: true,
    id: generateProfileId("custom", existingIds),
    name: "",
    autoFilledName: "",
    preset: "custom",
    protocol,
    baseUrl: "",
    authMode: "api_key",
    maxOutputTokensInput: "",
    includeUsage: true,
    supportsModelListing: true,
    syncedModels: [],
    customModels: [],
    preferredModel: null,
    apiKeyInput: "",
    savedKeyConfigured: false,
  };
}

export function applyPresetChangeToDraft(
  prev: ProfileDraft,
  nextPreset: ProviderPresetId,
  presets: readonly ProviderPresetDto[],
  existingIds: readonly string[],
  existingNames: readonly string[],
): ProfileDraft {
  if (!prev.isNew || prev.preset === nextPreset) {
    return prev;
  }

  const prevAutoName = prev.autoFilledName ?? "";
  const shouldReplaceName = prev.name === prevAutoName;

  if (nextPreset === "custom") {
    const nextProtocol: ProtocolKind = "anthropic_messages";
    return {
      ...prev,
      id: generateProfileId("custom", existingIds),
      name: shouldReplaceName ? "" : prev.name,
      autoFilledName: "",
      preset: "custom",
      protocol: nextProtocol,
      baseUrl: "",
      authMode: "api_key",
      maxOutputTokensInput: "",
      includeUsage: true,
      supportsModelListing: true,
      syncedModels: [],
      customModels: [],
      preferredModel: null,
    };
  }

  const matchedPreset = presets.find((item) => item.id === nextPreset);
  if (!matchedPreset) {
    return prev;
  }

  const nextAutoName = generatePresetDefaultName(matchedPreset.name, existingNames);
  const nextDefaultModels = [...matchedPreset.defaultModels];
  return {
    ...prev,
    id: generateProfileId(matchedPreset.id, existingIds),
    name: shouldReplaceName ? nextAutoName : prev.name,
    autoFilledName: nextAutoName,
    preset: matchedPreset.id,
    protocol: matchedPreset.protocol,
    baseUrl: matchedPreset.baseUrl,
    authMode: "api_key",
    maxOutputTokensInput: "",
    includeUsage: true,
    supportsModelListing: matchedPreset.supportsModelListing,
    syncedModels: [],
    customModels: nextDefaultModels,
    preferredModel: nextDefaultModels[0] ?? null,
  };
}

export function applyProtocolChangeToDraft(
  prev: ProfileDraft,
  nextProtocol: ProtocolKind,
): ProfileDraft {
  if (prev.preset !== "custom") {
    return prev;
  }
  return {
    ...prev,
    protocol: nextProtocol,
  };
}

export function addManualModelToDraft(prev: ProfileDraft, rawModelId: string): ProfileDraft {
  const trimmed = rawModelId.trim();
  if (!trimmed || prev.customModels.includes(trimmed)) return prev;
  return {
    ...prev,
    customModels: [...prev.customModels, trimmed],
    preferredModel: prev.preferredModel ?? trimmed,
  };
}

export function removeModelFromDraft(prev: ProfileDraft, modelId: string): ProfileDraft {
  const nextSynced = prev.syncedModels.filter((m) => m !== modelId);
  const nextCustom = prev.customModels.filter((m) => m !== modelId);
  const remaining = combineModels(nextSynced, nextCustom);
  const nextPreferred =
    prev.preferredModel === modelId ? (remaining[0]?.id ?? null) : prev.preferredModel;
  return {
    ...prev,
    syncedModels: nextSynced,
    customModels: nextCustom,
    preferredModel: nextPreferred,
  };
}

export function applySyncedModelsToDraft(
  prev: ProfileDraft,
  nextSynced: readonly string[],
): ProfileDraft {
  // 严格保留 customModels，仅替换 syncedModels（ADR-0013 第 2 节）。
  const syncedCopy = [...nextSynced];
  const available = combineModels(syncedCopy, prev.customModels);
  const nextPreferred =
    prev.preferredModel && available.some((m) => m.id === prev.preferredModel)
      ? prev.preferredModel
      : (available[0]?.id ?? null);
  return {
    ...prev,
    syncedModels: syncedCopy,
    preferredModel: nextPreferred,
  };
}

function buildCustomConnectionPayload(current: ProfileDraft): CustomConnectionDto {
  return {
    protocol: current.protocol,
    baseUrl: current.baseUrl.trim(),
    ...(current.protocol === "anthropic_messages" ? { authMode: current.authMode } : {}),
    // 流式用量统计开启为默认，仅在关闭时显式传 false（ADR-0021 第 4 节）。
    ...(current.protocol === "openai_chat_completions" && !current.includeUsage
      ? { includeUsage: false }
      : {}),
  };
}

export function buildSyncModelsPayload(current: ProfileDraft): SyncProviderModelsInput {
  return {
    ...(!current.isNew ? { profileId: current.id } : {}),
    preset: current.preset,
    ...(current.preset === "custom" ? { custom: buildCustomConnectionPayload(current) } : {}),
    ...(current.apiKeyInput !== "" ? { apiKey: current.apiKeyInput } : {}),
  };
}

export function buildTestModelPayloadFromDraft(
  current: ProfileDraft,
  model: string,
): TestProviderModelInput {
  return {
    ...(!current.isNew ? { profileId: current.id } : {}),
    preset: current.preset,
    ...(current.preset === "custom" ? { custom: buildCustomConnectionPayload(current) } : {}),
    ...(current.apiKeyInput !== "" ? { apiKey: current.apiKeyInput } : {}),
    model: model.trim(),
  };
}

export function buildTestModelPayloadFromProfile(
  profile: ProviderProfileDto,
  model: string,
): TestProviderModelInput {
  return {
    profileId: profile.id,
    preset: profile.preset,
    ...(profile.preset === "custom" && profile.custom ? { custom: profile.custom } : {}),
    model: model.trim(),
  };
}

export function formatCustomHost(baseUrl: string): string {
  try {
    const parsed = new URL(baseUrl);
    return parsed.host || baseUrl;
  } catch {
    return baseUrl;
  }
}

export function buildSaveProfilePayload(
  current: ProfileDraft,
  options: {
    clearApiKey?: boolean;
    activate?: boolean;
    maxOutputTokens?: number | null;
    savedKeyConfigured?: boolean;
  },
): SaveProviderProfileInput {
  const effectiveKeyConfigured = options.savedKeyConfigured ?? current.savedKeyConfigured;
  const autoClearForUnkeyedOriginChange =
    !current.isNew &&
    current.preset === "custom" &&
    !effectiveKeyConfigured &&
    current.apiKeyInput === "" &&
    hasCustomOriginChanged(current.savedBaseUrl, current.baseUrl);
  const clearApiKey = (options.clearApiKey ?? false) || autoClearForUnkeyedOriginChange;
  const available = combineModels(current.syncedModels, current.customModels);
  const preferred =
    current.preferredModel && available.some((m) => m.id === current.preferredModel)
      ? current.preferredModel
      : (available[0]?.id ?? null);
  const parsedMaxTokens =
    options.maxOutputTokens !== undefined
      ? options.maxOutputTokens
      : (() => {
          const parsed = parseMaxOutputTokensInput(current.maxOutputTokensInput);
          return parsed.ok ? parsed.value : null;
        })();
  return {
    id: current.id.trim(),
    name: current.name.trim(),
    preset: current.preset,
    ...(current.preset === "custom" ? { custom: buildCustomConnectionPayload(current) } : {}),
    ...(current.protocol === "anthropic_messages" ? { maxOutputTokens: parsedMaxTokens } : {}),
    syncedModels: current.syncedModels,
    customModels: current.customModels,
    ...(!clearApiKey && current.apiKeyInput !== "" ? { apiKey: current.apiKeyInput } : {}),
    ...(clearApiKey ? { clearApiKey: true } : {}),
    ...(options.activate !== undefined ? { activate: options.activate } : {}),
    ...(preferred !== null ? { preferredModel: preferred } : {}),
  };
}

export function shouldAutoRefreshAfterSave(
  draft: ProfileDraft,
  payload: SaveProviderProfileInput,
  savedProfile: ProviderProfileDto | null | undefined,
): boolean {
  if (!savedProfile || !savedProfile.apiKeyConfigured || !savedProfile.supportsModelListing) {
    return false;
  }
  if (draft.isNew) {
    return true;
  }
  if (typeof payload.apiKey === "string" && payload.apiKey.trim() !== "") {
    return true;
  }
  if (draft.preset === "custom") {
    const protocolChanged =
      draft.savedProtocol !== undefined && draft.protocol !== draft.savedProtocol;
    const baseUrlChanged =
      draft.savedBaseUrl !== undefined &&
      normalizeComparableBaseUrl(draft.baseUrl) !== normalizeComparableBaseUrl(draft.savedBaseUrl);
    if (protocolChanged || baseUrlChanged) {
      return true;
    }
  }
  return false;
}

export function formatProfileSummary(
  profile: ProviderProfileDto,
  activeProfileId: string | null,
  activeModel: string | null,
): string {
  const isCurrent = profile.id === activeProfileId;
  const totalModels = combineModels(profile.syncedModels, profile.customModels).length;
  const summaryParts = [
    PROTOCOL_SHORT_LABELS[profile.protocol],
    profile.baseUrl,
    profile.apiKeyConfigured ? "已存密钥" : "未配密钥",
    `${totalModels} 个模型`,
  ];
  if (isCurrent && activeModel) {
    summaryParts.unshift(`当前：${activeModel}`);
  } else if (isCurrent) {
    summaryParts.unshift("当前激活");
  }
  return summaryParts.join(" · ");
}
