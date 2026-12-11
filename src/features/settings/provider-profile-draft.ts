import { parseBoundedIntInput } from "@/lib/format";
import type { SelectOption } from "@/lib/ui/select";
import { combineModels } from "@/shared/provider-models";
import type { IpcError } from "@/types/ipc-common";
import type {
  AuthMode,
  CustomConnectionDto,
  ModelOverrideDto,
  ProtocolKind,
  ProviderPresetDto,
  ProviderPresetId,
  ProviderProfileDto,
  ResolvedModelMetaDto,
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SyncProviderModelsInput,
  TestProviderModelInput,
} from "@/types/ipc-provider";

import {
  cloneModelOverrides,
  cloneResolvedModels,
  collectValidModelOverrides,
  isModelOverrideDraftEmpty,
  pruneRecordByModels,
  toModelOverrideDraftInputs,
  validateModelOverrideInputs,
  type ModelOverrideDraftInput,
} from "./model-overrides-draft";

export const PROTOCOL_OPTIONS: readonly SelectOption<ProtocolKind>[] = [
  { value: "anthropic_messages", label: "Anthropic Messages" },
  { value: "openai_chat_completions", label: "OpenAI Chat Completions" },
  { value: "openai_responses", label: "OpenAI Responses" },
];

export const AUTH_MODE_OPTIONS: readonly SelectOption<AuthMode>[] = [
  { value: "api_key", label: "x-api-key" },
  { value: "bearer", label: "Bearer Token" },
];

export const ORIGIN_CHANGE_KEY_REQUIRED_MESSAGE =
  "修改服务地址的主机后须重新填写或清除 API 密钥";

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
  baseModelOverrides: Record<string, ModelOverrideDto>;
  modelOverrideInputs: Record<string, ModelOverrideDraftInput>;
  resolvedModels: Record<string, ResolvedModelMetaDto>;
  apiKeyInput: string;
  // 仅新建草稿使用：记录当前服务商自动预填的名称，切换服务商时据此判断是否保留用户手改名。
  autoFilledName?: string;
  // 记录编辑前的协议与地址，用于判断是否改主机与保存后是否需要自动同步模型。
  savedProtocol?: ProtocolKind;
  savedBaseUrl?: string;
  savedKeyConfigured: boolean;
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
  return parseBoundedIntInput(raw, {
    min: MIN_MAX_OUTPUT_TOKENS,
    max: MAX_MAX_OUTPUT_TOKENS,
    fieldLabel: "最大输出 Token",
    allowEmpty: true,
  });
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
    baseModelOverrides: cloneModelOverrides(profile.modelOverrides),
    modelOverrideInputs: toModelOverrideDraftInputs(profile.modelOverrides),
    resolvedModels: cloneResolvedModels(profile.resolvedModels),
    apiKeyInput: "",
    savedProtocol: profile.protocol,
    savedBaseUrl: profile.baseUrl,
    savedKeyConfigured: profile.apiKeyConfigured,
  };
}

function buildPresetDraftFields(
  preset: ProviderPresetDto | undefined,
  existingIds: readonly string[],
  existingNames: readonly string[],
  nameOverride?: string,
) {
  const autoFilledName = preset ? generatePresetDefaultName(preset.name, existingNames) : "";
  const defaultModels = preset ? [...preset.defaultModels] : [];
  return {
    id: generateProfileId(preset ? preset.id : "custom", existingIds),
    name: nameOverride ?? autoFilledName,
    autoFilledName,
    preset: (preset ? preset.id : "custom") as ProviderPresetId,
    protocol: (preset ? preset.protocol : "anthropic_messages") as ProtocolKind,
    baseUrl: preset ? preset.baseUrl : "",
    authMode: "api_key" as AuthMode,
    maxOutputTokensInput: "",
    includeUsage: true,
    supportsModelListing: preset ? preset.supportsModelListing : true,
    syncedModels: [] as string[],
    customModels: defaultModels,
    preferredModel: defaultModels[0] ?? null,
    baseModelOverrides: {} as Record<string, ModelOverrideDto>,
    modelOverrideInputs: {} as Record<string, ModelOverrideDraftInput>,
    resolvedModels: {} as Record<string, ResolvedModelMetaDto>,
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
  return {
    isNew: true,
    ...buildPresetDraftFields(targetPreset, existingIds, existingNames),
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
  if (!prev.isNew || prev.preset === nextPreset) return prev;
  const keepName = prev.name !== (prev.autoFilledName ?? "") ? prev.name : undefined;
  const target =
    nextPreset === "custom" ? undefined : presets.find((item) => item.id === nextPreset);
  if (nextPreset !== "custom" && !target) return prev;
  return { ...prev, ...buildPresetDraftFields(target, existingIds, existingNames, keepName) };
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
  const remainingIds = new Set(remaining.map((m) => m.id));
  return {
    ...prev,
    syncedModels: nextSynced,
    customModels: nextCustom,
    preferredModel: nextPreferred,
    baseModelOverrides: pruneRecordByModels(prev.baseModelOverrides, remainingIds, (v) =>
      v.pricing ? { ...v, pricing: { ...v.pricing } } : { ...v },
    ),
    modelOverrideInputs: pruneRecordByModels(prev.modelOverrideInputs, remainingIds, (v) => ({
      ...v,
    })),
    resolvedModels: cloneResolvedModels(
      pruneRecordByModels(prev.resolvedModels, remainingIds),
    ),
  };
}

export function setModelOverrideInput(
  prev: ProfileDraft,
  modelId: string,
  nextInput: ModelOverrideDraftInput,
): ProfileDraft {
  const nextInputs = isModelOverrideDraftEmpty(nextInput)
    ? Object.fromEntries(
        Object.entries(prev.modelOverrideInputs).filter(([key]) => key !== modelId),
      )
    : { ...prev.modelOverrideInputs, [modelId]: { ...nextInput } };
  return { ...prev, modelOverrideInputs: nextInputs };
}

export function validateDraftModelOverrides(draft: ProfileDraft) {
  const orderedIds = combineModels(draft.syncedModels, draft.customModels).map((m) => m.id);
  return validateModelOverrideInputs(draft.modelOverrideInputs, orderedIds);
}

export function applySyncedModelsToDraft(
  prev: ProfileDraft,
  nextSynced: readonly string[],
  nextResolvedModels?: Readonly<Record<string, ResolvedModelMetaDto>>,
): ProfileDraft {
  // 严格保留 customModels，仅替换 syncedModels（ADR-0013 第 2 节）。
  const syncedCopy = [...nextSynced];
  const available = combineModels(syncedCopy, prev.customModels);
  const nextPreferred =
    prev.preferredModel && available.some((m) => m.id === prev.preferredModel)
      ? prev.preferredModel
      : (available[0]?.id ?? null);
  const availableIds = new Set(available.map((m) => m.id));
  const mergedResolved = nextResolvedModels
    ? { ...prev.resolvedModels, ...cloneResolvedModels(nextResolvedModels) }
    : cloneResolvedModels(prev.resolvedModels);
  return {
    ...prev,
    syncedModels: syncedCopy,
    preferredModel: nextPreferred,
    baseModelOverrides: pruneRecordByModels(prev.baseModelOverrides, availableIds, (v) =>
      v.pricing ? { ...v, pricing: { ...v.pricing } } : { ...v },
    ),
    modelOverrideInputs: pruneRecordByModels(prev.modelOverrideInputs, availableIds, (v) => ({
      ...v,
    })),
    resolvedModels: pruneRecordByModels(mergedResolved, availableIds),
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
    modelOverrides?: Record<string, ModelOverrideDto>;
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
  const modelOverrides =
    options.modelOverrides !== undefined
      ? cloneModelOverrides(options.modelOverrides)
      : collectValidModelOverrides(current.modelOverrideInputs);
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
    modelOverrides,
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
