import { upsertCompactionRecord } from "@/features/chat/compaction/compaction-helpers";
import type { FrameBatcher } from "@/features/chat/timeline/frame-batcher";
import { sumStepUsages } from "@/features/chat/timeline/step-format";
import { joinStepTexts, mergeTerminalSteps } from "@/features/chat/timeline/step-reducer";
import { parseTerminalOutput } from "@/features/chat/timeline/terminal-output";
import { firstNonEmptyLine } from "@/lib/format";
import type {
  ChatStreamEnvelope,
  CompactionTriggerKind,
  ContextStatusDto,
  RunFinishedOutcome,
  SessionCompactionDto,
  SessionSummaryDto,
  TraceStepDto,
} from "@/types/ipc-chat";
import type { IpcError, Platform } from "@/types/ipc-common";
import type { ApprovalCardItem, ChatMessage, CompactionNotice, TimelineStep } from "@/types/ui-chat";

export const NEW_SESSION_DRAFT_KEY = "__new__";
export const SESSION_TITLE_MAX_CHARS = 48;
export const EMPTY_APPROVALS: readonly ApprovalCardItem[] = [];
export const EMPTY_COMPACTIONS: readonly SessionCompactionDto[] = [];

export interface SessionTranscriptState {
  messages: ChatMessage[];
  error: IpcError | null;
  compactions?: SessionCompactionDto[];
  contextStatus?: ContextStatusDto | null;
  streamCompactingTrigger?: CompactionTriggerKind | null;
  compactionNotice?: CompactionNotice | null;
}

export interface RunAcceptedPayload {
  ackSessionId: string;
  runId: string;
  workspaceRoot?: string;
  sessionIdForRequest: string | null;
  shouldFocusNewSession: boolean;
  content: string;
  userMessageId: string;
  assistantMessageId: string;
  activeModel?: string | null;
}

/** 面向 useChatStreamRunner 的领域写入端口，避免向外泄露内部 React setState。 */
export interface StreamSessionSink {
  clearLoadingState(): void;
  clearPendingSessionError(sessionId: string | null): void;
  applyRunAccepted(payload: RunAcceptedPayload): void;
  commitUserMessage(
    sessionId: string,
    previousMessageId: string,
    committed: { messageId: string; createdAtMs: number },
  ): void;
  updateAssistantMessage(
    sessionId: string,
    assistantMessageId: string,
    updater: (item: ChatMessage) => ChatMessage,
    overrideError?: IpcError,
  ): void;
  markSessionIdle(sessionId: string): void;
  updateContextStatus(sessionId: string, status: ContextStatusDto): void;
  setStreamCompacting(sessionId: string, triggerKind: CompactionTriggerKind | null): void;
  recordStreamCompacted(sessionId: string, compaction: SessionCompactionDto): void;
  recordStreamCompactionFailed(
    sessionId: string,
    triggerKind: CompactionTriggerKind,
    error: string,
  ): void;
  refreshSessionContextStatus(sessionId: string): void;
  reportSessionError(sessionId: string, error: IpcError | null): void;
  reportNewSessionStartError(error: IpcError, isStillOnOriginView: boolean): void;
  refreshSessionsList(): void;
}

export type ToolOutputDeltaEnvelope = Extract<ChatStreamEnvelope, { type: "tool_output_delta" }>;

export interface SessionRunState {
  runId: string | null;
  assistantMessageId: string;
  userMessage: ChatMessage;
  expectedUserCount: number;
  streamedText: string;
  // 本轮实时归并的步骤时间轴（含视图层 liveOutput）；与转录状态同步，并在 run_finished 时随终态快照保留。
  steps: TimelineStep[];
  deltaBatcher: FrameBatcher<ToolOutputDeltaEnvelope>;
  controller: AbortController;
  cancelRequestedBeforeAck: boolean;
}

// 暂存本进程内刚结束且尚未写入持久化表的非 completed 终态（failed / cancelled / max_steps_exceeded），
// 切回后台已结束会话重新拉取 get_session_detail 时保留错误与终态，避免被磁盘旧快照覆盖。
export interface SessionTerminalSnapshot {
  outcome: RunFinishedOutcome;
  error?: IpcError;
  assistantMessageId: string;
  userMessage: ChatMessage;
  expectedUserCount: number;
  content: string;
  runId: string;
  finishedAtMs: number;
  steps: TraceStepDto[];
}

export function detectFallbackPlatform(): Platform {
  if (typeof navigator !== "undefined" && /Mac/i.test(navigator.userAgent)) {
    return "macos";
  }
  return "windows";
}

export function deriveTitleFromContent(content: string): string {
  const firstLine = firstNonEmptyLine(content);
  const clipped = Array.from(firstLine).slice(0, SESSION_TITLE_MAX_CHARS).join("");
  return clipped.length > 0 ? clipped : "新对话";
}

export function deriveSessionTitle(messages: readonly ChatMessage[]): string {
  const firstUser = messages.find((item) => item.role === "user");
  if (!firstUser) return "新对话";
  return deriveTitleFromContent(firstUser.content);
}

export function sortSessionsByRecency(list: readonly SessionSummaryDto[]): SessionSummaryDto[] {
  return [...list].sort((a, b) => {
    if (b.updatedAtMs !== a.updatedAtMs) return b.updatedAtMs - a.updatedAtMs;
    if (b.createdAtMs !== a.createdAtMs) return b.createdAtMs - a.createdAtMs;
    return a.id.localeCompare(b.id);
  });
}

export function mergeInitialSessionsList(
  prev: readonly SessionSummaryDto[],
  diskList: readonly SessionSummaryDto[],
  deletedSessionIds: ReadonlySet<string>,
  renamedTitles: ReadonlyMap<string, string>,
  activeRuns: ReadonlyMap<string, SessionRunState>,
): SessionSummaryDto[] {
  const byId = new Map<string, SessionSummaryDto>();
  for (const item of diskList) {
    if (deletedSessionIds.has(item.id)) continue;
    const localTitle = renamedTitles.get(item.id);
    byId.set(item.id, {
      ...item,
      ...(localTitle !== undefined ? { title: localTitle } : {}),
      isActive: item.isActive || activeRuns.has(item.id),
    });
  }
  for (const existing of prev) {
    if (deletedSessionIds.has(existing.id)) continue;
    const fromDisk = byId.get(existing.id);
    if (!fromDisk) {
      byId.set(existing.id, {
        ...existing,
        isActive: existing.isActive || activeRuns.has(existing.id),
      });
    } else {
      byId.set(existing.id, {
        ...fromDisk,
        updatedAtMs: Math.max(fromDisk.updatedAtMs, existing.updatedAtMs),
        isActive: fromDisk.isActive || existing.isActive || activeRuns.has(existing.id),
      });
    }
  }
  return sortSessionsByRecency([...byId.values()]);
}

export function upsertSessionSummary(
  prev: readonly SessionSummaryDto[],
  summary: SessionSummaryDto,
  resortWhenUpdating = false,
): SessionSummaryDto[] {
  const exists = prev.some((item) => item.id === summary.id);
  const next = exists
    ? prev.map((item) => (item.id === summary.id ? summary : item))
    : [summary, ...prev];
  return !exists || resortWhenUpdating ? sortSessionsByRecency(next) : next;
}

export function upsertAcceptedSessionSummary(
  prev: readonly SessionSummaryDto[],
  params: {
    ackSessionId: string;
    content: string;
    activeModel?: string | null;
    workspaceRoot?: string;
    now: number;
  },
): SessionSummaryDto[] {
  const existing = prev.find((item) => item.id === params.ackSessionId);
  if (existing) {
    return sortSessionsByRecency(
      prev.map((item) =>
        item.id === params.ackSessionId
          ? {
              ...item,
              ...(params.workspaceRoot !== undefined
                ? { workspaceRoot: params.workspaceRoot }
                : {}),
              updatedAtMs: Math.max(item.updatedAtMs, params.now),
              isActive: true,
            }
          : item,
      ),
    );
  }
  const created: SessionSummaryDto = {
    id: params.ackSessionId,
    title: deriveTitleFromContent(params.content),
    ...(params.activeModel ? { model: params.activeModel } : {}),
    ...(params.workspaceRoot !== undefined ? { workspaceRoot: params.workspaceRoot } : {}),
    createdAtMs: params.now,
    updatedAtMs: params.now,
    isActive: true,
  };
  return sortSessionsByRecency([created, ...prev]);
}

export function appendAcceptedRunMessages(
  prev: Record<string, SessionTranscriptState>,
  params: {
    ackSessionId: string;
    runId: string;
    content: string;
    userMessageId: string;
    assistantMessageId: string;
  },
): Record<string, SessionTranscriptState> {
  const existing = prev[params.ackSessionId] ?? { messages: [], error: null };
  return {
    ...prev,
    [params.ackSessionId]: {
      ...existing,
      error: null,
      streamCompactingTrigger: null,
      compactionNotice: null,
      messages: [
        ...existing.messages,
        { id: params.userMessageId, role: "user", content: params.content },
        {
          id: params.assistantMessageId,
          role: "assistant",
          content: "",
          status: "streaming",
          runId: params.runId,
        },
      ],
    },
  };
}

export function updateAssistantMessageInTranscript(
  prev: Record<string, SessionTranscriptState>,
  sessionId: string,
  assistantMessageId: string,
  updater: (item: ChatMessage) => ChatMessage,
  overrideError?: IpcError,
): Record<string, SessionTranscriptState> {
  const current = prev[sessionId];
  if (!current) return prev;
  return {
    ...prev,
    [sessionId]: {
      ...current,
      ...(overrideError !== undefined ? { error: overrideError } : {}),
      messages: current.messages.map((item) =>
        item.id === assistantMessageId ? updater(item) : item,
      ),
    },
  };
}

// 收到后端 user_message_committed 后，原位替换转录内乐观用户消息的临时 ID 并写入权威落盘时间戳。
export function commitUserMessageInTranscript(
  prev: Record<string, SessionTranscriptState>,
  sessionId: string,
  previousMessageId: string,
  committed: { messageId: string; createdAtMs: number },
): Record<string, SessionTranscriptState> {
  const current = prev[sessionId];
  if (!current) return prev;
  let changed = false;
  const messages = current.messages.map((item) => {
    if (item.role === "user" && item.id === previousMessageId) {
      changed = true;
      return {
        ...item,
        id: committed.messageId,
        createdAtMs: committed.createdAtMs,
      };
    }
    return item;
  });
  if (!changed) return prev;
  return {
    ...prev,
    [sessionId]: {
      ...current,
      messages,
    },
  };
}

export function mergeDetailWithTerminal(
  detailMessages: readonly ChatMessage[],
  terminal: SessionTerminalSnapshot | undefined,
): ChatMessage[] {
  const merged = detailMessages.map((item) => ({ ...item }));
  if (!terminal) return merged;

  const diskUserCount = merged.filter((item) => item.role === "user").length;
  if (diskUserCount < terminal.expectedUserCount) {
    // 若报错发生在用户消息尚未落库前，补齐本轮提问与终态助手占位，绝不误改上一轮已完成回复的状态。
    const fallbackContent = joinStepTexts(terminal.steps) || terminal.content;
    const fallbackUsage = sumStepUsages(terminal.steps);
    merged.push(terminal.userMessage);
    merged.push({
      id: terminal.assistantMessageId,
      role: "assistant",
      content: fallbackContent,
      createdAtMs: terminal.finishedAtMs,
      status: terminal.outcome,
      runId: terminal.runId,
      ...(fallbackUsage !== undefined ? { usage: fallbackUsage } : {}),
      ...(terminal.error ? { error: terminal.error } : {}),
      ...(terminal.steps.length > 0 ? { steps: terminal.steps } : {}),
    });
    return merged;
  }

  const last = merged[merged.length - 1];
  if (last && last.role === "assistant") {
    const mergedSteps = mergeTerminalSteps(last.steps ?? [], terminal.steps);
    const mergedContent = joinStepTexts(mergedSteps) || last.content || terminal.content;
    const diskUsageCount = (last.steps ?? []).filter((step) => step.usage !== undefined).length;
    const mergedUsageCount = mergedSteps.filter((step) => step.usage !== undefined).length;
    const mergedUsage =
      mergedUsageCount > diskUsageCount ? sumStepUsages(mergedSteps) : last.usage;
    merged[merged.length - 1] = {
      ...last,
      content: mergedContent,
      createdAtMs: last.createdAtMs ?? terminal.finishedAtMs,
      status: terminal.outcome,
      runId: terminal.runId,
      ...(mergedUsage !== undefined ? { usage: mergedUsage } : {}),
      ...(mergedSteps.length > 0 ? { steps: mergedSteps } : {}),
      ...(terminal.error ? { error: terminal.error } : {}),
    };
    return merged;
  }

  // 出错或取消发生在任何助手正文落盘之前时，project_session_detail 会略过空助手回合；补齐终态占位保留反馈与已收增量。
  const fallbackContent = joinStepTexts(terminal.steps) || terminal.content;
  const fallbackUsage = sumStepUsages(terminal.steps);
  merged.push({
    id: terminal.assistantMessageId,
    role: "assistant",
    content: fallbackContent,
    createdAtMs: terminal.finishedAtMs,
    status: terminal.outcome,
    runId: terminal.runId,
    ...(fallbackUsage !== undefined ? { usage: fallbackUsage } : {}),
    ...(terminal.error ? { error: terminal.error } : {}),
    ...(terminal.steps.length > 0 ? { steps: terminal.steps } : {}),
  });
  return merged;
}

export function updateInvalidWorkspaceError(
  prev: Record<string, SessionTranscriptState>,
  sessionId: string,
  nextError: IpcError | null,
): Record<string, SessionTranscriptState> {
  const entry = prev[sessionId];
  if (!entry || entry.error?.code !== "INVALID_WORKSPACE") return prev;
  return {
    ...prev,
    [sessionId]: { ...entry, error: nextError },
  };
}

export function clearMissingApiKeyError(
  prev: Record<string, SessionTranscriptState>,
): Record<string, SessionTranscriptState> {
  const next: Record<string, SessionTranscriptState> = {};
  let changed = false;
  for (const [sid, entry] of Object.entries(prev)) {
    const clearChatErr = entry.error?.code === "MISSING_API_KEY";
    const clearCompactionErr = entry.compactionNotice?.errorCode === "MISSING_API_KEY";
    if (clearChatErr || clearCompactionErr) {
      next[sid] = {
        ...entry,
        ...(clearChatErr ? { error: null } : {}),
        ...(clearCompactionErr ? { compactionNotice: null } : {}),
      };
      changed = true;
    } else {
      next[sid] = entry;
    }
  }
  return changed ? next : prev;
}

export function omitRecordKey<T>(
  prev: Record<string, T>,
  keyToRemove: string,
): Record<string, T> {
  if (!(keyToRemove in prev)) return prev;
  return Object.fromEntries(Object.entries(prev).filter(([key]) => key !== keyToRemove));
}

export function transcriptFromDetail(
  detail: { compactions: SessionCompactionDto[]; contextStatus?: ContextStatusDto },
  messages: ChatMessage[],
  error: IpcError | null = null,
  compactionNotice: CompactionNotice | null = null,
): SessionTranscriptState {
  return {
    messages,
    error,
    compactions: detail.compactions,
    contextStatus: detail.contextStatus ?? null,
    streamCompactingTrigger: null,
    compactionNotice,
  };
}

export function updateContextStatusInTranscript(
  prev: Record<string, SessionTranscriptState>,
  sessionId: string,
  status: ContextStatusDto,
): Record<string, SessionTranscriptState> {
  const existing = prev[sessionId] ?? { messages: [], error: null };
  return {
    ...prev,
    [sessionId]: { ...existing, contextStatus: status },
  };
}

export function setStreamCompactingInTranscript(
  prev: Record<string, SessionTranscriptState>,
  sessionId: string,
  triggerKind: CompactionTriggerKind | null,
): Record<string, SessionTranscriptState> {
  const existing = prev[sessionId];
  if (!existing) return prev;
  return {
    ...prev,
    [sessionId]: {
      ...existing,
      streamCompactingTrigger: triggerKind,
      ...(triggerKind !== null ? { compactionNotice: null } : {}),
    },
  };
}

export function recordStreamCompactedInTranscript(
  prev: Record<string, SessionTranscriptState>,
  sessionId: string,
  compaction: SessionCompactionDto,
): Record<string, SessionTranscriptState> {
  const existing = prev[sessionId] ?? { messages: [], error: null };
  return {
    ...prev,
    [sessionId]: {
      ...existing,
      compactions: upsertCompactionRecord(existing.compactions ?? [], compaction),
      streamCompactingTrigger: null,
      compactionNotice: null,
    },
  };
}

export function recordStreamCompactionFailedInTranscript(
  prev: Record<string, SessionTranscriptState>,
  sessionId: string,
  triggerKind: CompactionTriggerKind,
  error: string,
): Record<string, SessionTranscriptState> {
  const existing = prev[sessionId] ?? { messages: [], error: null };
  const prefix =
    triggerKind === "overflow_recovery" ? "超窗应急压缩失败：" : "自动压缩失败，已降级裁剪继续：";
  return {
    ...prev,
    [sessionId]: {
      ...existing,
      streamCompactingTrigger: null,
      compactionNotice: {
        tone: "warning",
        message: `${prefix}${error}`,
      },
    },
  };
}

export function computeRecentWorkspaces(
  pickedWorkspaces: readonly string[],
  sessions: readonly SessionSummaryDto[],
): string[] {
  const seen = new Set<string>();
  const list: string[] = [];
  for (const path of pickedWorkspaces) {
    if (path && !seen.has(path)) {
      seen.add(path);
      list.push(path);
    }
  }
  for (const session of sessions) {
    const root = session.workspaceRoot;
    if (root && !seen.has(root)) {
      seen.add(root);
      list.push(root);
    }
  }
  return list;
}

/** 从当前会话时间轴提取 terminal_exec 绑定的最新命令短标题，供 Agent 终端标签区分用途。 */
export function extractTerminalCommandLabels(
  messages: readonly ChatMessage[],
): ReadonlyMap<string, string> {
  const labels = new Map<string, string>();
  for (const message of messages) {
    for (const step of message.steps ?? []) {
      for (const call of step.toolCalls) {
        if (call.toolName !== "terminal_exec") continue;
        const args =
          typeof call.arguments === "object" && call.arguments !== null
            ? (call.arguments as Record<string, unknown>)
            : null;
        const rawCommand = typeof args?.command === "string" ? args.command : "";
        const command = firstNonEmptyLine(rawCommand).replace(/\s+/g, " ").trim();
        if (!command) continue;

        let terminalId = call.terminalId;
        if (!terminalId && call.output) {
          for (const block of call.output.content) {
            if (block.type !== "text") continue;
            const parsed = parseTerminalOutput(block.text);
            if (parsed?.status.kind === "running") {
              terminalId = parsed.status.terminalId;
              break;
            }
          }
        }
        if (
          !terminalId &&
          call.status !== "error" &&
          typeof args?.terminal_id === "string" &&
          args.terminal_id.trim()
        ) {
          terminalId = args.terminal_id.trim();
        }
        if (terminalId) {
          labels.set(terminalId, command);
        }
      }
    }
  }
  return labels;
}
