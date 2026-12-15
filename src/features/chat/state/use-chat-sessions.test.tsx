import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { SessionDetailDto, SessionSummaryDto } from "@/types/ipc-chat";

import { createFrameBatcher } from "../timeline/frame-batcher";
import { EMPTY_COMPOSER_DRAFT } from "../composer/slash-commands";
import { createChatCoordinator } from "./chat-coordinator";
import { useChatSessions } from "./use-chat-sessions";

const listSessionsMock = vi.fn<() => Promise<SessionSummaryDto[]>>();
const getSessionDetailMock = vi.fn<(input: { sessionId: string }) => Promise<SessionDetailDto>>();
const renameSessionMock = vi.fn<(input: { sessionId: string; title: string }) => Promise<SessionSummaryDto>>();
const deleteSessionMock = vi.fn<(input: { sessionId: string }) => Promise<{ deleted: boolean }>>();

vi.mock("@/services/chat", () => ({
  listSessions: () => listSessionsMock(),
  getSessionDetail: (input: { sessionId: string }) => getSessionDetailMock(input),
  renameSession: (input: { sessionId: string; title: string }) => renameSessionMock(input),
  deleteSession: (input: { sessionId: string }) => deleteSessionMock(input),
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

function makeSummary(overrides: Partial<SessionSummaryDto> & { id: string }): SessionSummaryDto {
  return {
    title: "测试会话",
    approvalMode: "auto_edit",
    createdAtMs: 1000,
    updatedAtMs: 1000,
    isActive: false,
    ...overrides,
  };
}

function makeDetail(session: SessionSummaryDto): SessionDetailDto {
  return {
    session,
    messages: [{ id: `${session.id}:m1`, role: "user", content: "历史问题", createdAtMs: 1000 }],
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
  listSessionsMock.mockReset();
  getSessionDetailMock.mockReset();
  renameSessionMock.mockReset();
  deleteSessionMock.mockReset();
});

describe("useChatSessions 元数据持久化与在途查询并发同步", () => {
  it("切回已缓存会话途中修改权限模式后，早先发出的 listSessions 与 getSessionDetail 慢回不得回滚且不卡死 loading", async () => {
    const coord = createChatCoordinator();
    const s1Initial = makeSummary({ id: "s1", workspaceRoot: "/repo/a", approvalMode: "auto_edit" });
    const s2Initial = makeSummary({ id: "s2", approvalMode: "auto_edit" });

    listSessionsMock.mockResolvedValueOnce([s1Initial, s2Initial]);
    getSessionDetailMock.mockResolvedValueOnce(makeDetail(s1Initial));

    const { result } = renderHook(() =>
      useChatSessions({
        isDesktop: true,
        coord,
        pruneStaleApprovals: vi.fn(),
        clearSessionApprovals: vi.fn(),
      }),
    );

    // 完成冷启动并加载 s1 历史消息。
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(result.current.activeSessionId).toBe("s1");
    expect(result.current.currentMessages).toHaveLength(1);

    // 切到 s2，再立即切回已缓存的 s1；同时在途触发 refreshSessionsList。
    getSessionDetailMock.mockResolvedValueOnce(makeDetail(s2Initial));
    act(() => {
      result.current.selectSession("s2");
    });
    await act(async () => {
      await Promise.resolve();
    });

    const staleList = deferred<SessionSummaryDto[]>();
    const staleDetail = deferred<SessionDetailDto>();
    listSessionsMock.mockReturnValueOnce(staleList.promise);
    getSessionDetailMock.mockReturnValueOnce(staleDetail.promise);

    act(() => {
      result.current.refreshSessionsList();
      result.current.selectSession("s1");
    });
    // s1 已有缓存消息，控件可交互，用户立即将权限模式改为 read_only。
    expect(result.current.isCurrentSessionLoading).toBe(false);

    act(() => {
      result.current.applyApprovalModePersisted({
        ...s1Initial,
        approvalMode: "read_only",
        updatedAtMs: 2000,
      });
    });
    expect(result.current.sessions.find((s) => s.id === "s1")).toMatchObject({
      approvalMode: "read_only",
      workspaceRoot: "/repo/a",
    });

    // 先前发出的旧 listSessions 与旧 getSessionDetail 迟到返回，均必须被丢弃且不得覆盖新模式。
    await act(async () => {
      staleList.resolve([s1Initial, s2Initial]);
      staleDetail.resolve(makeDetail(s1Initial));
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(result.current.sessions.find((s) => s.id === "s1")?.approvalMode).toBe("read_only");
    expect(result.current.sessions.find((s) => s.id === "s1")?.workspaceRoot).toBe("/repo/a");
    expect(result.current.isCurrentSessionLoading).toBe(false);
  });

  it("重命名成功/失败、运行与压缩期禁止删除、删除活动会话回退空白页并清理状态", async () => {
    const coord = createChatCoordinator();
    const s1 = makeSummary({ id: "s1", title: "原标题" });
    const s2 = makeSummary({ id: "s2", title: "次会话" });
    listSessionsMock.mockResolvedValueOnce([s1, s2]);
    getSessionDetailMock.mockResolvedValueOnce(makeDetail(s1));

    const clearSessionApprovals = vi.fn();
    const { result } = renderHook(() =>
      useChatSessions({
        isDesktop: true,
        coord,
        pruneStaleApprovals: vi.fn(),
        clearSessionApprovals,
      }),
    );
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(result.current.activeSessionId).toBe("s1");

    // 1. 重命名失败写 sidebarError 不改旧标题；成功后更新列表并清 error
    renameSessionMock.mockRejectedValueOnce({ code: "INVALID_INPUT", message: "标题过长", retryable: false });
    await act(async () => {
      expect(await result.current.renameSessionById("s1", "超长")).toBe(false);
    });
    expect(result.current.sidebarError?.message).toBe("标题过长");
    expect(result.current.sessions.find((s) => s.id === "s1")?.title).toBe("原标题");

    renameSessionMock.mockResolvedValueOnce({ ...s1, title: "新标题", updatedAtMs: 2000 });
    await act(async () => {
      expect(await result.current.renameSessionById("s1", "新标题")).toBe(true);
    });
    expect(result.current.sidebarError).toBeNull();
    expect(result.current.sessions.find((s) => s.id === "s1")?.title).toBe("新标题");

    // 2. 运行中与压缩中均阻断删除（RUN_ALREADY_ACTIVE）且不调用 deleteSession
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
      expect(await result.current.deleteSessionById("s1")).toEqual({ deleted: false, clearedActive: false });
    });
    expect(result.current.sidebarError?.code).toBe("RUN_ALREADY_ACTIVE");
    expect(deleteSessionMock).not.toHaveBeenCalled();
    const activeRun = coord.getActiveRun("s1");
    if (!activeRun) throw new Error("expected activeRun");
    coord.completeRun("s1", activeRun, null);

    expect(coord.tryBeginCompaction("s1")).toBe(true);
    await act(async () => {
      expect(await result.current.deleteSessionById("s1")).toEqual({ deleted: false, clearedActive: false });
    });
    expect(result.current.sidebarError?.message).toContain("压缩");
    coord.finishCompaction("s1", false);

    // 3. 删除当前活动会话：清掉列表、审批缓存、草稿并回退空白新会话视图
    act(() => {
      result.current.handleDraftChange({ ...EMPTY_COMPOSER_DRAFT, text: "未发草稿" });
    });
    deleteSessionMock.mockResolvedValueOnce({ deleted: true });
    const prevViewId = result.current.newSessionViewId;
    await act(async () => {
      expect(await result.current.deleteSessionById("s1")).toEqual({ deleted: true, clearedActive: true });
    });
    expect(clearSessionApprovals).toHaveBeenCalledWith("s1");
    expect(result.current.activeSessionId).toBeNull();
    expect(result.current.newSessionViewId).toBeGreaterThan(prevViewId);
    expect(result.current.sessions.map((s) => s.id)).toEqual(["s2"]);
    expect(result.current.readDraft("s1").text).toBe("");
  });

  it("冷启动 listSessions 或 getSessionDetail 拒绝时解除 loading 并记录 sidebarError", async () => {
    const failedListCoord = createChatCoordinator();
    listSessionsMock.mockRejectedValueOnce({ code: "INTERNAL_ERROR", message: "索引损坏", retryable: false });
    const failedList = renderHook(() =>
      useChatSessions({
        isDesktop: true,
        coord: failedListCoord,
        pruneStaleApprovals: vi.fn(),
        clearSessionApprovals: vi.fn(),
      }),
    );
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(failedList.result.current.sessionsLoading).toBe(false);
    expect(failedList.result.current.sidebarError?.message).toBe("索引损坏");

    const s1 = makeSummary({ id: "s1" });
    const failedDetailCoord = createChatCoordinator();
    listSessionsMock.mockResolvedValueOnce([s1]);
    getSessionDetailMock.mockRejectedValueOnce({ code: "NOT_FOUND", message: "详情丢失", retryable: false });
    const failedDetail = renderHook(() =>
      useChatSessions({
        isDesktop: true,
        coord: failedDetailCoord,
        pruneStaleApprovals: vi.fn(),
        clearSessionApprovals: vi.fn(),
      }),
    );
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(failedDetail.result.current.isCurrentSessionLoading).toBe(false);
    expect(failedDetail.result.current.sidebarError?.message).toBe("详情丢失");
  });
});
