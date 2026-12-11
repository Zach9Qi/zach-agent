// 前端对话、实时时间轴与流内审批卡片视图态类型（不进 IPC 黄金契约与后端序列化）。

import type {
  PartialTokenUsageDto,
  RunFinishedOutcome,
  TokenUsageDto,
  ToolCallStatus,
  TraceStepDto,
  TraceStepStatus,
  TraceToolCallDto,
} from "./ipc-chat";
import type { ApprovalDecision, ApprovalRiskLevel, IpcError, IpcErrorCode } from "./ipc-common";

// running 仅由前端实时归并产生，不进入后端历史投影与 IPC 契约（G-03 / ADR-0024 第 3 节）。
export type TimelineToolCallStatus = "running" | ToolCallStatus;
export type TimelineStepStatus = "running" | TraceStepStatus;

// 前端实时视图层扩展：不进 IPC 契约与黄金夹具，仅承载运行中与取消刚结束时的尾部 64 KiB 实时输出（ADR-0015 第 6 节）。
export interface LiveOutput {
  text: string;
  truncated: boolean;
}

export type TimelineToolCall = Omit<TraceToolCallDto, "status"> & {
  status: TimelineToolCallStatus;
  liveOutput?: LiveOutput;
  // 运行期由 tool_terminal_bound 绑定的托管终端 ID（仅视图层，经 stripLiveOutput 剥离；ADR-0026 第 4 节）。
  terminalId?: string;
  // 运行中工具的瞬态秒表与审批等待挂起状态（仅视图层，经 stripLiveOutput 剥离；ADR-0019 第 1 节）。
  startedAtMs?: number;
  pausedAtMs?: number;
  excludedWaitMs?: number;
};

/** 对话时间轴卡片消费的右侧内置终端窄只读状态（零跨 feature 导入；ADR-0026 第 5 节）。 */
export interface TimelineTerminalLinkState {
  readonly terminalId: string;
  readonly role: "user" | "agent";
  readonly running: boolean;
  readonly awaitingInput: boolean;
}

/** 对话时间轴与右侧终端面板的双向联动窄端口。 */
export interface TimelineTerminalLink {
  readonly terminalsById?: ReadonlyMap<string, TimelineTerminalLinkState>;
  readonly onOpenTerminal?: (terminalId: string) => void;
}

export type TimelineStep = Omit<TraceStepDto, "toolCalls" | "status"> & {
  status: TimelineStepStatus;
  toolCalls: TimelineToolCall[];
  // 前端流式按块归并缓存（仅视图层，不进 IPC 契约，经 stripLiveOutput 剥离；ADR-0017 第 2 节）。
  textBlocks?: Record<number, string>;
  // 前端流式真实增量观测与瞬态计时字段（仅视图层，不进 IPC 契约，经 stripLiveOutput 剥离；ADR-0019 第 1、5 节）。
  liveUsage?: PartialTokenUsageDto;
  startedAtMs?: number;
  pausedAtMs?: number;
  excludedWaitMs?: number;
  thinkingStartedAtMs?: number;
  thinkingDurationMs?: number;
};

export type ChatMessageStatus = "streaming" | RunFinishedOutcome;

export interface ChatMessage {
  id: string;
  role: "user" | "assistant";
  content: string;
  createdAtMs?: number;
  status?: ChatMessageStatus;
  runId?: string;
  isThinking?: boolean;
  usage?: TokenUsageDto;
  error?: IpcError;
  steps?: TimelineStep[];
}

export interface CompactionNotice {
  readonly tone: "info" | "warning" | "error";
  readonly message: string;
  readonly errorCode?: IpcErrorCode;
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
