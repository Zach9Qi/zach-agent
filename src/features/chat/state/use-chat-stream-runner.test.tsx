import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type * as ChatServiceModule from "@/services/chat";
import type { SendMessageStreamOptions } from "@/services/chat";
import type {
  ChatStreamEnvelope,
  SendMessageInput,
  SessionSummaryDto,
  StartRunAck,
} from "@/types/ipc-chat";

import { createChatCoordinator } from "./chat-coordinator";
import {
  commitUserMessageInTranscript,
  type SessionTranscriptState,
  type StreamSessionSink,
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
      const ack = { sessionId: "sess-1", runId: "run-1", approvalMode: "auto_edit" as const };
      options.onAck?.(ack);
      return ack;
    });

    const coord = createChatCoordinator();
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

  it("空白新会话首条发送携带待发 approvalMode 并在 ack 后重置，已有会话或保存中不越权覆盖", async () => {
    sendMessageMock.mockImplementation(async (input: { sessionId?: string | null; approvalMode?: string }, options: SendMessageStreamOptions) => {
      const ack = {
        sessionId: input.sessionId ?? "sess-new-mode",
        runId: "run-mode-1",
        approvalMode: (input.approvalMode as "read_only" | "auto_edit" | "full_auto" | undefined) ?? "auto_edit",
      };
      options.onAck?.(ack);
      return ack;
    });

    const coord = createChatCoordinator();
    const resetPendingApprovalMode = vi.fn();
    let modeSaving = false;
    const sessionSink: StreamSessionSink = {
      clearLoadingState: vi.fn(),
      clearPendingSessionError: vi.fn(),
      applyRunAccepted: vi.fn(),
      commitUserMessage: vi.fn(),
      updateAssistantMessage: vi.fn(),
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

    const { result, rerender } = renderHook(
      ({ activeSessionId }: { activeSessionId: string | null }) =>
        useChatStreamRunner({
          isDesktop: true,
          view: "chat",
          coord,
          activeSessionId,
          newSessionViewId: 0,
          readDraft: () => "只读检查仓库",
          countUserMessages: () => 0,
          activeModel: "claude-sonnet-4-5",
          isWorkspaceSaving: () => false,
          getPendingNewWorkspace: () => null,
          resetPendingWorkspace: vi.fn(),
          isApprovalModeSaving: () => modeSaving,
          getPendingNewApprovalMode: () => "read_only",
          resetPendingApprovalMode,
          pinChatToBottom: vi.fn(),
          sessionSink,
          approvalsActions: {
            recordApprovalRequested: vi.fn(),
            recordApprovalResolved: vi.fn(),
            abortRunApprovals: vi.fn(),
          },
        }),
      { initialProps: { activeSessionId: null as string | null } },
    );

    // 权限模式尚在保存时阻止发送，避免与 set_session_approval_mode 竞态。
    modeSaving = true;
    act(() => {
      result.current.handleSend();
    });
    expect(sendMessageMock).not.toHaveBeenCalled();

    modeSaving = false;
    await act(async () => {
      result.current.handleSend();
      await Promise.resolve();
    });
    expect(sendMessageMock).toHaveBeenCalledTimes(1);
    expect(sendMessageMock.mock.calls[0]?.[0]).toEqual({
      sessionId: null,
      content: "只读检查仓库",
      approvalMode: "read_only",
    });
    expect(resetPendingApprovalMode).toHaveBeenCalledOnce();

    // 已有会话再次发送绝不携带 approvalMode。
    const activeRun = coord.getActiveRun("sess-new-mode");
    expect(activeRun).toBeDefined();
    if (!activeRun) throw new Error("expected active run");
    coord.completeRun("sess-new-mode", activeRun, null);
    rerender({ activeSessionId: "sess-new-mode" });
    await act(async () => {
      result.current.handleSend();
      await Promise.resolve();
    });
    expect(sendMessageMock).toHaveBeenCalledTimes(2);
    expect(sendMessageMock.mock.calls[1]?.[0]).toEqual({
      sessionId: "sess-new-mode",
      content: "只读检查仓库",
    });
  });

  it("同一运行内重复或倒退乱序 seq 的文本、思考与工具输出增量均被精确去重，严格递增事件正常归并", async () => {
    let capturedOptions: SendMessageStreamOptions | null = null;
    sendMessageMock.mockImplementation(async (_input: unknown, options: SendMessageStreamOptions) => {
      capturedOptions = options;
      const ack = { sessionId: "sess-seq", runId: "run-seq", approvalMode: "auto_edit" as const };
      options.onAck?.(ack);
      return ack;
    });

    const coord = createChatCoordinator();
    let transcripts: Record<string, SessionTranscriptState> = {};

    const sessionSink: StreamSessionSink = {
      clearLoadingState: vi.fn(),
      clearPendingSessionError: vi.fn(),
      applyRunAccepted: vi.fn((payload) => {
        transcripts = {
          ...transcripts,
          [payload.ackSessionId]: {
            error: null,
            messages: [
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
      commitUserMessage: vi.fn(),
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
        readDraft: () => "验证乱序与重复 seq",
        countUserMessages: () => 0,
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

    const emit = (envelope: ChatStreamEnvelope) => {
      act(() => {
        capturedOptions?.onEvent(envelope);
      });
    };

    const base = { sessionId: "sess-seq", runId: "run-seq" };
    emit({ ...base, seq: 0, type: "step_started", stepIndex: 0, model: "claude-sonnet-4-5" });
    emit({ ...base, seq: 1, type: "thinking_delta", stepIndex: 0, blockIndex: 0, delta: "思路1" });
    // 重复 seq=1 必须丢弃。
    emit({ ...base, seq: 1, type: "thinking_delta", stepIndex: 0, blockIndex: 0, delta: "重复思路" });
    emit({
      ...base,
      seq: 2,
      type: "tool_call_started",
      stepIndex: 0,
      toolUseId: "tu-1",
      toolName: "exec",
      arguments: { command: "echo hi" },
    });
    emit({
      ...base,
      seq: 4,
      type: "tool_output_delta",
      stepIndex: 0,
      toolUseId: "tu-1",
      channel: "stdout",
      text: "line-2\n",
    });
    // 倒退 seq=3 与重复 seq=4 的 tool_output_delta 均不得进入批处理器。
    emit({
      ...base,
      seq: 3,
      type: "tool_output_delta",
      stepIndex: 0,
      toolUseId: "tu-1",
      channel: "stdout",
      text: "stale-line\n",
    });
    emit({
      ...base,
      seq: 4,
      type: "tool_output_delta",
      stepIndex: 0,
      toolUseId: "tu-1",
      channel: "stdout",
      text: "dup-line\n",
    });
    // 正常递增 seq=5 会先 flush 已排队的合法 tool_output_delta，再写入正文。
    emit({ ...base, seq: 5, type: "text_delta", stepIndex: 0, blockIndex: 0, delta: "第一段" });
    // 倒退 seq=2 与重复 seq=5 正文均不得重复拼接。
    emit({ ...base, seq: 2, type: "text_delta", stepIndex: 0, blockIndex: 0, delta: "乱序正文" });
    emit({ ...base, seq: 5, type: "text_delta", stepIndex: 0, blockIndex: 0, delta: "重复正文" });
    emit({ ...base, seq: 6, type: "text_delta", stepIndex: 0, blockIndex: 0, delta: "第二段" });
    emit({
      ...base,
      seq: 7,
      type: "run_finished",
      outcome: "completed",
      usage: { inputTokens: 10, outputTokens: 20 },
      finishedAtMs: 1_733_100_099_000,
    });

    const assistant = transcripts["sess-seq"]?.messages[1];
    expect(assistant?.status).toBe("completed");
    expect(assistant?.content).toBe("第一段第二段");
    expect(assistant?.steps?.[0]?.thinkingText).toBe("思路1");
    expect(assistant?.steps?.[0]?.toolCalls[0]?.liveOutput?.text).toBe("line-2\n");
  });

  it("纯图与历史引用发送透传 attachments/referencedAttachmentIds，并在 onAck 回填权威附件到乐观消息与终态快照", async () => {
    const ackAttachment = {
      id: "att-new-1",
      seqNo: 2,
      messageSeq: 1,
      filename: "clip.png",
      mediaType: "image/png",
      byteSize: 1024,
      width: 100,
      height: 80,
      createdAtMs: 1_733_100_100_000,
    };
    let capturedInput: SendMessageInput | null = null;
    let capturedOptions: SendMessageStreamOptions | null = null;
    sendMessageMock.mockImplementation(
      async (input: SendMessageInput, options: SendMessageStreamOptions) => {
        capturedInput = input;
        capturedOptions = options;
        const ack: StartRunAck = {
          sessionId: "sess-img",
          runId: "run-img",
          approvalMode: "auto_edit",
          attachments: [ackAttachment],
        };
        options.onAck?.(ack);
        return ack;
      },
    );

    const coord = createChatCoordinator();
    coord.beginSelectSession("sess-img");
    const applyRunAccepted = vi.fn();
    const sessionSink: StreamSessionSink = {
      clearLoadingState: vi.fn(),
      clearPendingSessionError: vi.fn(),
      applyRunAccepted,
      commitUserMessage: vi.fn(),
      updateAssistantMessage: vi.fn(),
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
        activeSessionId: "sess-img",
        newSessionViewId: 0,
        readDraft: () => ({
          commandId: null,
          text: "   ",
          attachments: [
            {
              id: "pending-1",
              filename: "clip.png",
              mediaType: "image/png",
              base64Data: "AAAA",
              width: 100,
              height: 80,
              byteSize: 1024,
              previewUrl: "data:image/png;base64,AAAA",
            },
          ],
          referencedAttachmentIds: ["att-old-1"],
        }),
        countUserMessages: () => 1,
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

    expect(capturedInput).toMatchObject({
      sessionId: "sess-img",
      content: "",
      attachments: [{ filename: "clip.png", mediaType: "image/png", base64Data: "AAAA" }],
      referencedAttachmentIds: ["att-old-1"],
    });
    expect(applyRunAccepted).toHaveBeenCalledWith(
      expect.objectContaining({
        ackSessionId: "sess-img",
        content: "",
        attachments: [ackAttachment],
      }),
    );

    act(() => {
      capturedOptions?.onEvent({
        sessionId: "sess-img",
        runId: "run-img",
        seq: 0,
        type: "run_finished",
        outcome: "cancelled",
        usage: { inputTokens: 0, outputTokens: 0 },
        finishedAtMs: 1_733_100_105_000,
      });
    });

    const { seq } = coord.beginSelectSession("sess-img");
    const committed = coord.commitSessionDetail("sess-img", seq);
    expect(committed.applied).toBe(true);
    if (committed.applied) {
      expect(committed.terminal?.userMessage.attachments).toEqual([ackAttachment]);
    }
  });
});
