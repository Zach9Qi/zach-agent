import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type * as ChatServiceModule from "@/services/chat";
import type { SendMessageStreamOptions } from "@/services/chat";
import type {
  ChatStreamEnvelope,
  SendMessageInput,
  SessionDetailDto,
  SessionSummaryDto,
  StartRunAck,
} from "@/types/ipc-chat";

import { createChatCoordinator } from "./chat-coordinator";
import {
  commitUserMessageInTranscript,
  type SessionTranscriptState,
  type StreamSessionSink,
} from "./session-helpers";
import { useChatSessions } from "./use-chat-sessions";
import { useChatStreamRunner } from "./use-chat-stream-runner";

const sendMessageMock = vi.fn();
const listSessionsMock = vi.fn(async (): Promise<SessionSummaryDto[]> => []);
const getSessionDetailMock = vi.fn<() => Promise<SessionDetailDto>>();

vi.mock("@/services/chat", async (importOriginal) => {
  const actual = await importOriginal<typeof ChatServiceModule>();
  return {
    ...actual,
    sendMessage: (...args: Parameters<typeof ChatServiceModule.sendMessage>) =>
      sendMessageMock(...args),
    listSessions: () => listSessionsMock(),
    getSessionDetail: () => getSessionDetailMock(),
  };
});

afterEach(() => {
  sendMessageMock.mockReset();
  listSessionsMock.mockReset();
  listSessionsMock.mockResolvedValue([]);
  getSessionDetailMock.mockReset();
});

function createTranscriptHarness() {
  let transcripts: Record<string, SessionTranscriptState> = {};
  const sessions: SessionSummaryDto[] = [];
  const sink = createMockSessionSink({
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
            { id: payload.assistantMessageId, role: "assistant", content: "", status: "streaming", runId: payload.runId },
          ],
        },
      };
    }),
    commitUserMessage: vi.fn((sessionId, previousMessageId, committed) => {
      transcripts = commitUserMessageInTranscript(transcripts, sessionId, previousMessageId, committed);
    }),
    updateAssistantMessage: vi.fn((sessionId, assistantMessageId, updater, overrideError) => {
      const current = transcripts[sessionId];
      if (!current) return;
      transcripts = {
        ...transcripts,
        [sessionId]: {
          ...current,
          ...(overrideError !== undefined ? { error: overrideError } : {}),
          messages: current.messages.map((item) => (item.id === assistantMessageId ? updater(item) : item)),
        },
      };
    }),
  });
  return { getTranscripts: () => transcripts, sessions, sink };
}

function createMockApprovals() {
  return {
    recordApprovalRequested: vi.fn(),
    recordApprovalResolved: vi.fn(),
    abortRunApprovals: vi.fn(),
  };
}

type RunnerProps = Parameters<typeof useChatStreamRunner>[0];

function createRunnerProps(
  overrides: Partial<RunnerProps> & Pick<RunnerProps, "coord" | "readDraft" | "sessionSink">,
): RunnerProps {
  return {
    isDesktop: true,
    view: "chat",
    activeSessionId: null,
    newSessionViewId: 0,
    countUserMessages: () => 0,
    activeModel: "claude-sonnet-4-5",
    isWorkspaceSaving: () => false,
    getPendingNewWorkspace: () => null,
    resetPendingWorkspace: vi.fn(),
    pinChatToBottom: vi.fn(),
    approvalsActions: createMockApprovals(),
    ...overrides,
  };
}

function createMockSessionSink(overrides: Partial<StreamSessionSink> = {}): StreamSessionSink {
  return {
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
    ...overrides,
  };
}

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
    const { getTranscripts, sessions, sink: sessionSink } = createTranscriptHarness();

    const { result } = renderHook(() =>
      useChatStreamRunner(
        createRunnerProps({
          coord,
          readDraft: () => "检查时间戳对齐",
          countUserMessages: (sid) =>
            getTranscripts()[sid]?.messages.filter((item) => item.role === "user").length ?? 0,
          sessionSink,
        }),
      ),
    );

    await act(async () => {
      result.current.handleSend();
      await Promise.resolve();
    });

    expect(sessions.some((s) => s.id === "sess-1")).toBe(true);
    expect(getTranscripts()["sess-1"]?.messages[0]?.id).toMatch(/^msg-\d+$/);
    expect(getTranscripts()["sess-1"]?.messages[0]?.createdAtMs).toBeUndefined();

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

    expect(getTranscripts()["sess-1"]?.messages[0]).toEqual({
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

    expect(getTranscripts()["sess-1"]?.messages[1]?.createdAtMs).toBe(1_733_100_025_000);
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
    const sessionSink = createMockSessionSink();

    const { result, rerender } = renderHook(
      ({ activeSessionId }: { activeSessionId: string | null }) =>
        useChatStreamRunner(
          createRunnerProps({
            coord,
            activeSessionId,
            readDraft: () => "只读检查仓库",
            isApprovalModeSaving: () => modeSaving,
            getPendingNewApprovalMode: () => "read_only",
            resetPendingApprovalMode,
            sessionSink,
          }),
        ),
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
    const { getTranscripts, sink: sessionSink } = createTranscriptHarness();

    const { result } = renderHook(() =>
      useChatStreamRunner(
        createRunnerProps({
          coord,
          readDraft: () => "验证乱序与重复 seq",
          sessionSink,
        }),
      ),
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

    const assistant = getTranscripts()["sess-seq"]?.messages[1];
    expect(assistant?.status).toBe("completed");
    expect(assistant?.content).toBe("第一段第二段");
    expect(assistant?.steps?.[0]?.thinkingText).toBe("思路1");
    expect(assistant?.steps?.[0]?.toolCalls[0]?.liveOutput?.text).toBe("line-2\n");
  });

  it("纯图发送透传 attachments（不含 referencedAttachmentIds），并在 onAck 回填权威附件到乐观消息与终态快照", async () => {
    const ackAttachment = {
      sha256: "c".repeat(64),
      mediaType: "image/png",
      byteSize: 1024,
      width: 100,
      height: 80,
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
    const sessionSink = createMockSessionSink({ applyRunAccepted });

    const { result } = renderHook(() =>
      useChatStreamRunner(
        createRunnerProps({
          coord,
          activeSessionId: "sess-img",
          countUserMessages: () => 1,
          sessionSink,
          readDraft: () => ({
            commandId: null,
            text: "   ",
            attachments: [
              {
                id: "pending-1",
                source: "blob_ref",
                sha256: "e".repeat(64),
                mediaType: "image/png",
                width: 100,
                height: 80,
                byteSize: 1024,
              },
            ],
          }),
        }),
      ),
    );

    await act(async () => {
      result.current.handleSend();
      await Promise.resolve();
    });

    expect(capturedInput).toMatchObject({
      sessionId: "sess-img",
      content: "",
      attachments: [{ kind: "blob_ref", sha256: "e".repeat(64) }],
    });
    expect(capturedInput).not.toHaveProperty("referencedAttachmentIds");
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

  it("流中消费 context_status_updated 与 context_compaction_* 事件并分发至 sessionSink", async () => {
    let capturedOptions: SendMessageStreamOptions | null = null;
    sendMessageMock.mockImplementationOnce(async (_input: unknown, options: SendMessageStreamOptions) => {
      capturedOptions = options;
      const ack = { sessionId: "sess-ctx", runId: "run-ctx", approvalMode: "auto_edit" as const };
      options.onAck?.(ack);
      return ack;
    });

    const sessionSink = createMockSessionSink();
    const coord = createChatCoordinator();
    coord.beginSelectSession("sess-ctx");

    const { result } = renderHook(() =>
      useChatStreamRunner(
        createRunnerProps({
          coord,
          activeSessionId: "sess-ctx",
          readDraft: () => "触发上下文事件",
          countUserMessages: () => 1,
          sessionSink,
        }),
      ),
    );

    await act(async () => {
      result.current.handleSend();
      await Promise.resolve();
    });

    const emit = (ev: ChatStreamEnvelope) => {
      act(() => {
        capturedOptions?.onEvent(ev);
      });
    };

    const status = {
      usedTokens: 50_000,
      breakdown: { systemTokens: 1_000, toolsTokens: 2_000, summaryTokens: 0, conversationTokens: 30_000, toolIoTokens: 17_000, mediaTokens: 0 },
      windowTokens: 100_000, windowTokensKnown: true, inputBudgetTokens: 90_000, autoCompactThresholdTokens: 76_500,
      usageSource: "exact" as const, compactionRecommended: false, appliedMicroPrune: false, appliedHardTruncate: false,
    };
    const compaction = {
      id: "cmp-stream", sessionId: "sess-ctx", anchorTurnSeq: 1, sourceMaxSeq: 2, firstKeptSeq: 3, summaryText: "摘要",
      triggerKind: "auto" as const, tokensBefore: 50_000, tokensAfter: 12_000, readFiles: [], modifiedFiles: [], createdAtMs: 1000,
    };

    emit({ sessionId: "sess-ctx", runId: "run-ctx", seq: 0, type: "context_status_updated", stepIndex: 0, status });
    emit({ sessionId: "sess-ctx", runId: "run-ctx", seq: 1, type: "context_compaction_started", triggerKind: "auto" });
    emit({ sessionId: "sess-ctx", runId: "run-ctx", seq: 2, type: "context_compacted", compaction });
    emit({ sessionId: "sess-ctx", runId: "run-ctx", seq: 3, type: "context_compaction_failed", triggerKind: "overflow_recovery", error: "超时" });
    emit({ sessionId: "sess-ctx", runId: "run-ctx", seq: 4, type: "run_finished", outcome: "completed", usage: { inputTokens: 1, outputTokens: 1 }, finishedAtMs: 2000 });

    expect(sessionSink.updateContextStatus).toHaveBeenCalledWith("sess-ctx", status);
    expect(sessionSink.setStreamCompacting).toHaveBeenCalledWith("sess-ctx", "auto");
    expect(sessionSink.recordStreamCompacted).toHaveBeenCalledWith("sess-ctx", compaction);
    expect(sessionSink.recordStreamCompactionFailed).toHaveBeenCalledWith("sess-ctx", "overflow_recovery", "超时");
    expect(sessionSink.setStreamCompacting).toHaveBeenLastCalledWith("sess-ctx", null);
    expect(sessionSink.refreshSessionContextStatus).toHaveBeenCalledWith("sess-ctx");
  });

  it("model_progress 与审批事件同步流式步骤快照并按序驱动 approvalsActions", async () => {
    let capturedOptions: SendMessageStreamOptions | null = null;
    sendMessageMock.mockImplementation(async (_input: unknown, options: SendMessageStreamOptions) => {
      capturedOptions = options;
      const ack = { sessionId: "sess-flow", runId: "run-flow", approvalMode: "auto_edit" as const };
      options.onAck?.(ack);
      return ack;
    });

    const coord = createChatCoordinator();
    coord.beginSelectSession("sess-flow");
    const { getTranscripts, sink: sessionSink } = createTranscriptHarness();
    const approvalsActions = createMockApprovals();

    let now = 10_000;
    const dateNowSpy = vi.spyOn(Date, "now").mockImplementation(() => now);
    try {
      const { result } = renderHook(() =>
        useChatStreamRunner(
          createRunnerProps({
            coord,
            activeSessionId: "sess-flow",
            readDraft: () => "执行并审批",
            countUserMessages: () => 1,
            sessionSink,
            approvalsActions,
          }),
        ),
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

      emit({ sessionId: "sess-flow", runId: "run-flow", seq: 0, type: "step_started", stepIndex: 0, model: "claude-sonnet-4-5" });
      emit({
        sessionId: "sess-flow",
        runId: "run-flow",
        seq: 1,
        type: "model_progress",
        stepIndex: 0,
        firstTokenMs: 120,
        usage: { inputTokens: 800, cacheReadTokens: 600 },
      });
      expect(getTranscripts()["sess-flow"]?.messages[1]?.steps?.[0]).toMatchObject({
        firstTokenMs: 120,
        liveUsage: { inputTokens: 800, cacheReadTokens: 600 },
      });

      now = 10_500;
      const approvalReq: ChatStreamEnvelope = {
        sessionId: "sess-flow", runId: "run-flow", seq: 2, type: "approval_requested",
        stepIndex: 0, toolUseId: "tu-flow-1", toolName: "exec", arguments: { command: "pwd" }, reason: "需要确认执行命令", rememberOptions: [],
      };
      emit(approvalReq);
      expect(approvalsActions.recordApprovalRequested).toHaveBeenCalledTimes(1);
      expect(approvalsActions.recordApprovalRequested).toHaveBeenCalledWith(approvalReq);
      expect(getTranscripts()["sess-flow"]?.messages[1]?.steps?.[0]?.pausedAtMs).toBe(10_500);

      now = 15_500;
      const approvalRes: ChatStreamEnvelope = {
        sessionId: "sess-flow", runId: "run-flow", seq: 3, type: "approval_resolved",
        stepIndex: 0, toolUseId: "tu-flow-1", approved: true, reason: "allowed_once",
      };
      emit(approvalRes);
      expect(approvalsActions.recordApprovalResolved).toHaveBeenCalledTimes(1);
      expect(approvalsActions.recordApprovalResolved).toHaveBeenCalledWith(approvalRes);
      expect(getTranscripts()["sess-flow"]?.messages[1]?.steps?.[0]?.pausedAtMs).toBeUndefined();
      expect(getTranscripts()["sess-flow"]?.messages[1]?.steps?.[0]?.excludedWaitMs).toBe(5_000);

      emit({
        sessionId: "sess-flow", runId: "run-flow", seq: 4, type: "run_finished",
        outcome: "completed", usage: { inputTokens: 800, outputTokens: 20 }, finishedAtMs: 16_000,
      });
      expect(approvalsActions.abortRunApprovals).toHaveBeenCalledWith("sess-flow", "run-flow");

      const reqOrder = approvalsActions.recordApprovalRequested.mock.invocationCallOrder[0] ?? -1;
      const resOrder = approvalsActions.recordApprovalResolved.mock.invocationCallOrder[0] ?? -1;
      const abortOrder = approvalsActions.abortRunApprovals.mock.invocationCallOrder[0] ?? -1;
      expect(reqOrder).toBeGreaterThan(0);
      expect(reqOrder).toBeLessThan(resOrder);
      expect(resOrder).toBeLessThan(abortOrder);
    } finally {
      dateNowSpy.mockRestore();
    }
  });

  it("send_message 同步拒收时在新会话与已有会话中均完整保留草稿正文、待发图片顺序且允许原样重试", async () => {
    const mkInline = (id: string, b64: string) => ({
      id, source: "inline" as const, mediaType: "image/png", base64Data: b64, byteSize: 256, previewUrl: `data:image/png;base64,${b64}`,
    });
    const mkBlobRef = (id: string, hexChar: string) => ({
      id, source: "blob_ref" as const, sha256: hexChar.repeat(64), mediaType: "image/png", width: 1080, height: 10000, byteSize: 2_000_000,
    });
    const att1 = mkBlobRef("att-1", "1");
    const att2 = mkInline("att-2", "Ag==");
    const att3 = mkBlobRef("att-3", "3");
    const rejectErr = { code: "INVALID_INPUT", message: "请求图片张数超过上限", retryable: false };
    const coord = createChatCoordinator();
    const { result } = renderHook(() => {
      const chat = useChatSessions({
        isDesktop: true,
        coord,
        pruneStaleApprovals: vi.fn(),
        clearSessionApprovals: vi.fn(),
      });
      const runner = useChatStreamRunner(
        createRunnerProps({
          coord,
          activeSessionId: chat.activeSessionId,
          newSessionViewId: chat.newSessionViewId,
          readDraft: chat.readDraft,
          countUserMessages: chat.countUserMessages,
          sessionSink: chat.streamSink,
        }),
      );
      return { chat, runner };
    });
    await act(async () => {
      await Promise.resolve();
    });

    // 1) 新建会话同步拒收：草稿正文与 3 张图片顺序原封保留，不产生空会话
    const newDraft = { commandId: null, text: "请按顺序对比三张截图", attachments: [att1, att2, att3] };
    act(() => result.current.chat.handleDraftChange(newDraft));
    sendMessageMock.mockRejectedValueOnce(rejectErr);
    await act(async () => {
      result.current.runner.handleSend();
      await Promise.resolve();
    });
    expect(result.current.chat.currentDraft).toEqual(newDraft);
    expect(result.current.chat.currentChatError).toEqual(rejectErr);
    expect(result.current.chat.sessions).toHaveLength(0);

    // 删除后重发（保持原有顺序）通过并在 ack 后清空草稿
    sendMessageMock.mockImplementationOnce(async (_input: SendMessageInput, options: SendMessageStreamOptions) => {
      const ack: StartRunAck = { sessionId: "sess-new-ok", runId: "run-ok", approvalMode: "auto_edit" };
      options.onAck?.(ack);
      return ack;
    });
    await act(async () => {
      result.current.runner.handleSend();
      await Promise.resolve();
    });
    expect(sendMessageMock.mock.calls[1]?.[0]).toMatchObject({
      content: "请按顺序对比三张截图",
      attachments: [
        { kind: "blob_ref", sha256: "1".repeat(64) },
        { kind: "inline", mediaType: "image/png", base64Data: "Ag==" },
        { kind: "blob_ref", sha256: "3".repeat(64) },
      ],
    });
    expect(result.current.chat.currentDraft.text).toBe("");
    expect(result.current.chat.currentDraft.attachments ?? []).toHaveLength(0);

    // 2) 已有会话同步拒收：草稿正文与图片顺序完整保留且历史消息不增
    const existingSession: SessionSummaryDto = {
      id: "sess-exist",
      title: "已有会话",
      approvalMode: "auto_edit",
      createdAtMs: 1,
      updatedAtMs: 1,
      isActive: false,
    };
    getSessionDetailMock.mockResolvedValueOnce({
      session: existingSession,
      messages: [{ id: "m0", role: "user", content: "历史消息", createdAtMs: 1 }],
      compactions: [],
      isActive: false,
      resumable: false,
    });
    await act(async () => {
      result.current.chat.selectSession("sess-exist");
      await Promise.resolve();
    });
    const existDraft = { commandId: null, text: "已有会话续问草稿", attachments: [att3, att1] };
    act(() => result.current.chat.handleDraftChange(existDraft));
    sendMessageMock.mockRejectedValueOnce(rejectErr);
    await act(async () => {
      result.current.runner.handleSend();
      await Promise.resolve();
    });
    expect(result.current.chat.currentDraft).toEqual(existDraft);
    expect((result.current.chat.currentDraft.attachments ?? []).map((a) => a.id)).toEqual([
      "att-3",
      "att-1",
    ]);
    expect(result.current.chat.currentMessages).toHaveLength(1);
    expect(result.current.chat.currentChatError).toEqual(rejectErr);
  });

  it("新会话首轮发送区分默认省略与显式切回通用(presetId:null)，并持久化 ack.presetId", async () => {
    const coord = createChatCoordinator();
    const resetPendingPreset = vi.fn();
    let pendingPreset: string | null = "code-assistant";
    let explicitPreset = false;
    let presetSaving = true;
    const { result } = renderHook(() => {
      const chat = useChatSessions({ isDesktop: true, coord, pruneStaleApprovals: vi.fn(), clearSessionApprovals: vi.fn() });
      const runner = useChatStreamRunner(
        createRunnerProps({
          coord,
          activeSessionId: chat.activeSessionId,
          newSessionViewId: chat.newSessionViewId,
          readDraft: chat.readDraft,
          countUserMessages: chat.countUserMessages,
          sessionSink: chat.streamSink,
          isPresetSaving: () => presetSaving,
          hasExplicitNewPreset: () => explicitPreset,
          getPendingNewPresetId: () => pendingPreset,
          resetPendingPreset,
        }),
      );
      return { chat, runner };
    });
    act(() => result.current.chat.handleDraftChange({ commandId: null, text: "带预设首发", attachments: [] }));
    await act(async () => { result.current.runner.handleSend(); await Promise.resolve(); });
    expect(sendMessageMock).not.toHaveBeenCalled();

    presetSaving = false;
    sendMessageMock.mockImplementationOnce(async (_input: SendMessageInput, options: SendMessageStreamOptions) => {
      const ack: StartRunAck = { sessionId: "sess-preset-1", runId: "run-preset-1", approvalMode: "auto_edit", presetId: "code-assistant" };
      options.onAck?.(ack);
      return ack;
    });
    await act(async () => { result.current.runner.handleSend(); await Promise.resolve(); });
    expect(sendMessageMock.mock.calls[0]?.[0]).toMatchObject({ sessionId: null, content: "带预设首发", presetId: "code-assistant" });
    expect(resetPendingPreset).toHaveBeenCalledTimes(1);
    expect(result.current.chat.sessions.find((s) => s.id === "sess-preset-1")?.presetId).toBe("code-assistant");

    pendingPreset = null;
    act(() => result.current.chat.startNewSession());
    act(() => result.current.chat.handleDraftChange({ commandId: null, text: "未改动通用发送", attachments: [] }));
    sendMessageMock.mockImplementationOnce(async (_input: SendMessageInput, options: SendMessageStreamOptions) => {
      const ack: StartRunAck = { sessionId: "sess-gen-2", runId: "run-gen-2", approvalMode: "auto_edit" };
      options.onAck?.(ack);
      return ack;
    });
    await act(async () => { result.current.runner.handleSend(); await Promise.resolve(); });
    expect("presetId" in (sendMessageMock.mock.calls[1]?.[0] ?? {})).toBe(false);

    explicitPreset = true;
    act(() => result.current.chat.startNewSession());
    act(() => result.current.chat.handleDraftChange({ commandId: null, text: "显式切回通用发送", attachments: [] }));
    sendMessageMock.mockImplementationOnce(async (_input: SendMessageInput, options: SendMessageStreamOptions) => {
      const ack: StartRunAck = { sessionId: "sess-gen-3", runId: "run-gen-3", approvalMode: "auto_edit" };
      options.onAck?.(ack);
      return ack;
    });
    await act(async () => { result.current.runner.handleSend(); await Promise.resolve(); });
    expect(sendMessageMock.mock.calls[2]?.[0]).toMatchObject({ sessionId: null, content: "显式切回通用发送", presetId: null });
  });

  it("透传展开后模板正文与 explicitSkills：失败完整保留胶囊与参数，成功后清空", async () => {
    const coord = createChatCoordinator();
    const { result } = renderHook(() => {
      const chat = useChatSessions({ isDesktop: true, coord, pruneStaleApprovals: vi.fn(), clearSessionApprovals: vi.fn() });
      const runner = useChatStreamRunner(
        createRunnerProps({ coord, activeSessionId: chat.activeSessionId, newSessionViewId: chat.newSessionViewId, readDraft: chat.readDraft, countUserMessages: chat.countUserMessages, sessionSink: chat.streamSink }),
      );
      return { chat, runner };
    });

    const tplDraft = {
      commandId: null,
      text: "保留 {{date}} 文本",
      template: { id: "tr", title: "翻译", description: "", args: [{ name: "lang", required: true }], body: "语言={{lang}}\n{{input}}" },
      templateArgs: { lang: "日语" },
    };
    act(() => result.current.chat.handleDraftChange(tplDraft));
    sendMessageMock.mockImplementationOnce(async (_input: SendMessageInput, options: SendMessageStreamOptions) => {
      const ack: StartRunAck = { sessionId: "sess-tpl", runId: "run-tpl", approvalMode: "auto_edit" };
      options.onAck?.(ack);
      return ack;
    });
    await act(async () => { result.current.runner.handleSend(); await Promise.resolve(); });
    expect(sendMessageMock.mock.calls[0]?.[0]).toMatchObject({ content: "语言=日语\n保留 {{date}} 文本" });
    expect(result.current.chat.currentDraft).toEqual({ commandId: null, text: "" });

    act(() => result.current.chat.startNewSession());
    const skillDraft = { commandId: null, text: "检查预发脚本", explicitSkills: ["manual-deploy"] };
    act(() => result.current.chat.handleDraftChange(skillDraft));
    sendMessageMock.mockRejectedValueOnce({ code: "PROVIDER_ERROR", message: "请求超时", retryable: true });
    await act(async () => { result.current.runner.handleSend(); await Promise.resolve(); });
    expect(sendMessageMock.mock.calls[1]?.[0]).toMatchObject({ content: "检查预发脚本", explicitSkills: ["manual-deploy"] });
    expect(result.current.chat.currentDraft).toEqual(skillDraft);

    sendMessageMock.mockImplementationOnce(async (_input: SendMessageInput, options: SendMessageStreamOptions) => {
      const ack: StartRunAck = { sessionId: "sess-tpl", runId: "run-skill-ok", approvalMode: "auto_edit" };
      options.onAck?.(ack);
      return ack;
    });
    await act(async () => { result.current.runner.handleSend(); await Promise.resolve(); });
    expect(result.current.chat.currentDraft).toEqual({ commandId: null, text: "" });
  });
});
