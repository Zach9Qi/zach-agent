// Provider 配置维护与通用运行偏好的薄命令 stub。

import type {
  DeleteProviderProfileInput,
  ProviderProfileDto,
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SetActiveModelInput,
  SetCompactionSettingsInput,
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

  const available = [...nextProfile.syncedModels, ...nextProfile.customModels];
  let nextActiveProfileId = ctx.status.activeProfileId;
  let nextActiveModel = ctx.status.activeModel;
  if (input.activate || nextActiveProfileId === null) nextActiveProfileId = nextProfile.id;
  if (nextActiveProfileId === nextProfile.id) {
    nextActiveModel =
      input.preferredModel && available.includes(input.preferredModel)
        ? input.preferredModel
        : nextActiveModel && available.includes(nextActiveModel)
          ? nextActiveModel
          : (available[0] ?? null);
  }
  ctx.status = {
    ...ctx.status,
    profiles: nextProfiles,
    activeProfileId: nextActiveProfileId,
    activeModel: nextActiveModel,
    favoriteModels: convergeModelRefs(nextProfiles, ctx.status.favoriteModels),
    recentModels: convergeModelRefs(nextProfiles, ctx.status.recentModels, 10),
  };
  return Promise.resolve(cloneDto(ctx.status));
}

export function handleDeleteProviderProfile(
  ctx: MockRuntimeContext,
  input: DeleteProviderProfileInput | undefined,
): Promise<RuntimeStatusDto> {
  if (!input?.profileId.trim()) return Promise.reject(invalidInput("profileId 不能为空"));
  const nextProfiles = ctx.status.profiles.filter((p) => p.id !== input.profileId);
  let nextActiveProfileId = ctx.status.activeProfileId;
  let nextActiveModel = ctx.status.activeModel;
  if (nextActiveProfileId === input.profileId) {
    const fallback = nextProfiles[0] ?? null;
    nextActiveProfileId = fallback?.id ?? null;
    nextActiveModel = fallback ? (fallback.syncedModels[0] ?? fallback.customModels[0] ?? null) : null;
  }
  ctx.status = {
    ...ctx.status,
    profiles: nextProfiles,
    activeProfileId: nextActiveProfileId,
    activeModel: nextActiveModel,
    favoriteModels: convergeModelRefs(nextProfiles, ctx.status.favoriteModels),
    recentModels: convergeModelRefs(nextProfiles, ctx.status.recentModels, 10),
  };
  return Promise.resolve(cloneDto(ctx.status));
}

export function handleSetActiveModel(
  ctx: MockRuntimeContext,
  input: SetActiveModelInput | undefined,
): Promise<RuntimeStatusDto> {
  if (!input?.profileId.trim() || !input.model.trim()) {
    return Promise.reject(invalidInput("profileId 与 model 不能为空"));
  }
  ctx.status = { ...ctx.status, activeProfileId: input.profileId, activeModel: input.model.trim() };
  return Promise.resolve(cloneDto(ctx.status));
}

export function handleSetModelFavorite(
  ctx: MockRuntimeContext,
  input: SetModelFavoriteInput | undefined,
): Promise<RuntimeStatusDto> {
  if (!input?.profileId.trim() || !input.model.trim()) {
    return Promise.reject(invalidInput("profileId 与 model 不能为空"));
  }
  const model = input.model.trim();
  const nextFavorites = input.favorite
    ? ctx.status.favoriteModels.some((item) => item.profileId === input.profileId && item.model === model)
      ? ctx.status.favoriteModels
      : [...ctx.status.favoriteModels, { profileId: input.profileId, model }]
    : ctx.status.favoriteModels.filter((item) => !(item.profileId === input.profileId && item.model === model));
  ctx.status = { ...ctx.status, favoriteModels: convergeModelRefs(ctx.status.profiles, nextFavorites) };
  return Promise.resolve(cloneDto(ctx.status));
}

export function handleSetReasoningEffort(
  ctx: MockRuntimeContext,
  input: SetReasoningEffortInput | undefined,
): Promise<RuntimeStatusDto> {
  if (!input) return Promise.reject(invalidInput("缺少 input 参数"));
  ctx.status = { ...ctx.status, reasoningEffort: input.effort };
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
