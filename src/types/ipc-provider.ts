// 与 src-tauri/src/dto/provider.rs（serde camelCase）及 ADR-0013 / ADR-0014 对齐的 Provider 与运行时状态 IPC DTO。

import type { Platform } from "./ipc-common";

export type ProtocolKind =
  | "anthropic_messages"
  | "openai_chat_completions"
  | "openai_responses";

export type ReasoningEffort =
  | "none"
  | "minimal"
  | "low"
  | "medium"
  | "high"
  | "xhigh"
  | "max";

export type AuthMode = "api_key" | "bearer";

export interface AnthropicProfileOptionsDto {
  authMode: AuthMode;
  maxOutputTokens?: number | null;
}

export type OpenAiSystemRole = "developer" | "system";

export type OpenAiMaxTokensParam = "max_completion_tokens" | "max_tokens";

export interface OpenAiChatProfileOptionsDto {
  systemRole: OpenAiSystemRole;
  maxTokensParam: OpenAiMaxTokensParam;
  includeUsage: boolean;
}

export interface ProviderProfileDto {
  id: string;
  name: string;
  protocol: ProtocolKind;
  baseUrl: string;
  anthropic?: AnthropicProfileOptionsDto;
  openaiChat?: OpenAiChatProfileOptionsDto;
  syncedModels: string[];
  customModels: string[];
  reasoningEfforts: Record<string, ReasoningEffort>;
  supportedReasoningEfforts: ReasoningEffort[];
  apiKeyConfigured: boolean;
}

export interface RuntimeStatusDto {
  platform: Platform;
  activeProfileId: string | null;
  activeModel: string | null;
  maxSteps: number | null;
  profiles: ProviderProfileDto[];
}

export interface SaveProviderProfileInput {
  id: string;
  name: string;
  protocol: ProtocolKind;
  baseUrl: string;
  anthropic?: AnthropicProfileOptionsDto;
  openaiChat?: OpenAiChatProfileOptionsDto;
  syncedModels: string[];
  customModels: string[];
  apiKey?: string | null;
  clearApiKey?: boolean;
  activate?: boolean;
  preferredModel?: string | null;
}

export interface DeleteProviderProfileInput {
  profileId: string;
}

export interface SetActiveModelInput {
  profileId: string;
  model: string;
}

export interface SetModelReasoningEffortInput {
  profileId: string;
  model: string;
  effort: ReasoningEffort | null;
}

export interface SetMaxStepsInput {
  maxSteps: number | null;
}

export interface SyncProviderModelsInput {
  profileId?: string | null;
  protocol: ProtocolKind;
  baseUrl: string;
  anthropic?: AnthropicProfileOptionsDto;
  apiKey?: string | null;
}

export interface SyncProviderModelsResult {
  models: string[];
}
