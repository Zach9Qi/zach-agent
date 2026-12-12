import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type * as ChatServiceModule from "@/services/chat";
import type { SendMessageStreamOptions } from "@/services/chat";
import type { ChatStreamEnvelope, SessionSummaryDto } from "@/types/ipc-chat";

import {
  commitUserMessageInTranscript,
  type SessionTranscriptState,
  type StreamSessionSink,
} from "./session-helpers";
import { useChatStreamRunner } from "./use-chat-stream-runner";
import { createWorkbenchCoordinator } from "./workbench-coordinator";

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
      const ack = { sessionId: "sess-1", runId: "run-1", approvalMode: "auto_edit" as const };
      options.onAck?.(ack);
      return ack;
    });

    const coord = createWorkbenchCoordinator();
    let transcripts: Record<string, SessionTranscriptState> = {};
    const sessions: SessionSummaryDto[] = [];

    const sessionSink: StreamSessionSink = {
      clearLoadingState: vi.fn(),
      clearPendingSessionError: vi.fn(),
      applyRunAccepted: vi.fn((payload) => {
        sessions.push({
          id: payload.ackSessionId,
          title: payload.content,
          approvalMode: payload.approvalMode,
          createdAtMs: 1,
          updatedAtMs: 1,
          isActive: true,
        });
        const existing = transcripts[payload.ackSessionId] ?? { messages: [], error: null };
        transcripts = {
          ...transcripts,
          [payload.ackSessionId]: {
            error: null,
            messages: [
              ...existing.messages,
              { id: payload.userMessageId, role: "user", content: payload.content },
              {
                id: payload.assistantMessageId,
                role: "assistant",
                content: "",
                status: "streaming",
                runId: payload.runId,
              },
            ],
          },
        };
      }),
      commitUserMessage: vi.fn((sessionId, previousMessageId, committed) => {
        transcripts = commitUserMessageInTranscript(
          transcripts,
          sessionId,
          previousMessageId,
          committed,
        );
      }),
      updateAssistantMessage: vi.fn((sessionId, assistantMessageId, updater, overrideError) => {
        const current = transcripts[sessionId];
        if (!current) return;
        transcripts = {
          ...transcripts,
          [sessionId]: {
            ...current,
            ...(overrideError !== undefined ? { error: overrideError } : {}),
            messages: current.messages.map((item) =>
              item.id === assistantMessageId ? updater(item) : item,
            ),
          },
        };
      }),
      markSessionIdle: vi.fn(),
      updateContextStatus: vi.fn(),
      setStreamCompacting: vi.fn(),
      recordStreamCompacted: vi.fn(),
      recordStreamCompactionFailed: vi.fn(),
      refreshSessionContextStatus: vi.fn(),
      reportSessionError: vi.fn(),
      reportNewSessionStartError: vi.fn(),
      refreshSessionsList: vi.fn(),
    };

    const { result } = renderHook(() =>
      useChatStreamRunner({
        isDesktop: true,
        view: "chat",
        coord,
        activeSessionId: null,
        newSessionViewId: 0,
        readDraft: () => "检查时间戳对齐",
        countUserMessages: (sid) =>
          transcripts[sid]?.messages.filter((item) => item.role === "user").length ?? 0,
        activeModel: "claude-sonnet-4-5",
        isWorkspaceSaving: () => false,
        getPendingNewWorkspace: () => null,
        resetPendingWorkspace: vi.fn(),
        pinChatToBottom: vi.fn(),
        sessionSink,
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
    expect(coord.getActiveRun("sess-1")?.userMessage).toEqual({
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
    expect(coord.getTerminalSnapshot("sess-1")).toMatchObject({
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
