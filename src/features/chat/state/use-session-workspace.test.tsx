import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { SessionSummaryDto } from "@/types/ipc-chat";
import type { SecurityPolicyDto } from "@/types/ipc-policy";

import { createChatCoordinator } from "./chat-coordinator";
import { useSessionWorkspace } from "./use-session-workspace";

const pickWorkspaceMock = vi.fn<() => Promise<string | null>>();
const setWorkspaceMock = vi.fn<
  (input: { sessionId: string; workspaceRoot: string | null }) => Promise<SessionSummaryDto>
>();

vi.mock("@/services/chat", () => ({
  pickWorkspaceDirectory: () => pickWorkspaceMock(),
  setSessionWorkspace: (input: { sessionId: string; workspaceRoot: string | null }) =>
    setWorkspaceMock(input),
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

function makeSummary(id: string, workspaceRoot?: string): SessionSummaryDto {
  return {
    id,
    title: "工作区测试",
    approvalMode: "auto_edit",
    ...(workspaceRoot !== undefined ? { workspaceRoot } : {}),
    createdAtMs: 1000,
    updatedAtMs: 1000,
    isActive: false,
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
  pickWorkspaceMock.mockReset();
  setWorkspaceMock.mockReset();
});

describe("useSessionWorkspace 工作区绑定、防重入与错误双路恢复", () => {
  it("空白会话预绑定工作区并清除错误，已有会话并发锁定且持久化失败同步回写双方错误", async () => {
    const coord = createChatCoordinator();
    const onPersisted = vi.fn();
    const onPersistError = vi.fn();
    const onClearNewErr = vi.fn();

    const { result, rerender } = renderHook(
      ({ activeSessionId }: { activeSessionId: string | null }) =>
        useSessionWorkspace({
          isDesktop: true,
          sessions: activeSessionId ? [makeSummary(activeSessionId)] : [],
          activeSessionId,
          coord,
          onWorkspacePersisted: onPersisted,
          onWorkspacePersistError: onPersistError,
          onClearNewSessionWorkspaceError: onClearNewErr,
        }),
      { initialProps: { activeSessionId: null as string | null } },
    );

    // 1. 空白会话本地预绑工作区并清除新建错误
    await act(async () => {
      expect(await result.current.handleSelectWorkspace(" /repo/app ")).toBe(true);
    });
    expect(result.current.currentWorkspaceRoot).toBe("/repo/app");
    expect(result.current.getPendingNewWorkspace()).toBe("/repo/app");
    expect(result.current.recentWorkspaces[0]).toBe("/repo/app");
    expect(onClearNewErr).toHaveBeenCalledTimes(1);

    act(() => {
      result.current.resetPendingWorkspace();
    });
    expect(result.current.currentWorkspaceRoot).toBeNull();

    // 2. 已有会话持久化：workspaceSavingRef 拦并发重入，失败同步更新 workspaceError 与转录错误
    coord.beginSelectSession("s1");
    rerender({ activeSessionId: "s1" });

    const inflight = deferred<SessionSummaryDto>();
    setWorkspaceMock.mockReturnValueOnce(inflight.promise);

    let pending!: Promise<boolean>;
    act(() => {
      pending = result.current.handleSelectWorkspace("/repo/next");
    });
    expect(result.current.workspaceSaving).toBe(true);
    await expect(result.current.handleSelectWorkspace("/repo/other")).resolves.toBe(false);
    expect(setWorkspaceMock).toHaveBeenCalledTimes(1);

    const invalidWsErr = { code: "INVALID_WORKSPACE", message: "目录不存在", retryable: false };
    await act(async () => {
      inflight.reject(invalidWsErr);
      expect(await pending).toBe(false);
    });
    expect(result.current.workspaceSaving).toBe(false);
    expect(result.current.workspaceError).toMatchObject(invalidWsErr);
    expect(onPersistError).toHaveBeenCalledWith("s1", expect.objectContaining(invalidWsErr));

    // 重选有效目录后成功持久化并清除 workspaceError
    const updated = makeSummary("s1", "/repo/valid");
    setWorkspaceMock.mockResolvedValueOnce(updated);
    await act(async () => {
      expect(await result.current.handleSelectWorkspace("/repo/valid")).toBe(true);
    });
    expect(result.current.workspaceError).toBeNull();
    expect(onPersisted).toHaveBeenCalledWith(updated);
  });

  it("handlePickWorkspace 响应用户取消与系统目录选择器异常", async () => {
    const coord = createChatCoordinator();
    coord.beginSelectSession("s1");
    const { result } = renderHook(() =>
      useSessionWorkspace({
        isDesktop: true,
        sessions: [makeSummary("s1")],
        activeSessionId: "s1",
        coord,
        onWorkspacePersisted: vi.fn(),
        onWorkspacePersistError: vi.fn(),
        onClearNewSessionWorkspaceError: vi.fn(),
      }),
    );

    pickWorkspaceMock.mockResolvedValueOnce(null);
    await act(async () => {
      expect(await result.current.handlePickWorkspace()).toBe(false);
    });
    expect(setWorkspaceMock).not.toHaveBeenCalled();

    pickWorkspaceMock.mockRejectedValueOnce(new Error("dialog failed"));
    await act(async () => {
      expect(await result.current.handlePickWorkspace()).toBe(false);
    });
    expect(result.current.workspaceError).toMatchObject({ code: "INTERNAL_ERROR", message: "dialog failed" });
  });

  it("内容信任判定守卫：securityPolicy 为 null 时不弹窗，已决等价路径不重弹，未决目录仅绑定时触发且可关闭", async () => {
    const coord = createChatCoordinator();
    const makePolicy = (workspaceTrust: SecurityPolicyDto["workspaceTrust"]): SecurityPolicyDto => ({
      defaultMode: "auto_edit",
      protectedPaths: ["**/.env"],
      defaultProtectedPaths: ["**/.env"],
      workspaceTrust,
    });

    let persistedSessions: SessionSummaryDto[] = [makeSummary("s1")];
    const { result, rerender } = renderHook(
      ({
        activeSessionId,
        securityPolicy,
        sessions,
      }: {
        activeSessionId: string | null;
        securityPolicy: SecurityPolicyDto | null;
        sessions: readonly SessionSummaryDto[];
      }) =>
        useSessionWorkspace({
          isDesktop: true,
          sessions,
          activeSessionId,
          coord,
          securityPolicy,
          onWorkspacePersisted: (updated) => {
            persistedSessions = persistedSessions.map((item) =>
              item.id === updated.id ? updated : item,
            );
          },
          onWorkspacePersistError: vi.fn(),
          onClearNewSessionWorkspaceError: vi.fn(),
        }),
      {
        initialProps: {
          activeSessionId: null as string | null,
          securityPolicy: null as SecurityPolicyDto | null,
          sessions: persistedSessions as readonly SessionSummaryDto[],
        },
      },
    );

    // 1. securityPolicy === null 加载态时绑定外部目录绝不弹出弹窗。
    pickWorkspaceMock.mockResolvedValueOnce("C:\\Users\\Demo\\Undecided");
    await act(async () => {
      expect(await result.current.handlePickWorkspace()).toBe(true);
    });
    expect(result.current.activeTrustPromptRoot).toBeNull();

    // 即使随后 securityPolicy 加载完成，也不得被动突弹。
    const emptyPolicy = makePolicy({});
    rerender({ activeSessionId: null, securityPolicy: emptyPolicy, sessions: persistedSessions });
    expect(result.current.activeTrustPromptRoot).toBeNull();

    // 2. securityPolicy !== null 且目录未决时触发一次弹窗，dismissTrustPrompt 可保留未决关闭。
    await act(async () => {
      expect(await result.current.handleSelectWorkspace("C:\\Users\\Demo\\ProjectA")).toBe(true);
    });
    expect(result.current.activeTrustPromptRoot).toBe("C:\\Users\\Demo\\ProjectA");

    act(() => {
      result.current.dismissTrustPrompt();
    });
    expect(result.current.activeTrustPromptRoot).toBeNull();

    // 3. 当 policy 已记录（含 Windows 盘符大小写/斜杠等价形式与 untrusted），绑定或切换均不再弹窗。
    const decidedPolicy = makePolicy({
      "C:\\Users\\Demo\\ProjectA": {
        commandPrefixes: [],
        extraDirs: [],
        allowedTools: [],
        contentTrust: "trusted",
      },
      "/repo/untrusted": {
        commandPrefixes: [],
        extraDirs: [],
        allowedTools: [],
        contentTrust: "untrusted",
      },
    });
    rerender({ activeSessionId: "s1", securityPolicy: decidedPolicy, sessions: persistedSessions });
    coord.beginSelectSession("s1");

    setWorkspaceMock.mockResolvedValueOnce(makeSummary("s1", "c:/users/demo/projecta/"));
    await act(async () => {
      expect(await result.current.handleSelectWorkspace("c:/users/demo/projecta/")).toBe(true);
    });
    rerender({ activeSessionId: "s1", securityPolicy: decidedPolicy, sessions: persistedSessions });
    expect(result.current.activeTrustPromptRoot).toBeNull();

    setWorkspaceMock.mockResolvedValueOnce(makeSummary("s1", "/repo/untrusted"));
    await act(async () => {
      expect(await result.current.handleSelectWorkspace("/repo/untrusted")).toBe(true);
    });
    rerender({ activeSessionId: "s1", securityPolicy: decidedPolicy, sessions: persistedSessions });
    expect(result.current.activeTrustPromptRoot).toBeNull();

    // 4. 绑定未决目录时弹出，解除绑定工作区后弹窗态清空。
    setWorkspaceMock.mockResolvedValueOnce(makeSummary("s1", "/repo/new-undecided"));
    await act(async () => {
      expect(await result.current.handleSelectWorkspace("/repo/new-undecided")).toBe(true);
    });
    rerender({ activeSessionId: "s1", securityPolicy: decidedPolicy, sessions: persistedSessions });
    expect(result.current.activeTrustPromptRoot).toBe("/repo/new-undecided");

    setWorkspaceMock.mockResolvedValueOnce(makeSummary("s1"));
    await act(async () => {
      expect(await result.current.handleClearWorkspace()).toBe(true);
    });
    rerender({ activeSessionId: "s1", securityPolicy: decidedPolicy, sessions: persistedSessions });
    expect(result.current.activeTrustPromptRoot).toBeNull();
  });
});
