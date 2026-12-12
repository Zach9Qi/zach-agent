// 与 src-tauri/src/dto/{approval,session,stream}.rs（serde camelCase）对齐的会话、Trace 与流式事件 IPC DTO。

import type {
  ApprovalDecision,
  ApprovalMode,
  IpcError,
  RememberOption,
} from "./ipc-common";

export interface SendMessageInput {
  sessionId?: string | null;
  content: string;
  workspaceRoot?: string | null;
  approvalMode?: ApprovalMode | null;
}

export interface StartRunAck {
  sessionId: string;
  runId: string;
  workspaceRoot?: string;
  approvalMode: ApprovalMode;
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

export interface SetSessionApprovalModeInput {
  sessionId: string;
  approvalMode: ApprovalMode;
}

export interface ResolveApprovalInput {
  sessionId: string;
  runId: string;
  toolUseId: string;
  decision: ApprovalDecision;
}

export interface ResolveApprovalAck {
  resolved: boolean;
}

export interface SessionSummaryDto {
  id: string;
  title: string;
  model?: string;
  workspaceRoot?: string;
  approvalMode: ApprovalMode;
  createdAtMs: number;
  updatedAtMs: number;
  isActive: boolean;
  costMicroUsd?: number;
}

export interface SessionCostSummaryDto {
  totalMicroUsd: number;
  pricedSteps: number;
  unpricedSteps: number;
  pricedCompactions: number;
  unpricedCompactions: number;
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
  displayText?: string;
}

// 历史 Trace 投影中的单次工具调用终态；仅前端实时归并产生的 "running" 态定义在 src/types/ui-chat.ts（G-03 / ADR-0024 第 3 节）。
export type ToolCallStatus = "completed" | "error" | "cancelled";

// 历史 Trace 投影中的单步终态；仅前端实时归并产生的 "running" 态定义在 src/types/ui-chat.ts（G-03 / ADR-0024 第 3 节）。
export type TraceStepStatus = "completed" | "cancelled" | "failed";

export interface TraceToolCallDto {
  toolUseId: string;
  toolName: string;
  arguments: unknown;
  output?: ToolOutputDto;
  durationMs?: number;
  status: ToolCallStatus;
}

export interface TokenUsageDto {
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens?: number;
  cacheCreationTokens?: number;
  reasoningTokens?: number;
  totalTokens?: number;
}

export interface PartialTokenUsageDto {
  inputTokens?: number;
  outputTokens?: number;
  cacheReadTokens?: number;
  cacheCreationTokens?: number;
  reasoningTokens?: number;
  totalTokens?: number;
}

export interface TraceStepDto {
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
  toolCalls: TraceToolCallDto[];
  error?: string;
  status: TraceStepStatus;
}

export type RunFinishedOutcome = "completed" | "cancelled" | "max_steps_exceeded" | "failed";

export interface ChatMessageDto {
  id: string;
  role: "user" | "assistant";
  content: string;
  createdAtMs: number;
  status?: RunFinishedOutcome;
  // T-019 向后兼容扩展：无 Trace 的旧会话省略 usage，steps 为空时省略。
  usage?: TokenUsageDto;
  steps?: TraceStepDto[];
}

export type CompactionTriggerKind = "auto" | "manual" | "overflow_recovery";

export type ContextUsageSource = "exact_plus_delta" | "estimated";

export type CompactSessionOutcome = "compacted" | "skipped" | "cancelled";

export interface SessionCompactionDto {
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
  readFiles: string[];
  modifiedFiles: string[];
  focusPrompt?: string;
  createdAtMs: number;
}

export interface ContextStatusDto {
  usedTokens: number;
  systemTokens: number;
  toolsTokens: number;
  messagesTokens: number;
  windowTokens: number;
  inputBudgetTokens: number;
  autoCompactThresholdTokens: number;
  usageSource: ContextUsageSource;
  compactionRecommended: boolean;
  appliedMicroPrune: boolean;
  appliedHardTruncate: boolean;
}

export interface SessionDetailDto {
  session: SessionSummaryDto;
  messages: ChatMessageDto[];
  isActive: boolean;
  compactions: SessionCompactionDto[];
  contextStatus?: ContextStatusDto;
  costSummary?: SessionCostSummaryDto;
}

export interface CompactSessionInput {
  sessionId: string;
  focus?: string | null;
}

export interface CompactSessionResultDto {
  status: CompactSessionOutcome;
  detail: SessionDetailDto;
  compaction?: SessionCompactionDto;
}

export interface RewindSessionInput {
  sessionId: string;
  messageId: string;
}

export type RewindFileAction = "restore" | "delete" | "unrestorable";

export interface RewindAffectedFileDto {
  displayPath: string;
  canonicalPath: string;
  workspaceRoot: string;
  insideWorkspace: boolean;
  action: RewindFileAction;
  unrestorableByteLen?: number;
}

export interface RewindPreviewDto {
  sessionId: string;
  messageId: string;
  targetContent: string;
  removedUserTurns: number;
  subsequentUserTurns: number;
  affectedFiles: RewindAffectedFileDto[];
  hasTerminalExec: boolean;
  blockedReason?: string;
}

export interface RewindSessionResultDto {
  detail: SessionDetailDto;
  restoredPrompt: string;
  restoredFileCount: number;
  deletedFileCount: number;
  skippedUnrestorableCount: number;
}

export type ToolOutputChannel = "stdout" | "stderr";

export type ChatStreamEvent =
  | { type: "run_started" }
  | {
      type: "user_message_committed";
      messageId: string;
      turnSeq: number;
      createdAtMs: number;
    }
  | { type: "step_started"; stepIndex: number; model?: string }
  | { type: "text_delta"; stepIndex: number; blockIndex: number; delta: string }
  | { type: "thinking_delta"; stepIndex: number; blockIndex: number; delta: string }
  | { type: "redacted_thinking"; stepIndex: number; blockIndex: number }
  | {
      type: "model_progress";
      stepIndex: number;
      model?: string;
      firstTokenMs?: number;
      usage?: PartialTokenUsageDto;
    }
  | {
      type: "model_finished";
      stepIndex: number;
      model?: string;
      firstTokenMs?: number;
      modelDurationMs: number;
      usage: TokenUsageDto;
      stopReason?: StopReasonDto;
      costMicroUsd?: number;
    }
  | {
      type: "tool_call_started";
      stepIndex: number;
      toolUseId: string;
      toolName: string;
      arguments: unknown;
    }
  | {
      type: "tool_output_delta";
      stepIndex: number;
      toolUseId: string;
      channel: ToolOutputChannel;
      text: string;
    }
  | {
      type: "approval_requested";
      stepIndex: number;
      toolUseId: string;
      toolName: string;
      arguments: unknown;
      reason: string;
      rememberOptions: RememberOption[];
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
      firstTokenMs?: number;
      modelDurationMs?: number;
      usage: TokenUsageDto;
      stopReason?: StopReasonDto;
      model?: string;
      costMicroUsd?: number;
    }
  | {
      type: "context_status_updated";
      stepIndex: number;
      status: ContextStatusDto;
    }
  | {
      type: "context_compaction_started";
      triggerKind: CompactionTriggerKind;
    }
  | {
      type: "context_compacted";
      compaction: SessionCompactionDto;
    }
  | {
      type: "context_compaction_failed";
      triggerKind: CompactionTriggerKind;
      error: string;
    }
  | {
      type: "run_finished";
      outcome: RunFinishedOutcome;
      usage: TokenUsageDto;
      finishedAtMs: number;
      error?: IpcError;
    };

export type ChatStreamEnvelope = {
  sessionId: string;
  runId: string;
  seq: number;
} & ChatStreamEvent;
