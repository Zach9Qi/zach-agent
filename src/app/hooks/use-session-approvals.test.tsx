import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { EMPTY_APPROVALS } from "./session-helpers";
import { useSessionApprovals } from "./use-session-approvals";

const resolveApprovalMock = vi.fn();

vi.mock("@/services/chat", () => ({
  normalizeIpcError: (error: unknown) => ({
    code: "INTERNAL",
    message: error instanceof Error ? error.message : String(error),
    retryable: false,
  }),
  resolveApproval: (...args: unknown[]) => resolveApprovalMock(...args),
}));

afterEach(() => {
  resolveApprovalMock.mockReset();
});

describe("useSessionApprovals 内存状态清理与收敛", () => {
  it("recordApprovalResolved(approved: true) 仅移除目标条目并在清空时回收会话键，denied 保留状态与原因", () => {
    const { result } = renderHook(() => useSessionApprovals(true));

    act(() => {
      result.current.recordApprovalRequested({
        sessionId: "sess-1",
        runId: "run-1",
        seq: 1,
        type: "approval_requested",
        stepIndex: 0,
        toolUseId: "tu-a",
        toolName: "find",
        arguments: { path: "." },
        reason: "默认策略",
        rememberOptions: [],
      });
      result.current.recordApprovalRequested({
        sessionId: "sess-1",
        runId: "run-1",
        seq: 2,
        type: "approval_requested",
        stepIndex: 0,
        toolUseId: "tu-b",
        toolName: "exec",
        arguments: { command: "cargo test" },
        reason: "终端命令需确认",
        rememberOptions: [],
      });
    });

    expect(result.current.getSessionApprovals("sess-1").map((c) => c.toolUseId)).toEqual(["tu-a", "tu-b"]);

    // 批准 tu-a：仅移除 tu-a，保留同会话另一张未决卡 tu-b。
    act(() => {
      result.current.recordApprovalResolved({
        sessionId: "sess-1",
        runId: "run-1",
        seq: 3,
        type: "approval_resolved",
        stepIndex: 0,
        toolUseId: "tu-a",
        approved: true,
      });
    });
    expect(result.current.getSessionApprovals("sess-1").map((c) => c.toolUseId)).toEqual(["tu-b"]);

    // 批准最后一张 tu-b：会话键经 omitRecordKey 清理，回退到共享 EMPTY_APPROVALS 引用。
    act(() => {
      result.current.recordApprovalResolved({
        sessionId: "sess-1",
        runId: "run-1",
        seq: 4,
        type: "approval_resolved",
        stepIndex: 0,
        toolUseId: "tu-b",
        approved: true,
      });
    });
    expect(result.current.getSessionApprovals("sess-1")).toBe(EMPTY_APPROVALS);

    // 拒绝态保留条目与 resolvedReason，供工具行回退说明、过程流抑展与无卡兜底使用。
    act(() => {
      result.current.recordApprovalRequested({
        sessionId: "sess-1",
        runId: "run-2",
        seq: 1,
        type: "approval_requested",
        stepIndex: 0,
        toolUseId: "tu-deny",
        toolName: "write",
        arguments: { path: "a.txt" },
        reason: "写入需确认",
        rememberOptions: [],
      });
      result.current.recordApprovalResolved({
        sessionId: "sess-1",
        runId: "run-2",
        seq: 2,
        type: "approval_resolved",
        stepIndex: 0,
        toolUseId: "tu-deny",
        approved: false,
        reason: "用户拒绝写入",
      });
    });
    const deniedList = result.current.getSessionApprovals("sess-1");
    expect(deniedList).toHaveLength(1);
    expect(deniedList[0]?.status).toBe("denied");
    expect(deniedList[0]?.resolvedReason).toBe("用户拒绝写入");
  });

  it("工作区作用域记住成功时触发 onWorkspaceTrustGranted，会话作用域/失败/Deny { feedback } 正确透传且不误触发刷新", async () => {
    const onWorkspaceTrustGranted = vi.fn();
    const { result } = renderHook(() => useSessionApprovals(true, onWorkspaceTrustGranted));

    act(() => {
      result.current.recordApprovalRequested({
        sessionId: "sess-1",
        runId: "run-w",
        seq: 1,
        type: "approval_requested",
        stepIndex: 0,
        toolUseId: "tu-ws",
        toolName: "exec",
        arguments: { command: "cargo test" },
        reason: "命令需审批",
        rememberOptions: [
          {
            optionId: "cmd_prefix:cargo_test",
            label: "总是允许 `cargo test` 命令",
            payload: { kind: "command_prefix", shell: "gitBash", prefix: ["cargo", "test"] },
          },
        ],
      });
      result.current.recordApprovalRequested({
        sessionId: "sess-1",
        runId: "run-w",
        seq: 2,
        type: "approval_requested",
        stepIndex: 0,
        toolUseId: "tu-sess",
        toolName: "exec",
        arguments: { command: "bun test" },
        reason: "命令需审批",
        rememberOptions: [
          {
            optionId: "cmd_prefix:bun_test",
            label: "总是允许 `bun test` 命令",
            payload: { kind: "command_prefix", shell: "gitBash", prefix: ["bun", "test"] },
          },
        ],
      });
      result.current.recordApprovalRequested({
        sessionId: "sess-1",
        runId: "run-w",
        seq: 3,
        type: "approval_requested",
        stepIndex: 0,
        toolUseId: "tu-deny-fb",
        toolName: "exec",
        arguments: { command: "npm test" },
        reason: "命令需审批",
        rememberOptions: [],
      });
    });

    const cards = result.current.getSessionApprovals("sess-1");
    const wsCard = cards[0];
    const sessCard = cards[1];
    const denyCard = cards[2];
    if (!wsCard || !sessCard || !denyCard) throw new Error("expected 3 approval cards");

    // 1. workspace scope 成功返回 resolved: true -> 触发刷新安全策略。
    resolveApprovalMock.mockResolvedValueOnce({ resolved: true });
    await act(async () => {
      result.current.handleResolveApproval(wsCard, {
        kind: "approve_and_remember",
        optionId: "cmd_prefix:cargo_test",
        scope: "workspace",
      });
      await Promise.resolve();
    });
    expect(resolveApprovalMock).toHaveBeenNthCalledWith(1, {
      sessionId: "sess-1",
      runId: "run-w",
      toolUseId: "tu-ws",
      decision: {
        kind: "approve_and_remember",
        optionId: "cmd_prefix:cargo_test",
        scope: "workspace",
      },
    });
    expect(onWorkspaceTrustGranted).toHaveBeenCalledTimes(1);

    // 2. session scope 成功不触发 onWorkspaceTrustGranted。
    resolveApprovalMock.mockResolvedValueOnce({ resolved: true });
    await act(async () => {
      result.current.handleResolveApproval(sessCard, {
        kind: "approve_and_remember",
        optionId: "cmd_prefix:bun_test",
        scope: "session",
      });
      await Promise.resolve();
    });
    expect(onWorkspaceTrustGranted).toHaveBeenCalledTimes(1);

    // 3. deny 携带纠正反馈正确透传给 resolveApproval。
    resolveApprovalMock.mockResolvedValueOnce({ resolved: true });
    await act(async () => {
      result.current.handleResolveApproval(denyCard, {
        kind: "deny",
        feedback: "改用 bun test 执行单测",
      });
      await Promise.resolve();
    });
    expect(resolveApprovalMock).toHaveBeenNthCalledWith(3, {
      sessionId: "sess-1",
      runId: "run-w",
      toolUseId: "tu-deny-fb",
      decision: { kind: "deny", feedback: "改用 bun test 执行单测" },
    });
    expect(onWorkspaceTrustGranted).toHaveBeenCalledTimes(1);
  });
});
