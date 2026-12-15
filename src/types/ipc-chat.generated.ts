// 由 `bun run ipc:sync` 从 crates/runtime-dto 自动生成，不要手改。

import type { ToolCallStatus, TraceStepStatus } from "./ipc-chat";
import type {
  ApprovalDecision,
  ApprovalMode,
  IpcError,
  RememberOption,
} from "./ipc-common.generated";

export type CancelRunAck = { accepted: boolean };

export type CancelRunInput = { sessionId: string; runId?: string | null };

export type ChatMessageDto = {
  id: string;
  role: ChatMessageRole;
  content: string;
  createdAtMs: number;
  status?: RunFinishedOutcome;
  usage?: TokenUsageDto;
  steps?: Array<TraceStepDto>;
  attachments?: Array<SessionAttachmentDto>;
};

export type ChatMessageRole = "user" | "assistant";

export type ChatStreamEnvelope = { sessionId: string; runId: string; seq: number } & ChatStreamEvent;

export type ChatStreamEvent =
  | { "type": "run_started" }
  | { "type": "user_message_committed"; messageId: string; turnSeq: number; createdAtMs: number }
  | { "type": "step_started"; stepIndex: number; model?: string }
  | { "type": "step_attempt_failed"; stepIndex: number; attemptIndex: number; model: string; recovery: ProviderRecoveryActionDto; errorCode?: string; errorMessage: string; retryAfterMs?: number; hadPartialOutput: boolean; durationMs: number; firstTokenMs?: number }
  | { "type": "step_retry_scheduled"; stepIndex: number; attemptIndex: number; maxAttempts: number; delayMs: number; reason: string; recovery: ProviderRecoveryActionDto; resetDraft: boolean }
  | { "type": "step_retry_resolved"; stepIndex: number; attemptIndex: number; resolution: RetryResolutionDto }
  | { "type": "text_delta"; stepIndex: number; blockIndex: number; delta: string }
  | { "type": "thinking_delta"; stepIndex: number; blockIndex: number; delta: string }
  | { "type": "redacted_thinking"; stepIndex: number; blockIndex: number }
  | { "type": "model_progress"; stepIndex: number; model?: string; firstTokenMs?: number; usage?: PartialTokenUsageDto }
  | { "type": "model_finished"; stepIndex: number; model?: string; firstTokenMs?: number; modelDurationMs: number; usage: TokenUsageDto; stopReason?: StopReasonDto; costMicroUsd?: number }
  | { "type": "tool_call_started"; stepIndex: number; toolUseId: string; toolName: string; arguments: unknown }
  | { "type": "approval_requested"; stepIndex: number; toolUseId: string; toolName: string; arguments: unknown; reason: string; rememberOptions: Array<RememberOption> }
  | { "type": "approval_resolved"; stepIndex: number; toolUseId: string; approved: boolean; reason?: string }
  | { "type": "tool_output_delta"; stepIndex: number; toolUseId: string; channel: ToolOutputChannel; text: string }
  | { "type": "tool_call_finished"; stepIndex: number; toolUseId: string; toolName: string; output: ToolOutputDto; durationMs: number }
  | { "type": "step_finished"; stepIndex: number; durationMs: number; firstTokenMs?: number; modelDurationMs?: number; usage: TokenUsageDto; stopReason?: StopReasonDto; model?: string; costMicroUsd?: number }
  | { "type": "context_status_updated"; stepIndex: number; status: ContextStatusDto }
  | { "type": "context_compaction_started"; triggerKind: CompactionTriggerKind }
  | { "type": "context_compacted"; compaction: SessionCompactionDto }
  | { "type": "context_compaction_failed"; triggerKind: CompactionTriggerKind; error: string }
  | { "type": "run_finished"; outcome: RunFinishedOutcome; usage: TokenUsageDto; finishedAtMs: number; error?: IpcError };

export type CompactionTriggerKind = "auto" | "manual" | "overflow_recovery";

export type CompactSessionInput = { sessionId: string; focus?: string | null };

export type CompactSessionOutcome = "compacted" | "skipped" | "cancelled";

export type CompactSessionResultDto = { status: CompactSessionOutcome; detail: SessionDetailDto; compaction?: SessionCompactionDto };

export type ContextStatusDto = {
  usedTokens: number;
  breakdown: ContextTokenBreakdown;
  windowTokens: number;
  windowTokensKnown: boolean;
  inputBudgetTokens: number;
  autoCompactThresholdTokens: number;
  usageSource: ContextUsageSource;
  compactionRecommended: boolean;
  appliedMicroPrune: boolean;
  appliedHardTruncate: boolean;
};

export type ContextTokenBreakdown = {
  systemTokens: number;
  toolsTokens: number;
  summaryTokens: number;
  conversationTokens: number;
  toolIoTokens: number;
  mediaTokens: number;
};

export type ContextUsageSource = "exact" | "exact_plus_delta" | "estimated";

export type CopyImageInput = { source: ImageAttachmentInput };

export type DeleteSessionAck = { deleted: boolean };

export type ImageAttachmentInput =
  | { "kind": "blob_ref"; sha256: string }
  | { "kind": "inline"; mediaType: string; base64Data: string };

export type ImageSourceDto = { "type": "url"; url: string };

export type PartialTokenUsageDto = {
  inputTokens?: number;
  outputTokens?: number;
  cacheReadTokens?: number;
  cacheCreationTokens?: number;
  reasoningTokens?: number;
  totalTokens?: number;
};

export type PickedImageFileDto = {
  sha256: string;
  mediaType: string;
  width: number;
  height: number;
  byteSize: number;
};

export type PickedImageFilesDto = { files: Array<PickedImageFileDto>; rejectedCount: number; errors?: Array<string> };

export type PickImageFilesInput = { maxCount?: number | null };

export type ProviderRecoveryActionDto =
  | "transient_transport"
  | "rate_limited_or_overloaded"
  | "context_overflow"
  | "fatal";

export type ReadImageFilesInput = { paths: Array<string>; maxCount?: number | null };

export type RenameSessionInput = { sessionId: string; title: string };

export type ResolveApprovalAck = { resolved: boolean };

export type ResolveApprovalInput = {
  sessionId: string;
  runId: string;
  toolUseId: string;
  decision: ApprovalDecision;
};

export type ResumeSessionInput = { sessionId: string };

export type RetryResolutionDto = "triggered" | "skipped_wait" | "cancelled";

export type RewindAffectedFileDto = {
  displayPath: string;
  canonicalPath: string;
  workspaceRoot: string;
  insideWorkspace: boolean;
  action: RewindFileAction;
  unrestorableByteLen?: number;
};

export type RewindFileAction = "restore" | "delete" | "unrestorable";

export type RewindPreviewDto = {
  sessionId: string;
  messageId: string;
  targetContent: string;
  removedUserTurns: number;
  subsequentUserTurns: number;
  affectedFiles: Array<RewindAffectedFileDto>;
  hasTerminalExec: boolean;
  blockedReason?: string;
};

export type RewindSessionInput = { sessionId: string; messageId: string };

export type RewindSessionResultDto = {
  detail: SessionDetailDto;
  restoredPrompt: string;
  restoredFileCount: number;
  deletedFileCount: number;
  skippedUnrestorableCount: number;
};

export type RunFinishedOutcome = "completed" | "cancelled" | "max_steps_exceeded" | "failed";

export type SaveImageAck = { saved: boolean };

export type SaveImageInput = { source: ImageAttachmentInput; suggestedName?: string | null };

export type SendMessageInput = {
  sessionId?: string | null;
  content: string;
  workspaceRoot?: string | null;
  approvalMode?: ApprovalMode | null;
  presetId?: string | null;
  attachments?: Array<ImageAttachmentInput>;
  explicitSkills?: Array<string>;
};

export type SessionAttachmentDto = {
  sha256: string;
  mediaType: string;
  byteSize: number;
  width: number;
  height: number;
};

export type SessionCompactionDto = {
  id: string;
  sessionId: string;
  anchorTurnSeq: number;
  sourceMaxSeq: number;
  firstKeptSeq: number;
  summaryText: string;
  triggerKind: CompactionTriggerKind;
  model?: string;
  tokensBefore: number;
  tokensAfter: number;
  usage?: TokenUsageDto;
  costMicroUsd?: number;
  readFiles: Array<string>;
  modifiedFiles: Array<string>;
  focusPrompt?: string;
  createdAtMs: number;
};

export type SessionCostSummaryDto = {
  totalMicroUsd: number;
  pricedSteps: number;
  unpricedSteps: number;
  pricedCompactions: number;
  unpricedCompactions: number;
};

export type SessionDetailDto = {
  session: SessionSummaryDto;
  messages: Array<ChatMessageDto>;
  isActive: boolean;
  resumable: boolean;
  compactions: Array<SessionCompactionDto>;
  contextStatus?: ContextStatusDto;
  costSummary?: SessionCostSummaryDto;
};

export type SessionIdInput = { sessionId: string };

export type SessionSummaryDto = {
  id: string;
  title: string;
  model?: string;
  workspaceRoot?: string;
  approvalMode: ApprovalMode;
  presetId?: string;
  createdAtMs: number;
  updatedAtMs: number;
  isActive: boolean;
  costMicroUsd?: number;
};

export type SetSessionApprovalModeInput = { sessionId: string; approvalMode: ApprovalMode };

export type SetSessionWorkspaceInput = { sessionId: string; workspaceRoot?: string | null };

export type SkipRetryWaitAck = { accepted: boolean };

export type SkipRetryWaitInput = { sessionId: string; runId?: string };

export type StartRunAck = {
  sessionId: string;
  runId: string;
  workspaceRoot?: string;
  approvalMode: ApprovalMode;
  presetId?: string;
  attachments?: Array<SessionAttachmentDto>;
};

export type StopReasonDto =
  | { "kind": "end_turn" }
  | { "kind": "tool_use" }
  | { "kind": "max_tokens" }
  | { "kind": "stop_sequence" }
  | { "kind": "content_filter" }
  | { "kind": "pause_turn" }
  | { "kind": "context_window_exceeded" }
  | { "kind": "other"; "value": string };

export type TokenUsageDto = {
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens?: number;
  cacheCreationTokens?: number;
  reasoningTokens?: number;
  totalTokens?: number;
};

export type ToolCallStatusDto = "running" | "completed" | "error" | "cancelled";

export type ToolImageRefDto = {
  sha256: string;
  mediaType: string;
  width: number;
  height: number;
  byteSize: number;
};

export type ToolOutputChannel = "stdout" | "stderr";

export type ToolOutputDto = { content: Array<ToolResultContentDto>; isError: boolean; displayText?: string };

export type ToolResultContentDto =
  | { "type": "text"; text: string }
  | { "type": "image"; source: ImageSourceDto }
  | { "type": "image_ref"; imageRef: ToolImageRefDto };

export type TraceAttemptDto = {
  attemptIndex: number;
  model: string;
  status: TraceAttemptStatusDto;
  errorCode?: string;
  errorMessage?: string;
  durationMs: number;
  firstTokenMs?: number;
  hadPartialOutput: boolean;
  createdAtMs: number;
};

export type TraceAttemptStatusDto = "completed" | "failed" | "cancelled";

export type TraceStepDto = {
  id: string;
  stepIndex: number;
  model?: string;
  durationMs?: number;
  firstTokenMs?: number;
  modelDurationMs?: number;
  stopReason?: StopReasonDto;
  usage?: TokenUsageDto;
  costMicroUsd?: number;
  thinkingText?: string;
  hasRedactedThinking?: boolean;
  text?: string;
  toolCalls: Array<TraceToolCallDto>;
  attempts?: Array<TraceAttemptDto>;
  error?: string;
  status: TraceStepStatus;
};

export type TraceStepStatusDto = "running" | "completed" | "cancelled" | "failed";

export type TraceToolCallDto = {
  toolUseId: string;
  toolName: string;
  arguments: unknown;
  output?: ToolOutputDto;
  durationMs?: number;
  status: ToolCallStatus;
};
