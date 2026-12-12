// Provider 上游模型同步、刷新与单模型连通探测处理器（对齐 model_sync.rs 与 model_probe.rs）。

import type { IpcError } from "../../types/ipc-common";
import type {
  RefreshProviderModelsInput,
  RuntimeStatusDto,
  SyncProviderModelsInput,
  SyncProviderModelsResult,
  TestProviderModelInput,
  TestProviderModelResult,
} from "../../types/ipc-provider";
import {
  cloneStatus,
  convergeModelRefs,
  DEFAULT_SYNCED_MODELS,
  dedupeModelNames,
  hasControlChar,
  invalidInput,
  isIpcErrorLike,
} from "./defaults";
import { resolveProviderConnection } from "./provider-validation";
import type {
  MockRefreshModelsOutcome,
  MockRuntimeContext,
  MockTestModelOutcome,
} from "./types";

export function applyRefreshedModels(
  ctx: MockRuntimeContext,
  profileId: string,
  models: readonly string[],
  overrideName?: string,
): RuntimeStatusDto {
  const dedupedSynced = dedupeModelNames(models);
  const nextProfiles = ctx.status.profiles.map((p) => {
    if (p.id !== profileId) return p;
    return {
      ...p,
      ...(overrideName !== undefined ? { name: overrideName } : {}),
      syncedModels: dedupedSynced,
    };
  });
  const updatedProfile = nextProfiles.find((p) => p.id === profileId);
  const available = updatedProfile
    ? [...updatedProfile.syncedModels, ...updatedProfile.customModels]
    : [];
  const availableSet = new Set(available);
  let nextActiveModel = ctx.status.activeModel;
  if (ctx.status.activeProfileId === profileId) {
    if (!nextActiveModel || !availableSet.has(nextActiveModel)) {
      nextActiveModel = available[0] ?? null;
    }
  }
  ctx.status = {
    ...ctx.status,
    profiles: nextProfiles,
    activeModel: nextActiveModel,
    favoriteModels: convergeModelRefs(nextProfiles, ctx.status.favoriteModels),
    recentModels: convergeModelRefs(nextProfiles, ctx.status.recentModels, 10),
  };
  return cloneStatus(ctx.status);
}

export function handleSyncProviderModels(
  ctx: MockRuntimeContext,
  input: SyncProviderModelsInput | undefined,
): Promise<SyncProviderModelsResult> {
  if (!input) return Promise.reject(invalidInput("缺少 input 参数"));
  const conn = resolveProviderConnection(ctx.status.providerPresets, input.preset, input.custom);
  if (!conn.ok) return Promise.reject(conn.error);
  if (!conn.value.supportsModelListing) {
    return Promise.reject(invalidInput("当前服务商预设不支持自动拉取模型列表"));
  }
  const hasKey = input.apiKey !== undefined && input.apiKey !== null;
  if (hasKey) {
    if (hasControlChar(input.apiKey ?? "")) {
      return Promise.reject(invalidInput("API Key 不能包含控制字符"));
    }
    if (input.apiKey?.trim() === "") {
      return Promise.reject(invalidInput("apiKey 不能为空白字符串"));
    }
  } else {
    const saved = ctx.status.profiles.find((p) => p.id === input.profileId);
    if (!saved) {
      return Promise.reject(invalidInput("未提供临时 API 密钥时必须指向已保存的连接配置"));
    }
    if (
      saved.preset !== input.preset ||
      saved.protocol !== conn.value.protocol ||
      saved.baseUrl !== conn.value.baseUrl
    ) {
      return Promise.reject(invalidInput("修改连接配置后同步模型必须提供新的 API 密钥"));
    }
    if (!saved.apiKeyConfigured) {
      return Promise.reject({
        code: "MISSING_API_KEY",
        message: `配置「${saved.name}」尚未配置 API 密钥`,
        retryable: false,
      });
    }
  }
  const dynamicModels = ctx.hooks?.getDynamicSyncModelsResult?.();
  if (dynamicModels) {
    return Promise.resolve({ models: [...dynamicModels], resolvedModels: {} });
  }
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
  if (!input || typeof input.profileId !== "string" || !input.profileId.trim()) {
    return Promise.reject(invalidInput("profileId 不能为空"));
  }
  const intercepted = ctx.hooks?.interceptRefreshModels?.(input.profileId);
  if (intercepted) return intercepted;

  const saved = ctx.status.profiles.find((p) => p.id === input.profileId);
  if (!saved) {
    return Promise.reject(invalidInput(`连接配置 \`${input.profileId}\` 不存在`));
  }
  if (!saved.supportsModelListing) {
    return Promise.reject(invalidInput("当前服务商预设不支持自动拉取模型列表"));
  }
  if (!saved.apiKeyConfigured) {
    return Promise.reject({
      code: "MISSING_API_KEY",
      message: `连接配置 \`${saved.name}\` 尚未配置 API 密钥`,
      retryable: false,
    });
  }

  const snapshotPreset = saved.preset;
  const snapshotProtocol = saved.protocol;
  const snapshotBaseUrl = saved.baseUrl;
  const dynamicModels = ctx.hooks?.getDynamicRefreshModelsResult?.();
  const nextOutcome: MockRefreshModelsOutcome =
    ctx.refreshModelsQueue.shift() ??
    dynamicModels ??
    ctx.config.refreshModelsResponse ??
    [...DEFAULT_SYNCED_MODELS];

  let refreshError: IpcError | undefined;
  let refreshModels: string[] = [...DEFAULT_SYNCED_MODELS];
  let delayMs = 0;
  if (Array.isArray(nextOutcome)) {
    refreshModels = [...nextOutcome];
  } else if (isIpcErrorLike(nextOutcome)) {
    refreshError = nextOutcome;
  } else {
    refreshError = nextOutcome.error;
    if (nextOutcome.models !== undefined) {
      refreshModels = [...nextOutcome.models];
    }
    delayMs = nextOutcome.delayMs ?? 0;
  }

  const finishRefresh = (): Promise<RuntimeStatusDto> => {
    if (refreshError) return Promise.reject(refreshError);
    const current = ctx.status.profiles.find((p) => p.id === input.profileId);
    if (
      !current ||
      current.preset !== snapshotPreset ||
      current.protocol !== snapshotProtocol ||
      current.baseUrl !== snapshotBaseUrl
    ) {
      return Promise.reject(invalidInput("连接配置在同步期间已变更，请重试"));
    }
    return Promise.resolve(applyRefreshedModels(ctx, input.profileId, refreshModels));
  };

  if (delayMs > 0) {
    return new Promise<RuntimeStatusDto>((resolve, reject) => {
      ctx.scheduleTimer(() => {
        finishRefresh().then(resolve, reject);
      }, delayMs);
    });
  }
  return finishRefresh();
}

export function handleTestProviderModel(
  ctx: MockRuntimeContext,
  input: TestProviderModelInput | undefined,
): Promise<TestProviderModelResult> {
  const model = typeof input?.model === "string" ? input.model.trim() : "";
  if (!input || !model) {
    return Promise.reject(invalidInput("模型名不能为空"));
  }
  const conn = resolveProviderConnection(ctx.status.providerPresets, input.preset, input.custom);
  if (!conn.ok) return Promise.reject(conn.error);

  const hasKey = input.apiKey !== undefined && input.apiKey !== null;
  if (hasKey) {
    if (hasControlChar(input.apiKey ?? "")) {
      return Promise.reject(invalidInput("API Key 不能包含控制字符"));
    }
    if (!input.apiKey?.trim()) {
      return Promise.reject(invalidInput("API Key 不能为空或纯空白"));
    }
  } else {
    const saved = input.profileId
      ? ctx.status.profiles.find((p) => p.id === input.profileId)
      : undefined;
    if (!saved) {
      return Promise.reject(invalidInput("连接配置不存在"));
    }
    if (
      saved.preset !== input.preset ||
      saved.protocol !== conn.value.protocol ||
      saved.baseUrl !== conn.value.baseUrl
    ) {
      return Promise.reject(
        invalidInput(
          "修改服务商预设、协议或 Base URL 后须重新输入 API Key 或先保存配置，不允许跨地址复用已存密钥",
        ),
      );
    }
    if (!saved.apiKeyConfigured) {
      return Promise.reject({
        code: "MISSING_API_KEY",
        message: `连接配置 \`${saved.name}\` 尚未配置 API 密钥`,
        retryable: false,
      });
    }
  }

  const dynamicLatency = ctx.hooks?.getDynamicTestModelLatencyMs?.();
  const nextOutcome: MockTestModelOutcome =
    ctx.testModelQueue.shift() ??
    ctx.config.testModelResponse ??
    { latencyMs: dynamicLatency ?? ctx.defaultTestModelLatencyMs };
  let testError: IpcError | undefined;
  let latencyMs = dynamicLatency ?? ctx.defaultTestModelLatencyMs;
  let delayMs = 0;
  if (isIpcErrorLike(nextOutcome)) {
    testError = nextOutcome;
  } else {
    testError = nextOutcome.error;
    if (nextOutcome.latencyMs !== undefined) {
      latencyMs = nextOutcome.latencyMs;
    }
    delayMs = nextOutcome.delayMs ?? 0;
  }

  const finishTest = (): Promise<TestProviderModelResult> => {
    if (testError) return Promise.reject(testError);
    return Promise.resolve({ model, latencyMs });
  };

  if (delayMs > 0) {
    return new Promise<TestProviderModelResult>((resolve, reject) => {
      ctx.scheduleTimer(() => {
        finishTest().then(resolve, reject);
      }, delayMs);
    });
  }
  return finishTest();
}
