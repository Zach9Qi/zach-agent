// 与 src-tauri/src/dto/provider.rs（serde camelCase）及 ADR-0013 / ADR-0014 / ADR-0021 对齐的 Provider 与运行时状态 IPC DTO。

import type { Platform } from "./ipc-common";

export type ProtocolKind =
  | "anthropic_messages"
  | "openai_chat_completions"
  | "openai_responses";

export type ProviderPresetId =
  | "anthropic"
  | "openai"
  | "deepseek"
  | "openrouter"
  | "moonshot"
  | "zhipu"
  | "dashscope"
  | "custom";

export type BuiltInProviderPresetId = Exclude<ProviderPresetId, "custom">;

export interface ProviderPresetDto {
  id: BuiltInProviderPresetId;
  name: string;
  protocol: ProtocolKind;
  baseUrl: string;
  supportsModelListing: boolean;
  defaultModels: string[];
}

export type ReasoningEffort =
  | "none"
  | "minimal"
  | "low"
  | "medium"
  | "high"
  | "xhigh"
  | "max";

export type AuthMode = "api_key" | "bearer";

export interface CustomConnectionDto {
  protocol: ProtocolKind;
  baseUrl: string;
  authMode?: AuthMode;
  includeUsage?: boolean;
}

export interface ProviderProfileDto {
  id: string;
  name: string;
  preset: ProviderPresetId;
  protocol: ProtocolKind;
  baseUrl: string;
  custom?: CustomConnectionDto;
  maxOutputTokens: number | null;
  syncedModels: string[];
  customModels: string[];
  supportsModelListing: boolean;
  apiKeyConfigured: boolean;
  modelContextWindows: Record<string, number>;
}

export interface ModelRefDto {
  profileId: string;
  model: string;
}

export interface RuntimeStatusDto {
  platform: Platform;
  activeProfileId: string | null;
  activeModel: string | null;
  reasoningEffort: ReasoningEffort | null;
  supportedReasoningEfforts: ReasoningEffort[];
  maxSteps: number | null;
  autoCompactEnabled: boolean;
  autoCompactThresholdPercent: number;
  profiles: ProviderProfileDto[];
  providerPresets: ProviderPresetDto[];
  favoriteModels: ModelRefDto[];
  recentModels: ModelRefDto[];
}

export interface SaveProviderProfileInput {
  id: string;
  name: string;
  preset: ProviderPresetId;
  custom?: CustomConnectionDto;
  maxOutputTokens?: number | null;
  syncedModels: string[];
  customModels: string[];
  apiKey?: string | null;
  clearApiKey?: boolean;
  activate?: boolean;
  preferredModel?: string | null;
  modelContextWindows: Record<string, number>;
}

export interface DeleteProviderProfileInput {
  profileId: string;
}

export interface SetActiveModelInput {
  profileId: string;
  model: string;
}

export interface SetReasoningEffortInput {
  effort: ReasoningEffort | null;
}

export interface SetModelFavoriteInput {
  profileId: string;
  model: string;
  favorite: boolean;
}

export interface SetMaxStepsInput {
  maxSteps: number | null;
}

export interface SetCompactionSettingsInput {
  autoCompactEnabled: boolean;
  autoCompactThresholdPercent: number;
}

export interface SyncProviderModelsInput {
  profileId?: string | null;
  preset: ProviderPresetId;
  custom?: CustomConnectionDto;
  apiKey?: string | null;
}

export interface SyncProviderModelsResult {
  models: string[];
}

export interface RefreshProviderModelsInput {
  profileId: string;
}

export interface TestProviderModelInput {
  profileId?: string | null;
  preset: ProviderPresetId;
  custom?: CustomConnectionDto;
  apiKey?: string | null;
  model: string;
}

export interface TestProviderModelResult {
  model: string;
  latencyMs: number;
}
