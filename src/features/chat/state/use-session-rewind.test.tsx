import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { RewindPreviewDto, RewindSessionResultDto, SessionSummaryDto } from "@/types/ipc-chat";
import type { ChatMessage } from "@/types/ui-chat";

import { createChatCoordinator } from "./chat-coordinator";
import { useSessionRewind } from "./use-session-rewind";

const previewRewindMock = vi.fn<
  (input: { sessionId: string; messageId: string }) => Promise<RewindPreviewDto>
>();
const rewindSessionMock = vi.fn<
  (input: { sessionId: string; messageId: string }) => Promise<RewindSessionResultDto>
>();

vi.mock("@/services/chat", () => ({
  previewRewind: (input: { sessionId: string; messageId: string }) => previewRewindMock(input),
  rewindSession: (input: { sessionId: string; messageId: string }) => rewindSessionMock(input),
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

function makePreview(sessionId = "s1", messageId = "m1"): RewindPreviewDto {
  return {
    sessionId,
    messageId,
    targetContent: "回到这里",
    removedUserTurns: 1,
    subsequentUserTurns: 1,
    affectedFiles: [],
    hasTerminalExec: false,
  };
}

function makeRewindResult(sessionId = "s1"): RewindSessionResultDto {
  const session: SessionSummaryDto = {
    id: sessionId,
    title: "回退后会话",
    approvalMode: "auto_edit",
    createdAtMs: 1000,
    updatedAtMs: 2000,
    isActive: false,
  };
  return {
    detail: { session, messages: [], isActive: false, resumable: false, compactions: [] },
    restoredPrompt: "回到这里",
    restoredFileCount: 1,
    deletedFileCount: 0,
    skippedUnrestorableCount: 0,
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
  previewRewindMock.mockReset();
  rewindSessionMock.mockReset();
});

describe("useSessionRewind 预览序号防乱序与破坏性回退提交流", () => {
  const committedUserMsg: ChatMessage = {
    id: "server-msg-1",
    role: "user",
    content: "回到这里",
    createdAtMs: 1000,
  };

  it("requestRewind 经 previewSeqRef 丢弃作废的迟到成功/失败响应，并对有效失败写入 sessionError", async () => {
    const coord = createChatCoordinator();
    coord.beginSelectSession("s1");
    const setSessionError = vi.fn();

    const { result } = renderHook(() =>
      useSessionRewind({
        isDesktop: true,
        activeSessionId: "s1",
        coord,
        setSessionError,
        applyRewindResult: vi.fn(),
      }),
    );

    const stalePreview = deferred<RewindPreviewDto>();
    previewRewindMock.mockReturnValueOnce(stalePreview.promise);
    act(() => {
      result.current.requestRewind(committedUserMsg);
    });
    expect(result.current.rewindBusy).toBe(true);

    // 切离或关闭弹窗推进 previewSeqRef，早先在途结果或报错必须被静默丢弃
    act(() => {
      result.current.closeDialog();
    });
    expect(result.current.rewindBusy).toBe(false);

    await act(async () => {
      stalePreview.resolve(makePreview());
      await Promise.resolve();
    });
    expect(result.current.preview).toBeNull();
    expect(setSessionError).not.toHaveBeenCalled();

    // 预览请求失败写回 sessionError，下一次预览成功后清除
    previewRewindMock.mockRejectedValueOnce({ code: "INVALID_STATE", message: "快照片已损坏", retryable: false });
    act(() => {
      result.current.requestRewind(committedUserMsg);
    });
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(setSessionError).toHaveBeenCalledWith(
      "s1",
      expect.objectContaining({ code: "INVALID_STATE", message: "快照片已损坏" }),
    );

    previewRewindMock.mockResolvedValueOnce(makePreview());
    act(() => {
      result.current.requestRewind(committedUserMsg);
    });
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(setSessionError).toHaveBeenLastCalledWith("s1", null);
    expect(result.current.preview?.messageId).toBe("m1");
  });

  it("confirmRewind 防重入锁定、失败保留弹窗报 submitError、成功回调 applyRewindResult 并回收焦点信号", async () => {
    const coord = createChatCoordinator();
    coord.beginSelectSession("s1");
    const applyRewindResult = vi.fn();

    const { result } = renderHook(() =>
      useSessionRewind({
        isDesktop: true,
        activeSessionId: "s1",
        coord,
        setSessionError: vi.fn(),
        applyRewindResult,
      }),
    );

    previewRewindMock.mockResolvedValueOnce(makePreview());
    act(() => {
      result.current.requestRewind(committedUserMsg);
    });
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    const firstConfirm = deferred<RewindSessionResultDto>();
    rewindSessionMock.mockReturnValueOnce(firstConfirm.promise);
    act(() => {
      result.current.confirmRewind();
      // submittingRef 拦截重复提交
      result.current.confirmRewind();
    });
    expect(result.current.submitting).toBe(true);
    expect(rewindSessionMock).toHaveBeenCalledTimes(1);

    await act(async () => {
      firstConfirm.reject({ code: "IO_ERROR", message: "文件被占用", retryable: false });
      await Promise.resolve();
    });
    expect(result.current.submitting).toBe(false);
    expect(result.current.preview).not.toBeNull();
    expect(result.current.submitError).toMatchObject({ code: "IO_ERROR", message: "文件被占用" });

    const okResult = makeRewindResult("s1");
    rewindSessionMock.mockResolvedValueOnce(okResult);
    act(() => {
      result.current.confirmRewind();
    });
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(applyRewindResult).toHaveBeenCalledWith(okResult);
    expect(result.current.preview).toBeNull();
    expect(result.current.submitError).toBeNull();
    expect(result.current.focusComposerSignal).toBe(1);
  });
});
