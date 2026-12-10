import type { FrameBatcher } from "@/features/chat/frame-batcher";
import { sumStepUsages } from "@/features/chat/step-format";
import { joinStepTexts, mergeTerminalSteps } from "@/features/chat/step-reducer";
import { firstNonEmptyLine } from "@/lib/format";
import type {
  ChatStreamEnvelope,
  RunFinishedOutcome,
  SessionSummaryDto,
  TraceStepDto,
} from "@/types/ipc-chat";
import type { IpcError, Platform } from "@/types/ipc-common";
import type { ApprovalCardItem, ChatMessage, TimelineStep } from "@/types/ui-chat";

export const NEW_SESSION_DRAFT_KEY = "__new__";
export const SESSION_TITLE_MAX_CHARS = 48;
export const EMPTY_APPROVALS: readonly ApprovalCardItem[] = [];

export interface SessionTranscriptState {
  messages: ChatMessage[];
  error: IpcError | null;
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

// 暂存本进程内刚结束且尚未写入 Schema v1 表的非 completed 终态（failed / cancelled / max_steps_exceeded），
// 切回后台已结束会话重新拉取 get_session_detail 时保留错误与终态，避免被 SQLite 静态 completed 覆盖。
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

// 跨会话列表、工作区与流式发送共享的同步协调状态（仅在事件回调与 effect 中读写，禁止在渲染期访问）。
export interface SessionCoord {
  activeSessionId: string | null;
  newSessionViewId: number;
  loadedSessionIds: Set<string>;
  deletedSessionIds: Set<string>;
  renamedTitles: Map<string, string>;
  userActed: boolean;
  loadSeq: number;
  listSeq: number;
}

export interface RunRegistry {
  activeRuns: Map<string, SessionRunState>;
  pendingNewRuns: Map<number, SessionRunState>;
  lastTerminal: Map<string, SessionTerminalSnapshot>;
  messageSeq: number;
}

export function createSessionCoord(): SessionCoord {
  return {
    activeSessionId: null,
    newSessionViewId: 0,
    loadedSessionIds: new Set(),
    deletedSessionIds: new Set(),
    renamedTitles: new Map(),
    userActed: false,
    loadSeq: 0,
    listSeq: 0,
  };
}

export function createRunRegistry(): RunRegistry {
  return {
    activeRuns: new Map(),
    pendingNewRuns: new Map(),
    lastTerminal: new Map(),
    messageSeq: 0,
  };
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

export function clearMissingApiKeyError(
  prev: Record<string, SessionTranscriptState>,
): Record<string, SessionTranscriptState> {
  const next: Record<string, SessionTranscriptState> = {};
  let changed = false;
  for (const [sid, entry] of Object.entries(prev)) {
    if (entry.error?.code === "MISSING_API_KEY") {
      next[sid] = { ...entry, error: null };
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
