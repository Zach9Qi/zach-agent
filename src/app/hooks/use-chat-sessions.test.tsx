import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { SessionDetailDto, SessionSummaryDto } from "@/types/ipc-chat";

import { useChatSessions } from "./use-chat-sessions";
import { createWorkbenchCoordinator } from "./workbench-coordinator";

const listSessionsMock = vi.fn<() => Promise<SessionSummaryDto[]>>();
const getSessionDetailMock = vi.fn<(input: { sessionId: string }) => Promise<SessionDetailDto>>();

vi.mock("@/services/chat", () => ({
  listSessions: () => listSessionsMock(),
  getSessionDetail: (input: { sessionId: string }) => getSessionDetailMock(input),
  renameSession: vi.fn(),
  deleteSession: vi.fn(),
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
});

describe("useChatSessions 元数据持久化与在途查询并发同步", () => {
  it("切回已缓存会话途中修改权限模式后，早先发出的 listSessions 与 getSessionDetail 慢回不得回滚且不卡死 loading", async () => {
    const coord = createWorkbenchCoordinator();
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
});
