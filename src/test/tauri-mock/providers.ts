// Provider 配置维护与通用运行偏好的薄命令 stub。

import type {
  DeleteProviderProfileInput,
  ModelRefDto,
  ProviderProfileDto,
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SetActiveModelInput,
  SetCompactionSettingsInput,
  SetDefaultModelPolicyInput,
  SetDefaultReasoningEffortInput,
  SetMaxStepsInput,
  SetModelFavoriteInput,
  SetReasoningEffortInput,
} from "../../types/ipc-provider";
import { cloneDto, convergeModelRefs, invalidInput } from "./defaults";
import type { MockRuntimeContext } from "./types";

function resolveConn(ctx: MockRuntimeContext, input: SaveProviderProfileInput) {
  if (input.preset === "custom" && input.custom) {
    return {
      protocol: input.custom.protocol,
      baseUrl: input.custom.baseUrl.trim().replace(/\/+$/, ""),
      supportsModelListing: true,
    };
  }
  const matched = ctx.status.providerPresets.find((p) => p.id === input.preset);
  return {
    protocol: matched?.protocol ?? "anthropic_messages",
    baseUrl: matched?.baseUrl ?? "https://api.example.com",
    supportsModelListing: matched?.supportsModelListing ?? true,
  };
}

export function handleSaveProviderProfile(
  ctx: MockRuntimeContext,
  input: SaveProviderProfileInput | undefined,
): Promise<RuntimeStatusDto> {
  if (!input?.id.trim()) return Promise.reject(invalidInput("profile id 不能为空"));
  const conn = resolveConn(ctx, input);
  const trimmedId = input.id.trim();
  const existingIdx = ctx.status.profiles.findIndex((p) => p.id === trimmedId);
  const existing = existingIdx >= 0 ? ctx.status.profiles[existingIdx] : undefined;
  const hasApiKey = input.apiKey !== undefined && input.apiKey !== null && input.apiKey.trim() !== "";

  const nextProfile: ProviderProfileDto = {
    id: trimmedId,
    name: input.name.trim(),
    preset: input.preset,
    protocol: conn.protocol,
    baseUrl: conn.baseUrl,
    ...(input.preset === "custom" && input.custom
      ? { custom: { ...input.custom, baseUrl: conn.baseUrl } }
      : {}),
    maxOutputTokens: input.maxOutputTokens ?? null,
    syncedModels: [...input.syncedModels],
    customModels: [...input.customModels],
    supportsModelListing: conn.supportsModelListing,
    apiKeyConfigured: input.clearApiKey ? false : hasApiKey ? true : (existing?.apiKeyConfigured ?? false),
    modelOverrides: cloneDto(input.modelOverrides),
    resolvedModels: cloneDto(existing?.resolvedModels ?? {}),
  };

  const nextProfiles = [...ctx.status.profiles];
  if (existingIdx >= 0) nextProfiles[existingIdx] = nextProfile;
  else nextProfiles.push(nextProfile);

  ctx.status = syncMockActiveAndRefs(ctx.status, nextProfiles, nextProfile.id);
  return Promise.resolve(cloneDto(ctx.status));
}

const hasModel = (profiles: readonly ProviderProfileDto[], pid: string, model: string) =>
  profiles.some((p) => p.id === pid && (p.syncedModels.includes(model) || p.customModels.includes(model)));
const firstModelOf = (p: ProviderProfileDto | undefined) => p?.syncedModels[0] ?? p?.customModels[0] ?? null;

function resolveMockDefault(status: RuntimeStatusDto, profiles: readonly ProviderProfileDto[], recent: readonly ModelRefDto[]) {
  if (status.defaultModelMode === "manual") {
    const dm = status.defaultModel;
    return dm && hasModel(profiles, dm.profileId, dm.model) ? dm : null;
  }
  if (recent[0] && hasModel(profiles, recent[0].profileId, recent[0].model)) return recent[0];
  if (status.activeProfileId && status.activeModel && hasModel(profiles, status.activeProfileId, status.activeModel)) {
    return { profileId: status.activeProfileId, model: status.activeModel };
  }
  const p = profiles.find((item) => firstModelOf(item) !== null);
  return p ? { profileId: p.id, model: firstModelOf(p) as string } : null;
}

export function syncMockActiveAndRefs(status: RuntimeStatusDto, profiles: ProviderProfileDto[], touchedId?: string): RuntimeStatusDto {
  const favoriteModels = convergeModelRefs(profiles, status.favoriteModels);
  const recentModels = convergeModelRefs(profiles, status.recentModels, 10);
  const manualLost = status.defaultModelMode === "manual" && status.defaultModel && !hasModel(profiles, status.defaultModel.profileId, status.defaultModel.model);
  if (manualLost) {
    return { ...status, profiles, defaultModel: null, activeProfileId: null, activeModel: null, favoriteModels, recentModels };
  }
  if (status.activeProfileId && status.activeModel && hasModel(profiles, status.activeProfileId, status.activeModel)) {
    return { ...status, profiles, favoriteModels, recentModels };
  }
  if (status.defaultModelMode === "manual") {
    const picked = resolveMockDefault(status, profiles, recentModels);
    return { ...status, profiles, activeProfileId: picked?.profileId ?? null, activeModel: picked?.model ?? null, favoriteModels, recentModels };
  }
  const byId = (id: string | null | undefined) => {
    const p = id ? profiles.find((item) => item.id === id) : undefined;
    const m = firstModelOf(p);
    return p && m ? { profileId: p.id, model: m } : null;
  };
  const picked = recentModels[0] ?? byId(status.activeProfileId) ?? byId(touchedId) ?? resolveMockDefault(status, profiles, recentModels);
  return { ...status, profiles, activeProfileId: picked?.profileId ?? null, activeModel: picked?.model ?? null, favoriteModels, recentModels };
}

export function handleDeleteProviderProfile(ctx: MockRuntimeContext, input: DeleteProviderProfileInput | undefined): Promise<RuntimeStatusDto> {
  if (!input?.profileId.trim()) return Promise.reject(invalidInput("profileId 不能为空"));
  ctx.status = syncMockActiveAndRefs(ctx.status, ctx.status.profiles.filter((p) => p.id !== input.profileId));
  return Promise.resolve(cloneDto(ctx.status));
}

export function handleSetActiveModel(ctx: MockRuntimeContext, input: SetActiveModelInput | undefined): Promise<RuntimeStatusDto> {
  if (!input?.profileId.trim() || !input.model.trim()) return Promise.reject(invalidInput("profileId 与 model 不能为空"));
  ctx.status = { ...ctx.status, activeProfileId: input.profileId, activeModel: input.model.trim() };
  return Promise.resolve(cloneDto(ctx.status));
}

export function handleSetModelFavorite(ctx: MockRuntimeContext, input: SetModelFavoriteInput | undefined): Promise<RuntimeStatusDto> {
  if (!input?.profileId.trim() || !input.model.trim()) return Promise.reject(invalidInput("profileId 与 model 不能为空"));
  const model = input.model.trim();
  const nextFavorites = input.favorite
    ? ctx.status.favoriteModels.some((item) => item.profileId === input.profileId && item.model === model)
      ? ctx.status.favoriteModels
      : [...ctx.status.favoriteModels, { profileId: input.profileId, model }]
    : ctx.status.favoriteModels.filter((item) => !(item.profileId === input.profileId && item.model === model));
  ctx.status = { ...ctx.status, favoriteModels: convergeModelRefs(ctx.status.profiles, nextFavorites) };
  return Promise.resolve(cloneDto(ctx.status));
}

export function handleSetReasoningEffort(ctx: MockRuntimeContext, input: SetReasoningEffortInput | undefined): Promise<RuntimeStatusDto> {
  if (!input) return Promise.reject(invalidInput("缺少 input 参数"));
  ctx.status = { ...ctx.status, reasoningEffort: input.effort };
  return Promise.resolve(cloneDto(ctx.status));
}

export function handleSetDefaultModelPolicy(ctx: MockRuntimeContext, input: SetDefaultModelPolicyInput | undefined): Promise<RuntimeStatusDto> {
  if (!input) return Promise.reject(invalidInput("缺少 input 参数"));
  if (input.mode === "recent" && input.defaultModel !== null) return Promise.reject(invalidInput("最近使用模式下不得指定 defaultModel"));
  if (input.mode === "manual" && (!input.defaultModel || !hasModel(ctx.status.profiles, input.defaultModel.profileId, input.defaultModel.model))) {
    return Promise.reject(invalidInput("手工指定默认模型必须提供有效的 defaultModel"));
  }
  const next: RuntimeStatusDto = { ...ctx.status, defaultModelMode: input.mode, defaultModel: input.defaultModel ? { ...input.defaultModel } : null };
  if (!next.activeProfileId || !next.activeModel) {
    const picked = resolveMockDefault(next, next.profiles, next.recentModels);
    next.activeProfileId = picked?.profileId ?? null;
    next.activeModel = picked?.model ?? null;
  }
  ctx.status = next;
  return Promise.resolve(cloneDto(ctx.status));
}

export function handleSetDefaultReasoningEffort(ctx: MockRuntimeContext, input: SetDefaultReasoningEffortInput | undefined): Promise<RuntimeStatusDto> {
  if (!input) return Promise.reject(invalidInput("缺少 input 参数"));
  ctx.status = { ...ctx.status, defaultReasoningEffort: input.effort };
  return Promise.resolve(cloneDto(ctx.status));
}

export function handleApplyChatDefaults(ctx: MockRuntimeContext): Promise<RuntimeStatusDto> {
  const recentModels = convergeModelRefs(ctx.status.profiles, ctx.status.recentModels, 10);
  const picked = resolveMockDefault(ctx.status, ctx.status.profiles, recentModels);
  ctx.status = { ...ctx.status, activeProfileId: picked?.profileId ?? null, activeModel: picked?.model ?? null, reasoningEffort: ctx.status.defaultReasoningEffort, recentModels };
  return Promise.resolve(cloneDto(ctx.status));
}

export function handleSetMaxSteps(
  ctx: MockRuntimeContext,
  input: SetMaxStepsInput | undefined,
): Promise<RuntimeStatusDto> {
  if (!input) return Promise.reject(invalidInput("缺少 input 参数"));
  ctx.status = { ...ctx.status, maxSteps: input.maxSteps };
  return Promise.resolve(cloneDto(ctx.status));
}

export function handleSetCompactionSettings(
  ctx: MockRuntimeContext,
  input: SetCompactionSettingsInput | undefined,
): Promise<RuntimeStatusDto> {
  if (!input) return Promise.reject(invalidInput("缺少 input 参数"));
  ctx.status = {
    ...ctx.status,
    autoCompactEnabled: input.autoCompactEnabled,
    autoCompactThresholdPercent: input.autoCompactThresholdPercent,
  };
  return Promise.resolve(cloneDto(ctx.status));
}
