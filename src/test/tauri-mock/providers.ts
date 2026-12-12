// Provider 配置维护、激活/收藏模型与通用运行偏好处理器（对齐 profile_ops.rs）。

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
import { cloneStatus, convergeModelRefs, hasControlChar, invalidInput } from "./defaults";
import {
  reconcileMockResolvedModels,
  resolveProviderConnection,
  validateMaxOutputTokensForProtocol,
  validateModelOverrides,
  validateProfileUpdateBoundary,
} from "./provider-validation";
import type { MockRuntimeContext } from "./types";

export function handleSaveProviderProfile(
  ctx: MockRuntimeContext,
  input: SaveProviderProfileInput | undefined,
): Promise<RuntimeStatusDto> {
  if (!input) return Promise.reject(invalidInput("缺少 input 参数"));
  if (!input.id.trim()) return Promise.reject(invalidInput("profile id 不能为空"));
  if (!input.name.trim()) return Promise.reject(invalidInput("配置名称不能为空"));

  const conn = resolveProviderConnection(ctx.status.providerPresets, input.preset, input.custom);
  if (!conn.ok) return Promise.reject(conn.error);

  const maxOutRes = validateMaxOutputTokensForProtocol(conn.value.protocol, input.maxOutputTokens);
  if (!maxOutRes.ok) return Promise.reject(maxOutRes.error);

  const overridesResult = validateModelOverrides(input.modelOverrides);
  if (!overridesResult.ok) return Promise.reject(overridesResult.error);

  const hasApiKey = input.apiKey !== undefined && input.apiKey !== null;
  if (hasApiKey) {
    if (hasControlChar(input.apiKey ?? "")) {
      return Promise.reject(invalidInput("API Key 不能包含控制字符"));
    }
    if (input.apiKey?.trim() === "") {
      return Promise.reject(invalidInput("apiKey 不能为空白字符串"));
    }
  }
  if (hasApiKey && input.clearApiKey) {
    return Promise.reject(invalidInput("不能同时设置 apiKey 与 clearApiKey"));
  }

  const trimmedId = input.id.trim();
  const existingIdx = ctx.status.profiles.findIndex((p) => p.id === trimmedId);
  const existingProfile = existingIdx >= 0 ? ctx.status.profiles[existingIdx] : undefined;
  if (existingProfile) {
    const boundaryErr = validateProfileUpdateBoundary(
      existingProfile,
      input.preset,
      conn.value.baseUrl,
      hasApiKey,
      Boolean(input.clearApiKey),
    );
    if (boundaryErr) return Promise.reject(boundaryErr);
  }

  const prevConfigured = existingProfile?.apiKeyConfigured ?? false;
  const nextProfile: ProviderProfileDto = {
    id: trimmedId,
    name: input.name.trim(),
    preset: input.preset,
    protocol: conn.value.protocol,
    baseUrl: conn.value.baseUrl,
    ...(input.preset === "custom" && input.custom
      ? { custom: { ...input.custom, baseUrl: conn.value.baseUrl } }
      : {}),
    maxOutputTokens: maxOutRes.value,
    syncedModels: [...input.syncedModels],
    customModels: [...input.customModels],
    supportsModelListing: conn.value.supportsModelListing,
    apiKeyConfigured: input.clearApiKey ? false : hasApiKey ? true : prevConfigured,
    modelOverrides: overridesResult.value,
    resolvedModels: reconcileMockResolvedModels(
      [...input.syncedModels, ...input.customModels],
      overridesResult.value,
      existingProfile?.resolvedModels,
      existingProfile?.modelOverrides,
    ),
  };

  const nextProfiles = [...ctx.status.profiles];
  if (existingIdx >= 0) {
    nextProfiles[existingIdx] = nextProfile;
  } else {
    nextProfiles.push(nextProfile);
  }
  const available = [...nextProfile.syncedModels, ...nextProfile.customModels];
  let nextActiveProfileId = ctx.status.activeProfileId;
  let nextActiveModel = ctx.status.activeModel;
  if (input.activate || nextActiveProfileId === null) {
    nextActiveProfileId = nextProfile.id;
  }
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
  return Promise.resolve(cloneStatus(ctx.status));
}

export function handleDeleteProviderProfile(
  ctx: MockRuntimeContext,
  input: DeleteProviderProfileInput | undefined,
): Promise<RuntimeStatusDto> {
  if (!input || !input.profileId.trim()) {
    return Promise.reject(invalidInput("profileId 不能为空"));
  }
  if (!ctx.status.profiles.some((p) => p.id === input.profileId)) {
    return Promise.reject(invalidInput(`连接配置 \`${input.profileId}\` 不存在`));
  }
  const nextProfiles = ctx.status.profiles.filter((p) => p.id !== input.profileId);
  let nextActiveProfileId = ctx.status.activeProfileId;
  let nextActiveModel = ctx.status.activeModel;
  if (nextActiveProfileId === input.profileId) {
    const fallback = nextProfiles[0] ?? null;
    nextActiveProfileId = fallback?.id ?? null;
    nextActiveModel = fallback
      ? (fallback.syncedModels[0] ?? fallback.customModels[0] ?? null)
      : null;
  }
  ctx.status = {
    ...ctx.status,
    profiles: nextProfiles,
    activeProfileId: nextActiveProfileId,
    activeModel: nextActiveModel,
    favoriteModels: convergeModelRefs(nextProfiles, ctx.status.favoriteModels),
    recentModels: convergeModelRefs(nextProfiles, ctx.status.recentModels, 10),
  };
  return Promise.resolve(cloneStatus(ctx.status));
}

export function handleSetActiveModel(
  ctx: MockRuntimeContext,
  input: SetActiveModelInput | undefined,
): Promise<RuntimeStatusDto> {
  if (!input || !input.profileId.trim() || !input.model.trim()) {
    return Promise.reject(invalidInput("profileId 与 model 不能为空"));
  }
  const profile = ctx.status.profiles.find((p) => p.id === input.profileId);
  if (!profile) {
    return Promise.reject(invalidInput(`连接配置 \`${input.profileId}\` 不存在`));
  }
  const nextModel = input.model.trim();
  const available = [...profile.syncedModels, ...profile.customModels];
  if (!available.includes(nextModel)) {
    return Promise.reject(invalidInput(`模型 \`${input.model}\` 不在配置可用列表中`));
  }
  ctx.status = {
    ...ctx.status,
    activeProfileId: profile.id,
    activeModel: nextModel,
  };
  return Promise.resolve(cloneStatus(ctx.status));
}

export function handleSetModelFavorite(
  ctx: MockRuntimeContext,
  input: SetModelFavoriteInput | undefined,
): Promise<RuntimeStatusDto> {
  if (!input || !input.profileId.trim() || !input.model.trim()) {
    return Promise.reject(invalidInput("profileId 与 model 不能为空"));
  }
  const profile = ctx.status.profiles.find((p) => p.id === input.profileId);
  if (!profile) {
    return Promise.reject(invalidInput(`连接配置 \`${input.profileId}\` 不存在`));
  }
  const model = input.model.trim();
  const available = [...profile.syncedModels, ...profile.customModels];
  if (!available.includes(model)) {
    return Promise.reject(invalidInput(`模型 \`${model}\` 不在配置可用列表中`));
  }
  const nextFavorites = input.favorite
    ? ctx.status.favoriteModels.some(
        (item) => item.profileId === profile.id && item.model === model,
      )
      ? ctx.status.favoriteModels
      : [...ctx.status.favoriteModels, { profileId: profile.id, model }]
    : ctx.status.favoriteModels.filter(
        (item) => !(item.profileId === profile.id && item.model === model),
      );
  ctx.status = {
    ...ctx.status,
    favoriteModels: convergeModelRefs(ctx.status.profiles, nextFavorites),
  };
  return Promise.resolve(cloneStatus(ctx.status));
}

export function handleSetReasoningEffort(
  ctx: MockRuntimeContext,
  input: SetReasoningEffortInput | undefined,
): Promise<RuntimeStatusDto> {
  if (!input) return Promise.reject(invalidInput("缺少 input 参数"));
  if (input.effort !== null && !ctx.status.supportedReasoningEfforts.includes(input.effort)) {
    return Promise.reject(invalidInput(`全局思考强度不支持 \`${input.effort}\``));
  }
  ctx.status = { ...ctx.status, reasoningEffort: input.effort };
  return Promise.resolve(cloneStatus(ctx.status));
}

export function handleSetMaxSteps(
  ctx: MockRuntimeContext,
  input: SetMaxStepsInput | undefined,
): Promise<RuntimeStatusDto> {
  if (!input) return Promise.reject(invalidInput("缺少 input 参数"));
  if (
    input.maxSteps !== null &&
    (!Number.isInteger(input.maxSteps) || input.maxSteps < 1 || input.maxSteps > 1000)
  ) {
    return Promise.reject(invalidInput("单轮最大步数须为 1 到 1000 之间的整数"));
  }
  ctx.status = { ...ctx.status, maxSteps: input.maxSteps };
  return Promise.resolve(cloneStatus(ctx.status));
}

export function handleSetCompactionSettings(
  ctx: MockRuntimeContext,
  input: SetCompactionSettingsInput | undefined,
): Promise<RuntimeStatusDto> {
  if (!input) return Promise.reject(invalidInput("缺少 input 参数"));
  if (
    typeof input.autoCompactEnabled !== "boolean" ||
    !Number.isInteger(input.autoCompactThresholdPercent) ||
    input.autoCompactThresholdPercent < 50 ||
    input.autoCompactThresholdPercent > 85
  ) {
    return Promise.reject(invalidInput("自动压缩阈值须在 50 到 85 之间"));
  }
  ctx.status = {
    ...ctx.status,
    autoCompactEnabled: input.autoCompactEnabled,
    autoCompactThresholdPercent: input.autoCompactThresholdPercent,
  };
  return Promise.resolve(cloneStatus(ctx.status));
}
