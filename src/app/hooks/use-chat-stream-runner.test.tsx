import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type * as ChatServiceModule from "@/services/chat";
import type { SendMessageStreamOptions } from "@/services/chat";
import type { ChatStreamEnvelope, SessionSummaryDto } from "@/types/ipc-chat";

import {
  createRunRegistry,
  createSessionCoord,
  type SessionTranscriptState,
} from "./session-helpers";
import { useChatStreamRunner } from "./use-chat-stream-runner";

const sendMessageMock = vi.fn();

vi.mock("@/services/chat", async (importOriginal) => {
  const actual = await importOriginal<typeof ChatServiceModule>();
  return {
    ...actual,
    sendMessage: (...args: unknown[]) => sendMessageMock(...args),
  };
});

afterEach(() => {
  sendMessageMock.mockReset();
});

describe("useChatStreamRunner 锚点与终态时间对齐", () => {
  it("收到 user_message_committed 后原位替换转录与 runState.userMessage 的临时 ID，并在 run_finished 写入 finishedAtMs", async () => {
    let capturedOptions: SendMessageStreamOptions | null = null;
    sendMessageMock.mockImplementation(async (_input: unknown, options: SendMessageStreamOptions) => {
      capturedOptions = options;
      const ack = { sessionId: "sess-1", runId: "run-1" };
      options.onAck?.(ack);
      return ack;
    });

    const coordRef = { current: createSessionCoord() };
    const runsRef = { current: createRunRegistry() };
    let transcripts: Record<string, SessionTranscriptState> = {};
    let sessions: SessionSummaryDto[] = [];
    const setTranscripts = vi.fn(
      (
        updater:
          | Record<string, SessionTranscriptState>
          | ((prev: Record<string, SessionTranscriptState>) => Record<string, SessionTranscriptState>),
      ) => {
        transcripts = typeof updater === "function" ? updater(transcripts) : updater;
      },
    );
    const setSessions = vi.fn(
      (updater: SessionSummaryDto[] | ((prev: SessionSummaryDto[]) => SessionSummaryDto[])) => {
        sessions = typeof updater === "function" ? updater(sessions) : updater;
      },
    );

    const { result } = renderHook(() =>
      useChatStreamRunner({
        isDesktop: true,
        view: "chat",
        coordRef,
        runsRef,
        activeSessionId: null,
        newSessionViewId: 0,
        drafts: { __new__: "检查时间戳对齐" },
        transcripts,
        activeModel: "claude-sonnet-4-5",
        isWorkspaceSaving: () => false,
        getPendingNewWorkspace: () => null,
        resetPendingWorkspace: vi.fn(),
        pinChatToBottom: vi.fn(),
        sessionsActions: {
          setSessions,
          setTranscripts,
          setDrafts: vi.fn(),
          setSidebarError: vi.fn(),
          setNewSessionError: vi.fn(),
          setLoadingSessionId: vi.fn(),
          setSessionError: vi.fn(),
          refreshSessionsList: vi.fn(),
          focusAckSession: vi.fn(),
        },
        approvalsActions: {
          recordApprovalRequested: vi.fn(),
          recordApprovalResolved: vi.fn(),
          abortRunApprovals: vi.fn(),
        },
      }),
    );

    await act(async () => {
      result.current.handleSend();
      await Promise.resolve();
    });

    expect(sessions.some((s) => s.id === "sess-1")).toBe(true);
    expect(transcripts["sess-1"]?.messages[0]?.id).toMatch(/^msg-\d+$/);
    expect(transcripts["sess-1"]?.messages[0]?.createdAtMs).toBeUndefined();

    const emit = (envelope: ChatStreamEnvelope) => {
      act(() => {
        capturedOptions?.onEvent(envelope);
      });
    };

    emit({
      sessionId: "sess-1",
      runId: "run-1",
      seq: 0,
      type: "run_started",
    });
    emit({
      sessionId: "sess-1",
      runId: "run-1",
      seq: 1,
      type: "user_message_committed",
      messageId: "sess-1:msg:0",
      turnSeq: 0,
      createdAtMs: 1_733_100_010_000,
    });

    expect(transcripts["sess-1"]?.messages[0]).toEqual({
      id: "sess-1:msg:0",
      role: "user",
      content: "检查时间戳对齐",
      createdAtMs: 1_733_100_010_000,
    });
    expect(runsRef.current.activeRuns.get("sess-1")?.userMessage).toEqual({
      id: "sess-1:msg:0",
      role: "user",
      content: "检查时间戳对齐",
      createdAtMs: 1_733_100_010_000,
    });

    emit({
      sessionId: "sess-1",
      runId: "run-1",
      seq: 2,
      type: "run_finished",
      outcome: "failed",
      usage: { inputTokens: 10, outputTokens: 0 },
      finishedAtMs: 1_733_100_025_000,
      error: { code: "PROVIDER_ERROR", message: "上游超时", retryable: true },
    });

    expect(transcripts["sess-1"]?.messages[1]?.createdAtMs).toBe(1_733_100_025_000);
    expect(runsRef.current.lastTerminal.get("sess-1")).toMatchObject({
      outcome: "failed",
      finishedAtMs: 1_733_100_025_000,
      userMessage: {
        id: "sess-1:msg:0",
        role: "user",
        content: "检查时间戳对齐",
        createdAtMs: 1_733_100_010_000,
      },
    });
  });
});
