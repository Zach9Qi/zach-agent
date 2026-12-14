import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { SessionSummaryDto } from "@/types/ipc-chat";

import { createChatCoordinator } from "./chat-coordinator";
import { useSessionApprovalMode } from "./use-session-approval-mode";

const setSessionApprovalModeMock = vi.fn();

vi.mock("@/services/chat", () => ({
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
  setSessionApprovalMode: (...args: unknown[]) => setSessionApprovalModeMock(...args),
}));

function makeSession(overrides?: Partial<SessionSummaryDto>): SessionSummaryDto {
  return {
    id: "sess-1",
    title: "测试会话",
    approvalMode: "auto_edit",
    createdAtMs: 1000,
    updatedAtMs: 1000,
    isActive: false,
    ...overrides,
  };
}

afterEach(() => {
  setSessionApprovalModeMock.mockReset();
});

describe("useSessionApprovalMode 会话权限模式状态与持久化", () => {
  it("空白新会话未手动修改时跟随 defaultMode，切换模式仅更新本地待发状态且可重置", async () => {
    const coord = createChatCoordinator();
    const onPersisted = vi.fn();

    const { result, rerender } = renderHook(
      ({ defaultMode }: { defaultMode: "read_only" | "auto_edit" | "full_auto" }) =>
        useSessionApprovalMode({
          isDesktop: true,
          sessions: [],
          activeSessionId: null,
          defaultMode,
          coord,
          onApprovalModePersisted: onPersisted,
        }),
      { initialProps: { defaultMode: "auto_edit" } },
    );

    expect(result.current.mode).toBe("auto_edit");
    expect(result.current.getPendingNewApprovalMode()).toBeNull();

    // 未手动修改前，随设置页默认模式变化同步更新。
    rerender({ defaultMode: "read_only" });
    expect(result.current.mode).toBe("read_only");

    // 空白会话内手动切换为 full_auto，不调用后端 IPC，也不改写 defaultMode。
    let ok = false;
    await act(async () => {
      ok = await result.current.onSelect("full_auto");
    });
    expect(ok).toBe(true);
    expect(result.current.mode).toBe("full_auto");
    expect(result.current.getPendingNewApprovalMode()).toBe("full_auto");
    expect(setSessionApprovalModeMock).not.toHaveBeenCalled();
    expect(onPersisted).not.toHaveBeenCalled();

    // 重置待发状态后回落为当前 defaultMode。
    act(() => {
      result.current.resetPendingApprovalMode();
    });
    expect(result.current.mode).toBe("read_only");
    expect(result.current.getPendingNewApprovalMode()).toBeNull();
  });

  it("已有会话切换模式即时调用 setSessionApprovalMode 并回调持久化结果，切回空白不串用旧状态", async () => {
    const coord = createChatCoordinator();
    coord.beginSelectSession("sess-1");
    const updatedSummary = makeSession({ id: "sess-1", approvalMode: "read_only" });
    setSessionApprovalModeMock.mockResolvedValueOnce(updatedSummary);
    const onPersisted = vi.fn();

    let sessions = [makeSession({ id: "sess-1", approvalMode: "auto_edit" })];
    const { result, rerender } = renderHook(
      ({ activeSessionId, list }: { activeSessionId: string | null; list: SessionSummaryDto[] }) =>
        useSessionApprovalMode({
          isDesktop: true,
          sessions: list,
          activeSessionId,
          defaultMode: "auto_edit",
          coord,
          onApprovalModePersisted: (updated) => {
            onPersisted(updated);
            sessions = list.map((s) => (s.id === updated.id ? updated : s));
          },
        }),
      { initialProps: { activeSessionId: "sess-1" as string | null, list: sessions } },
    );

    expect(result.current.mode).toBe("auto_edit");

    let ok = false;
    await act(async () => {
      ok = await result.current.onSelect("read_only");
    });
    expect(ok).toBe(true);
    expect(setSessionApprovalModeMock).toHaveBeenCalledWith({
      sessionId: "sess-1",
      approvalMode: "read_only",
    });
    expect(onPersisted).toHaveBeenCalledWith(updatedSummary);

    rerender({ activeSessionId: "sess-1", list: sessions });
    expect(result.current.mode).toBe("read_only");

    // 切入新空白会话仍恢复默认 auto_edit。
    coord.beginNewSessionView();
    rerender({ activeSessionId: null, list: sessions });
    expect(result.current.mode).toBe("auto_edit");
  });

  it("运行中、压缩中或非桌面端拦截模式切换，IPC 报错仅在目标会话激活时呈现且并发防重入", async () => {
    const coord = createChatCoordinator();
    coord.beginSelectSession("sess-1");
    const onPersisted = vi.fn();

    // 1. 非桌面端禁止切换。
    const { result: previewHook } = renderHook(() =>
      useSessionApprovalMode({
        isDesktop: false,
        sessions: [makeSession()],
        activeSessionId: "sess-1",
        defaultMode: "auto_edit",
        coord,
        onApprovalModePersisted: onPersisted,
      }),
    );
    await act(async () => {
      expect(await previewHook.current.onSelect("full_auto")).toBe(false);
    });
    expect(setSessionApprovalModeMock).not.toHaveBeenCalled();

    // 2. 运行中或压缩中禁止切换。
    coord.tryBeginCompaction("sess-1");
    const { result } = renderHook(() =>
      useSessionApprovalMode({
        isDesktop: true,
        sessions: [makeSession()],
        activeSessionId: "sess-1",
        defaultMode: "auto_edit",
        coord,
        onApprovalModePersisted: onPersisted,
      }),
    );
    await act(async () => {
      expect(await result.current.onSelect("full_auto")).toBe(false);
    });
    expect(setSessionApprovalModeMock).not.toHaveBeenCalled();
    coord.finishCompaction("sess-1", false);

    // 3. 并发请求防重入 + 报错记录与清除。
    let rejectDeferred!: (err: unknown) => void;
    setSessionApprovalModeMock.mockImplementationOnce(
      () =>
        new Promise((_resolve, reject) => {
          rejectDeferred = reject;
        }),
    );

    let firstPromise!: Promise<boolean>;
    let secondPromise!: Promise<boolean>;
    act(() => {
      firstPromise = result.current.onSelect("full_auto");
    });
    expect(result.current.saving).toBe(true);
    expect(result.current.isApprovalModeSaving()).toBe(true);
    act(() => {
      secondPromise = result.current.onSelect("read_only");
    });
    expect(await secondPromise).toBe(false);
    expect(setSessionApprovalModeMock).toHaveBeenCalledTimes(1);

    await act(async () => {
      rejectDeferred({ code: "RUN_ALREADY_ACTIVE", message: "会话仍在运行", retryable: false });
      expect(await firstPromise).toBe(false);
    });
    expect(result.current.saving).toBe(false);
    expect(result.current.isApprovalModeSaving()).toBe(false);
    expect(result.current.error?.code).toBe("RUN_ALREADY_ACTIVE");

    act(() => {
      result.current.onClearError();
    });
    expect(result.current.error).toBeNull();
  });

  it("预设建议默认权限在未手动覆盖前生效，但绝不覆盖显式选中的模式", async () => {
    const coord = createChatCoordinator();
    const { result } = renderHook(() =>
      useSessionApprovalMode({
        isDesktop: true,
        sessions: [],
        activeSessionId: null,
        defaultMode: "auto_edit",
        coord,
        onApprovalModePersisted: vi.fn(),
      }),
    );

    expect(result.current.hasExplicitNewApprovalMode()).toBe(false);
    act(() => {
      result.current.applySuggestedNewMode("read_only");
    });
    expect(result.current.mode).toBe("read_only");
    expect(result.current.getPendingNewApprovalMode()).toBe("read_only");

    // 显式手选后，后续预设建议不能静默覆写
    await act(async () => {
      await result.current.onSelect("full_auto");
    });
    expect(result.current.hasExplicitNewApprovalMode()).toBe(true);
    act(() => {
      result.current.applySuggestedNewMode("read_only");
    });
    expect(result.current.mode).toBe("full_auto");

    act(() => {
      result.current.resetPendingApprovalMode();
    });
    expect(result.current.hasExplicitNewApprovalMode()).toBe(false);
    expect(result.current.mode).toBe("auto_edit");
  });
});
