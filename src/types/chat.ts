// 与 src-tauri/src/dto.rs（serde camelCase）及 ADR-0010 / ADR-0011 逐项对齐的 IPC 契约与前端对话模型。

export type Platform = "macos" | "windows" | "linux";

export type ProviderKind = "anthropic";

export type AuthMode = "api_key" | "bearer";

export interface RuntimeStatusDto {
  platform: Platform;
  provider: ProviderKind;
  model: string;
  baseUrl: string;
  authMode: AuthMode;
  apiKeyConfigured: boolean;
}

export interface SaveConnectionConfigInput {
  model: string;
  baseUrl: string;
  authMode: AuthMode;
  apiKey?: string | null;
  clearApiKey?: boolean;
}

export interface SendMessageInput {
  sessionId?: string | null;
  content: string;
}

export interface StartRunAck {
  sessionId: string;
  runId: string;
}

export interface CancelRunInput {
  sessionId: string;
  runId?: string | null;
}

export interface CancelRunAck {
  accepted: boolean;
}

export interface SessionIdInput {
  sessionId: string;
}

export interface RenameSessionInput {
  sessionId: string;
  title: string;
}

export interface SessionSummaryDto {
  id: string;
  title: string;
  model?: string;
  createdAtMs: number;
  updatedAtMs: number;
  isActive: boolean;
}

export interface DeleteSessionAck {
  deleted: boolean;
}

export interface ChatMessageDto {
  id: string;
  role: "user" | "assistant";
  content: string;
  status?: RunFinishedOutcome;
}

export interface SessionDetailDto {
  session: SessionSummaryDto;
  messages: ChatMessageDto[];
  isActive: boolean;
}

export type IpcErrorCode =
  | "INVALID_INPUT"
  | "MISSING_API_KEY"
  | "CREDENTIAL_ERROR"
  | "RUN_ALREADY_ACTIVE"
  | "PROVIDER_ERROR"
  | "STORAGE_ERROR"
  | "INTERNAL_ERROR";

export interface IpcError {
  code: IpcErrorCode;
  message: string;
  retryable: boolean;
}

export interface TokenUsageDto {
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens?: number;
  cacheCreationTokens?: number;
  reasoningTokens?: number;
  totalTokens?: number;
}

export type RunFinishedOutcome = "completed" | "cancelled" | "max_steps_exceeded" | "failed";

export type ChatStreamEvent =
  | { type: "run_started" }
  | { type: "step_started"; stepIndex: number }
  | { type: "text_delta"; stepIndex: number; blockIndex: number; delta: string }
  | { type: "thinking_delta"; stepIndex: number; blockIndex: number; delta: string }
  | { type: "step_finished"; stepIndex: number }
  | {
      type: "run_finished";
      outcome: RunFinishedOutcome;
      usage: TokenUsageDto;
      error?: IpcError;
    };

export type ChatStreamEnvelope = {
  sessionId: string;
  runId: string;
  seq: number;
} & ChatStreamEvent;

export type ChatMessageStatus = "streaming" | RunFinishedOutcome;

export interface ChatMessage {
  id: string;
  role: "user" | "assistant";
  content: string;
  status?: ChatMessageStatus;
  runId?: string;
  isThinking?: boolean;
  usage?: TokenUsageDto;
  error?: IpcError;
}

export type WorkbenchView = "chat" | "settings";
