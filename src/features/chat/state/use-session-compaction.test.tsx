import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type {
  CancelRunAck,
  CompactSessionResultDto,
  SessionDetailDto,
  SessionSummaryDto,
} from "@/types/ipc-chat";

import { createFrameBatcher } from "../timeline/frame-batcher";
import { EMPTY_COMPOSER_DRAFT } from "../composer/slash-commands";
import { createChatCoordinator } from "./chat-coordinator";
import { useSessionCompaction } from "./use-session-compaction";

const compactSessionMock = vi.fn<
  (input: { sessionId: string; focus?: string | null }) => Promise<CompactSessionResultDto>
>();
const cancelRunMock = vi.fn<(input: { sessionId: string }) => Promise<CancelRunAck>>();

vi.mock("@/services/chat", () => ({
  compactSession: (input: { sessionId: string; focus?: string | null }) => compactSessionMock(input),
  cancelRun: (input: { sessionId: string }) => cancelRunMock(input),
  normalizeIpcError: (error: unknown) => {
    if (error && typeof error === "object" && "code" in error && "message" in error) {
      return error;
    }
    return {
      code: "INTERNAL_ERROR",
      message: error instanceof Error ? error.message : String(error),
      retryable: false,
    };
  },
}));

function makeDetail(id = "s1"): SessionDetailDto {
  const session: SessionSummaryDto = {
    id,
    title: "测试会话",
    approvalMode: "auto_edit",
    createdAtMs: 1000,
    updatedAtMs: 1000,
    isActive: false,
  };
  return {
    session,
    messages: [{ id: `${id}:m1`, role: "user", content: "hi", createdAtMs: 1000 }],
    isActive: false,
    resumable: false,
    compactions: [],
  };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

afterEach(() => {
  compactSessionMock.mockReset();
  cancelRunMock.mockReset();
});

describe("useSessionCompaction 手动压缩状态机、互斥锁与取消链路", () => {
  it("处理 compacted / skipped / cancelled / IPC 失败释放锁与草稿快照校验", async () => {
    const coord = createChatCoordinator();
    coord.beginSelectSession("s1");

    const setNotice = vi.fn();
    const clearDraftIfMatches = vi.fn();
    const applyDetail = vi.fn();
    const refreshList = vi.fn();
    const pinBottom = vi.fn();

    const { result } = renderHook(() =>
      useSessionCompaction({
        isDesktop: true,
        view: "chat",
        activeSessionId: "s1",
        coord,
        hasSessionMessages: () => true,
        isWorkspaceSaving: () => false,
        rewindBusy: false,
        pinChatToBottom: pinBottom,
        setSessionCompactionNotice: setNotice,
        clearSessionDraftIfMatches: clearDraftIfMatches,
        applyCompactionDetail: applyDetail,
        refreshSessionsList: refreshList,
      }),
    );

    const submittedDraft = { ...EMPTY_COMPOSER_DRAFT, text: "/compact auth" };
    const first = deferred<CompactSessionResultDto>();
    compactSessionMock.mockReturnValueOnce(first.promise);

    let pending!: Promise<boolean>;
    act(() => {
      pending = result.current.compactActiveSession("auth", { submittedDraft });
    });
    expect(result.current.currentIsCompacting).toBe(true);
    expect(coord.isSessionCompacting("s1")).toBe(true);

    // 压缩进行中并发调用必须被互斥拦截
    await expect(result.current.compactActiveSession("dup")).resolves.toBe(false);
    expect(compactSessionMock).toHaveBeenCalledTimes(1);

    const compactedDetail = makeDetail("s1");
    await act(async () => {
      first.resolve({ status: "compacted", detail: compactedDetail });
      expect(await pending).toBe(true);
    });
    expect(coord.isSessionCompacting("s1")).toBe(false);
    expect(applyDetail).toHaveBeenCalledWith(compactedDetail, null);
    expect(clearDraftIfMatches).toHaveBeenCalledWith("s1", submittedDraft);
    expect(refreshList).toHaveBeenCalledTimes(1);

    // skipped 与 cancelled 均写入对应提示并释放锁
    compactSessionMock.mockResolvedValueOnce({ status: "skipped", detail: compactedDetail });
    await act(async () => {
      expect(await result.current.compactActiveSession("", { submittedDraft })).toBe(false);
    });
    expect(applyDetail).toHaveBeenLastCalledWith(
      compactedDetail,
      expect.objectContaining({ tone: "info", message: expect.stringContaining("无需压缩") }),
    );

    compactSessionMock.mockResolvedValueOnce({ status: "cancelled", detail: compactedDetail });
    await act(async () => {
      expect(await result.current.compactActiveSession()).toBe(false);
    });
    expect(applyDetail).toHaveBeenLastCalledWith(
      compactedDetail,
      expect.objectContaining({ tone: "info", message: expect.stringContaining("已取消") }),
    );

    // IPC 抛错须经 catch/finally 释放 coord 压缩锁并写入错误提示，允许后续重试成功
    compactSessionMock.mockRejectedValueOnce({ code: "INTERNAL_ERROR", message: "压缩超时", retryable: false });
    await act(async () => {
      expect(await result.current.compactActiveSession()).toBe(false);
    });
    expect(coord.isSessionCompacting("s1")).toBe(false);
    expect(setNotice).toHaveBeenLastCalledWith(
      "s1",
      expect.objectContaining({ tone: "error", message: "压缩超时" }),
    );

    compactSessionMock.mockResolvedValueOnce({ status: "compacted", detail: compactedDetail });
    await act(async () => {
      expect(await result.current.compactActiveSession()).toBe(true);
    });
  });

  it("在预览态/空消息/运行中/回退或保存工作中拒绝压缩，并在对话页按 Escape 触发取消", async () => {
    const coord = createChatCoordinator();
    coord.beginSelectSession("s1");
    const setNotice = vi.fn();

    // 1. 预览态或空消息拦截
    const previewHook = renderHook(() =>
      useSessionCompaction({
        isDesktop: false,
        view: "chat",
        activeSessionId: null,
        coord,
        hasSessionMessages: () => false,
        isWorkspaceSaving: () => false,
        rewindBusy: false,
        pinChatToBottom: vi.fn(),
        setSessionCompactionNotice: setNotice,
        clearSessionDraftIfMatches: vi.fn(),
        applyCompactionDetail: vi.fn(),
        refreshSessionsList: vi.fn(),
      }),
    );
    await act(async () => {
      expect(await previewHook.result.current.compactActiveSession()).toBe(false);
    });
    expect(previewHook.result.current.newSessionNotice?.message).toContain("浏览器预览");

    // 2. 运行中 / 回退中拦截 + Escape 取消运行中的压缩
    const { result, rerender } = renderHook(
      ({ busy, view }: { busy: boolean; view: "chat" | "settings" }) =>
        useSessionCompaction({
          isDesktop: true,
          view,
          activeSessionId: "s1",
          coord,
          hasSessionMessages: () => true,
          isWorkspaceSaving: () => false,
          rewindBusy: busy,
          pinChatToBottom: vi.fn(),
          setSessionCompactionNotice: setNotice,
          clearSessionDraftIfMatches: vi.fn(),
          applyCompactionDetail: vi.fn(),
          refreshSessionsList: vi.fn(),
        }),
      { initialProps: { busy: true, view: "chat" } },
    );

    await act(async () => {
      expect(await result.current.compactActiveSession()).toBe(false);
    });
    expect(compactSessionMock).not.toHaveBeenCalled();

    rerender({ busy: false, view: "chat" });
    coord.registerActiveRun("s1", {
      runId: "r1",
      lastEventSeq: 0,
      assistantMessageId: "a1",
      userMessage: { id: "u1", role: "user", content: "q" },
      expectedUserCount: 1,
      streamedText: "",
      steps: [],
      deltaBatcher: createFrameBatcher(() => undefined),
      controller: new AbortController(),
      cancelRequestedBeforeAck: false,
    });
    await act(async () => {
      expect(await result.current.compactActiveSession()).toBe(false);
    });
    expect(setNotice).toHaveBeenLastCalledWith(
      "s1",
      expect.objectContaining({ message: expect.stringContaining("仍在生成中") }),
    );
    const activeRun = coord.getActiveRun("s1");
    if (!activeRun) throw new Error("expected activeRun");
    coord.completeRun("s1", activeRun, null);

    const inflight = deferred<CompactSessionResultDto>();
    compactSessionMock.mockReturnValueOnce(inflight.promise);
    cancelRunMock.mockResolvedValue({ accepted: true });

    let pending!: Promise<boolean>;
    act(() => {
      pending = result.current.compactActiveSession();
    });

    // 非 chat 视图 Escape 不误触发取消
    rerender({ busy: false, view: "settings" });
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", cancelable: true }));
    });
    expect(cancelRunMock).not.toHaveBeenCalled();

    rerender({ busy: false, view: "chat" });
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", cancelable: true }));
    });
    expect(cancelRunMock).toHaveBeenCalledWith({ sessionId: "s1" });

    await act(async () => {
      inflight.resolve({ status: "cancelled", detail: makeDetail("s1") });
      await pending;
    });
  });
});
