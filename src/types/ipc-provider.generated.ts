// 由 `bun run ipc:sync` 从 crates/runtime-dto 自动生成，不要手改。

import type { Platform } from "./ipc-common";
import type { BuiltInProviderPresetId } from "./ipc-provider";

export type AuthMode = "api_key" | "bearer";

export type ContextPricingTierDto = {
  aboveInputTokens: number;
  inputPerMillion: number;
  outputPerMillion: number;
  cacheReadPerMillion?: number;
  cacheWritePerMillion?: number;
};

export type CustomConnectionDto = {
  protocol: ProtocolKind;
  baseUrl: string;
  authMode?: AuthMode;
  includeUsage?: boolean;
};

export type DefaultModelMode = "recent" | "manual";

export type DeleteProviderProfileInput = { profileId: string };

export type FlatModelPricingDto = {
  inputPerMillion: number;
  outputPerMillion: number;
  cacheReadPerMillion?: number;
  cacheWritePerMillion?: number;
};

export type ModelOverrideDto = { contextWindow?: number; maxOutputTokens?: number; pricing?: FlatModelPricingDto };

export type ModelPricingDto = {
  inputPerMillion: number;
  outputPerMillion: number;
  cacheReadPerMillion?: number;
  cacheWritePerMillion?: number;
  contextTiers?: Array<ContextPricingTierDto>;
};

export type ModelRefDto = { profileId: string; model: string };

export type ProtocolKind = "anthropic_messages" | "openai_chat_completions" | "openai_responses";

export type ProviderPresetDto = {
  id: BuiltInProviderPresetId;
  name: string;
  protocol: ProtocolKind;
  baseUrl: string;
  supportsModelListing: boolean;
  defaultModels: Array<string>;
};

export type ProviderPresetId =
  | "anthropic"
  | "openai"
  | "deepseek"
  | "openrouter"
  | "moonshot"
  | "zhipu"
  | "dashscope"
  | "custom";

export type ProviderProfileDto = {
  id: string;
  name: string;
  preset: ProviderPresetId;
  protocol: ProtocolKind;
  baseUrl: string;
  custom?: CustomConnectionDto;
  maxOutputTokens: number | null;
  syncedModels: Array<string>;
  customModels: Array<string>;
  supportsModelListing: boolean;
  apiKeyConfigured: boolean;
  modelOverrides: Record<string, ModelOverrideDto>;
  resolvedModels: Record<string, ResolvedModelMetaDto>;
};

export type ReasoningEffort = "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max";

export type RefreshProviderModelsInput = { profileId: string };

export type ResolvedModelMetaDto = {
  contextWindow: number;
  maxOutputTokens?: number;
  pricing?: ModelPricingDto;
  supportsVision?: boolean;
};

export type RuntimeStatusDto = {
  platform: Platform;
  activeProfileId: string | null;
  activeModel: string | null;
  defaultModelMode: DefaultModelMode;
  defaultModel: ModelRefDto | null;
  reasoningEffort: ReasoningEffort | null;
  defaultReasoningEffort: ReasoningEffort | null;
  supportedReasoningEfforts: Array<ReasoningEffort>;
  profiles: Array<ProviderProfileDto>;
  providerPresets: Array<ProviderPresetDto>;
  favoriteModels: Array<ModelRefDto>;
  recentModels: Array<ModelRefDto>;
  maxSteps: number | null;
  autoCompactEnabled: boolean;
  autoCompactThresholdPercent: number;
};

export type SaveProviderProfileInput = {
  id: string;
  name: string;
  preset: ProviderPresetId;
  custom?: CustomConnectionDto | null;
  maxOutputTokens?: number | null;
  syncedModels: Array<string>;
  customModels: Array<string>;
  apiKey?: string | null;
  clearApiKey?: boolean;
  modelOverrides: Record<string, ModelOverrideDto>;
};

export type SetActiveModelInput = { profileId: string; model: string };

export type SetCompactionSettingsInput = { autoCompactEnabled: boolean; autoCompactThresholdPercent: number };

export type SetDefaultModelPolicyInput = { mode: DefaultModelMode; defaultModel: ModelRefDto | null };

export type SetDefaultReasoningEffortInput = { effort: ReasoningEffort | null };

export type SetMaxStepsInput = { maxSteps: number | null };

export type SetModelFavoriteInput = { profileId: string; model: string; favorite: boolean };

export type SetReasoningEffortInput = { effort: ReasoningEffort | null };

export type SyncProviderModelsInput = {
  profileId?: string | null;
  preset: ProviderPresetId;
  custom?: CustomConnectionDto | null;
  apiKey?: string | null;
};

export type SyncProviderModelsResult = { models: Array<string>; resolvedModels: Record<string, ResolvedModelMetaDto> };

export type TestProviderModelInput = {
  profileId?: string | null;
  preset: ProviderPresetId;
  custom?: CustomConnectionDto | null;
  apiKey?: string | null;
  model: string;
};

export type TestProviderModelResult = { model: string; latencyMs: number };
