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
  workspaceRoot?: string | null;
}

export interface StartRunAck {
  sessionId: string;
  runId: string;
  workspaceRoot?: string;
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

export interface SetSessionWorkspaceInput {
  sessionId: string;
  workspaceRoot?: string | null;
}

export type ApprovalRiskLevel = "low" | "medium" | "high";

export type ApprovalDecision = "once" | "always" | "deny";

export interface ResolveApprovalInput {
  sessionId: string;
  runId: string;
  toolUseId: string;
  decision: ApprovalDecision;
  reason?: string | null;
}

export interface ResolveApprovalAck {
  resolved: boolean;
}

export interface SessionSummaryDto {
  id: string;
  title: string;
  model?: string;
  workspaceRoot?: string;
  createdAtMs: number;
  updatedAtMs: number;
  isActive: boolean;
}

export interface DeleteSessionAck {
  deleted: boolean;
}

// 与内核 StopReason 的 `{ kind, value? }` 序列化结构一致；仅 other 携带脱敏后的原始值。
export type StopReasonDto =
  | {
      kind:
        | "end_turn"
        | "tool_use"
        | "max_tokens"
        | "stop_sequence"
        | "content_filter"
        | "pause_turn"
        | "context_window_exceeded";
    }
  | { kind: "other"; value: string };

export type ImageSourceDto =
  | { type: "base64"; mediaType: string; data: string }
  | { type: "url"; url: string };

export type ToolResultContentDto =
  | { type: "text"; text: string }
  | { type: "image"; source: ImageSourceDto };

export interface ToolOutputDto {
  content: ToolResultContentDto[];
  isError: boolean;
}

// running 仅由前端实时归并产生；cancelled 来自 Trace 显式记录或实时取消收口（ADR-0011 第 4 节）。
export type ToolCallStatus = "running" | "completed" | "error" | "cancelled";

// running 仅由前端实时归并产生，历史投影不会输出。
export type TraceStepStatus = "running" | "completed" | "cancelled" | "failed";

export interface TraceToolCallDto {
  toolUseId: string;
  toolName: string;
  arguments: unknown;
  output?: ToolOutputDto;
  durationMs?: number;
  status: ToolCallStatus;
}

export interface TraceStepDto {
  id: string;
  stepIndex: number;
  model?: string;
  durationMs?: number;
  stopReason?: StopReasonDto;
  usage?: TokenUsageDto;
  thinkingText?: string;
  hasRedactedThinking?: boolean;
  toolCalls: TraceToolCallDto[];
  error?: string;
  status: TraceStepStatus;
}

export interface ChatMessageDto {
  id: string;
  role: "user" | "assistant";
  content: string;
  status?: RunFinishedOutcome;
  // T-019 向后兼容扩展：无 Trace 的旧会话省略 usage，steps 为空时省略。
  usage?: TokenUsageDto;
  steps?: TraceStepDto[];
}

export interface SessionDetailDto {
  session: SessionSummaryDto;
  messages: ChatMessageDto[];
  isActive: boolean;
}

export type IpcErrorCode =
  | "INVALID_INPUT"
  | "INVALID_WORKSPACE"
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
  | { type: "redacted_thinking"; stepIndex: number; blockIndex: number }
  | {
      type: "tool_call_started";
      stepIndex: number;
      toolUseId: string;
      toolName: string;
      arguments: unknown;
    }
  | {
      type: "approval_requested";
      stepIndex: number;
      toolUseId: string;
      toolName: string;
      arguments: unknown;
      reason: string;
      riskLevel: ApprovalRiskLevel;
    }
  | {
      type: "approval_resolved";
      stepIndex: number;
      toolUseId: string;
      approved: boolean;
      reason?: string;
    }
  | {
      type: "tool_call_finished";
      stepIndex: number;
      toolUseId: string;
      toolName: string;
      output: ToolOutputDto;
      durationMs: number;
    }
  | {
      type: "step_finished";
      stepIndex: number;
      durationMs: number;
      usage: TokenUsageDto;
      stopReason?: StopReasonDto;
      model?: string;
    }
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
  steps?: TraceStepDto[];
}

export type ApprovalCardStatus = "pending" | "submitting" | "approved" | "denied" | "aborted";

export interface ApprovalCardItem {
  sessionId: string;
  runId: string;
  stepIndex: number;
  toolUseId: string;
  toolName: string;
  arguments: unknown;
  reason: string;
  riskLevel: ApprovalRiskLevel;
  status: ApprovalCardStatus;
  submittedDecision?: ApprovalDecision;
  resolvedReason?: string;
  error?: IpcError;
}

export type WorkbenchView = "chat" | "settings";
