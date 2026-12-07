import type { SelectOption } from "@/lib/ui/select";
import type {
  AuthMode,
  CustomConnectionDto,
  ProtocolKind,
  ProviderPresetId,
  ProviderProfileDto,
  SaveProviderProfileInput,
  SyncProviderModelsInput,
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

export const PROVIDER_FIELD_CLASS =
  "h-8 w-60 max-w-full rounded-sm border border-border-strong bg-surface-canvas px-2.5 text-ui text-fg placeholder:text-fg-tertiary focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50";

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
  // 记录编辑前的协议与地址，用于判断是否允许不填新密钥直接复用已存钥匙串同步模型。
  savedProtocol?: ProtocolKind;
  savedBaseUrl?: string;
  savedKeyConfigured: boolean;
}

export interface CombinedModelEntry {
  id: string;
  synced: boolean;
  custom: boolean;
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
  protocol: ProtocolKind,
  existingIds: readonly string[],
): string {
  const prefix =
    protocol === "anthropic_messages"
      ? "anthropic"
      : protocol === "openai_chat_completions"
        ? "openai-chat"
        : "openai-responses";
  const used = new Set(existingIds);
  for (let index = 1; index <= 999; index += 1) {
    const candidate = `${prefix}-${index}`;
    if (!used.has(candidate)) return candidate;
  }
  return `${prefix}-${Date.now()}`;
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

export function createNewDraft(existingIds: readonly string[]): ProfileDraft {
  const protocol: ProtocolKind = "anthropic_messages";
  return {
    isNew: true,
    id: generateProfileId(protocol, existingIds),
    name: "",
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
    ...(current.protocol === "openai_chat_completions"
      ? { includeUsage: current.includeUsage }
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

export function buildSaveProfilePayload(
  current: ProfileDraft,
  options: { clearApiKey?: boolean; activate?: boolean; maxOutputTokens?: number | null },
): SaveProviderProfileInput {
  const clearApiKey = options.clearApiKey ?? false;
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
