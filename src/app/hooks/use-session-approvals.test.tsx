import { act, renderHook } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import { EMPTY_APPROVALS } from "./session-helpers";
import { useSessionApprovals } from "./use-session-approvals";

vi.mock("@/services/chat", () => ({
  normalizeIpcError: (error: unknown) => ({
    code: "INTERNAL",
    message: error instanceof Error ? error.message : String(error),
    retryable: false,
  }),
  resolveApproval: vi.fn(),
}));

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
        toolName: "file_list",
        arguments: { path: "." },
        reason: "默认策略",
        riskLevel: "medium",
      });
      result.current.recordApprovalRequested({
        sessionId: "sess-1",
        runId: "run-1",
        seq: 2,
        type: "approval_requested",
        stepIndex: 0,
        toolUseId: "tu-b",
        toolName: "terminal_exec",
        arguments: { command: "cargo test" },
        reason: "终端命令需确认",
        riskLevel: "medium",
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
        toolName: "file_write",
        arguments: { path: "a.txt" },
        reason: "写入需确认",
        riskLevel: "high",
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
});
