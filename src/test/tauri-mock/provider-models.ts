// Provider 模型同步、刷新与单模型探测的薄命令 stub。

import type { IpcError } from "../../types/ipc-common";
import type {
  RefreshProviderModelsInput,
  RuntimeStatusDto,
  SyncProviderModelsInput,
  SyncProviderModelsResult,
  TestProviderModelInput,
  TestProviderModelResult,
} from "../../types/ipc-provider";
import { cloneDto, convergeModelRefs, DEFAULT_SYNCED_MODELS, invalidInput, isIpcErrorLike } from "./defaults";
import type { MockRefreshModelsOutcome, MockRuntimeContext, MockTestModelOutcome } from "./types";

export function applyRefreshedModels(
  ctx: MockRuntimeContext,
  profileId: string,
  models: readonly string[],
  overrideName?: string,
): RuntimeStatusDto {
  const dedupedSynced = [...new Set(models.map((m) => m.trim()).filter(Boolean))];
  const nextProfiles = ctx.status.profiles.map((p) =>
    p.id === profileId
      ? { ...p, ...(overrideName !== undefined ? { name: overrideName } : {}), syncedModels: dedupedSynced }
      : p,
  );
  const updatedProfile = nextProfiles.find((p) => p.id === profileId);
  const available = updatedProfile ? [...updatedProfile.syncedModels, ...updatedProfile.customModels] : [];
  let nextActiveModel = ctx.status.activeModel;
  if (ctx.status.activeProfileId === profileId && (!nextActiveModel || !available.includes(nextActiveModel))) {
    nextActiveModel = available[0] ?? null;
  }
  ctx.status = {
    ...ctx.status,
    profiles: nextProfiles,
    activeModel: nextActiveModel,
    favoriteModels: convergeModelRefs(nextProfiles, ctx.status.favoriteModels),
    recentModels: convergeModelRefs(nextProfiles, ctx.status.recentModels, 10),
  };
  return cloneDto(ctx.status);
}

export function handleSyncProviderModels(
  ctx: MockRuntimeContext,
  input: SyncProviderModelsInput | undefined,
): Promise<SyncProviderModelsResult> {
  if (!input) return Promise.reject(invalidInput("缺少 input 参数"));
  const dynamicModels = ctx.hooks?.getDynamicSyncModelsResult?.();
  if (dynamicModels) return Promise.resolve({ models: [...dynamicModels], resolvedModels: {} });
  if (ctx.config.syncModelsResponse && !Array.isArray(ctx.config.syncModelsResponse)) {
    return Promise.reject(ctx.config.syncModelsResponse);
  }
  return Promise.resolve({
    models: Array.isArray(ctx.config.syncModelsResponse)
      ? [...ctx.config.syncModelsResponse]
      : [...DEFAULT_SYNCED_MODELS],
    resolvedModels: {},
  });
}

export function handleRefreshProviderModels(
  ctx: MockRuntimeContext,
  input: RefreshProviderModelsInput | undefined,
): Promise<RuntimeStatusDto> {
  if (!input?.profileId.trim()) return Promise.reject(invalidInput("profileId 不能为空"));
  const intercepted = ctx.hooks?.interceptRefreshModels?.(input.profileId);
  if (intercepted) return intercepted;

  const nextOutcome: MockRefreshModelsOutcome =
    ctx.refreshModelsQueue.shift() ??
    ctx.hooks?.getDynamicRefreshModelsResult?.() ??
    ctx.config.refreshModelsResponse ??
    [...DEFAULT_SYNCED_MODELS];

  let refreshError: IpcError | undefined;
  let refreshModels: string[] = [...DEFAULT_SYNCED_MODELS];
  let delayMs = 0;
  if (Array.isArray(nextOutcome)) refreshModels = [...nextOutcome];
  else if (isIpcErrorLike(nextOutcome)) refreshError = nextOutcome;
  else {
    refreshError = nextOutcome.error;
    if (nextOutcome.models !== undefined) refreshModels = [...nextOutcome.models];
    delayMs = nextOutcome.delayMs ?? 0;
  }

  const finish = () =>
    refreshError
      ? Promise.reject(refreshError)
      : Promise.resolve(applyRefreshedModels(ctx, input.profileId, refreshModels));

  if (delayMs > 0) {
    return new Promise((resolve, reject) => {
      ctx.scheduleTimer(() => void finish().then(resolve, reject), delayMs);
    });
  }
  return finish();
}

export function handleTestProviderModel(
  ctx: MockRuntimeContext,
  input: TestProviderModelInput | undefined,
): Promise<TestProviderModelResult> {
  const model = input?.model.trim() ?? "";
  if (!model) return Promise.reject(invalidInput("模型名不能为空"));
  const dynamicLatency = ctx.hooks?.getDynamicTestModelLatencyMs?.();
  const nextOutcome: MockTestModelOutcome =
    ctx.testModelQueue.shift() ??
    ctx.config.testModelResponse ??
    { latencyMs: dynamicLatency ?? ctx.defaultTestModelLatencyMs };

  let testError: IpcError | undefined;
  let latencyMs = dynamicLatency ?? ctx.defaultTestModelLatencyMs;
  let delayMs = 0;
  if (isIpcErrorLike(nextOutcome)) testError = nextOutcome;
  else {
    testError = nextOutcome.error;
    if (nextOutcome.latencyMs !== undefined) latencyMs = nextOutcome.latencyMs;
    delayMs = nextOutcome.delayMs ?? 0;
  }

  const finish = () =>
    testError ? Promise.reject(testError) : Promise.resolve({ model, latencyMs });

  if (delayMs > 0) {
    return new Promise((resolve, reject) => {
      ctx.scheduleTimer(() => void finish().then(resolve, reject), delayMs);
    });
  }
  return finish();
}
