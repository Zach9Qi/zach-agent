import { describe, expect, it, vi } from "vitest";

import { createFrameBatcher } from "@/features/chat/timeline/frame-batcher";
import type { SessionSummaryDto } from "@/types/ipc-chat";

import type { SessionRunState, SessionTerminalSnapshot } from "./session-helpers";
import { createWorkbenchCoordinator, type RunSetsSnapshot } from "./workbench-coordinator";

function makeSession(overrides: Partial<SessionSummaryDto> & { id: string }): SessionSummaryDto {
  return {
    title: "测试会话",
    approvalMode: "auto_edit",
    createdAtMs: 1000,
    updatedAtMs: 1000,
    isActive: false,
    ...overrides,
  };
}

function makeRunState(overrides?: Partial<SessionRunState>): SessionRunState {
  return {
    runId: null,
    assistantMessageId: "msg-2",
    userMessage: { id: "msg-1", role: "user", content: "测试" },
    expectedUserCount: 1,
    streamedText: "",
    steps: [],
    deltaBatcher: createFrameBatcher(() => undefined),
    controller: new AbortController(),
    cancelRequestedBeforeAck: false,
    ...overrides,
  };
}

describe("WorkbenchCoordinator 并发协调边界", () => {
  it("冷启动在用户操作前自动选中首条会话；用户先切会话则丢弃迟到的冷启动详情", () => {
    const coord = createWorkbenchCoordinator();
    const disk = [makeSession({ id: "s1" }), makeSession({ id: "s2" })];

    const cold = coord.pickColdStartTarget(disk);
    expect(cold).toEqual({ sessionId: "s1", seq: 1 });
    if (!cold) throw new Error("expected cold start target");

    // 用户抢先切到 s2，冷启动详情迟到后必须被拒写
    const select = coord.beginSelectSession("s2");
    expect(select.reuseInMemoryTranscript).toBe(false);
    expect(coord.commitColdStartDetail("s1", cold.seq)).toBe(false);
    expect(coord.getActiveSessionId()).toBe("s2");

    // 用户已操作后再次冷启动选目标应返回 null
    expect(coord.pickColdStartTarget(disk)).toBeNull();
  });

  it("新会话 ack 到达前若已切走则不抢焦点，且支持 ack 前延迟取消与订阅集合同步", () => {
    const coord = createWorkbenchCoordinator();
    const snapshots: RunSetsSnapshot[] = [];
    const unsubscribe = coord.subscribeRunSets((snap) => snapshots.push(snap));

    const target = coord.getSendTarget();
    expect(target).toEqual({ sessionIdForRequest: null, capturedNewViewId: 0 });

    const plan = coord.beginRunAttempt(target);
    expect(plan).not.toBeNull();
    if (!plan) throw new Error("expected run start plan");
    const run = makeRunState();
    coord.registerPendingNewRun(plan.capturedNewViewId, run);
    expect(coord.isCurrentViewRunning()).toBe(true);
    expect(snapshots.at(-1)?.pendingNewViewIds.has(0)).toBe(true);

    // 同一空白页禁止重入发送
    expect(coord.beginRunAttempt(coord.getSendTarget())).toBeNull();

    // ack 前登记取消，随后切往全新空白页
    const stopTarget = coord.getStopTarget();
    expect(stopTarget?.kind).toBe("pending");
    if (stopTarget) stopTarget.run.cancelRequestedBeforeAck = true;

    const nextView = coord.beginNewSessionView();
    expect(nextView).toBe(1);
    expect(coord.isCurrentViewRunning()).toBe(false);

    // 原新建请求的 ack 到达：后台建会话，不抢走当前新空白页焦点，并触发立即取消标志
    const outcome = coord.promoteRunOnAck({
      ackSessionId: "s-bg",
      runId: "run-bg",
      run,
      sessionIdForRequest: plan.sessionIdForRequest,
      capturedNewViewId: plan.capturedNewViewId,
      startViewSeq: plan.startViewSeq,
    });
    expect(outcome).toEqual({ shouldFocusNewSession: false, shouldCancelImmediately: true });
    expect(coord.getActiveSessionId()).toBeNull();
    expect(coord.isSessionRunning("s-bg")).toBe(true);
    expect(snapshots.at(-1)?.activeSessionIds.has("s-bg")).toBe(true);
    expect(snapshots.at(-1)?.pendingNewViewIds.size).toBe(0);

    // 切回运行中且已加载的会话直接复用内存转录
    const back = coord.beginSelectSession("s-bg");
    expect(back.reuseInMemoryTranscript).toBe(true);

    unsubscribe();
  });

  it("回退守卫令牌在切会话、删除会话或开始新流后立即失效，应用回退后清除旧终态快照", () => {
    const coord = createWorkbenchCoordinator();
    const sel = coord.beginSelectSession("s1");
    const terminal: SessionTerminalSnapshot = {
      outcome: "failed",
      assistantMessageId: "a1",
      userMessage: { id: "u1", role: "user", content: "hi" },
      expectedUserCount: 1,
      content: "",
      runId: "r1",
      finishedAtMs: 2000,
      steps: [],
    };
    const run = makeRunState({ runId: "r1" });
    coord.registerActiveRun("s1", run);
    // 运行中禁止捕获回退令牌
    expect(coord.captureRewindGuard()).toBeNull();

    coord.completeRun("s1", run, terminal);
    expect(coord.commitSessionDetail("s1", sel.seq)).toEqual({
      applied: true,
      isRunning: false,
      terminal,
    });

    const guard = coord.captureRewindGuard();
    expect(guard).not.toBeNull();
    if (!guard) throw new Error("expected rewind guard");
    expect(coord.isRewindGuardValid(guard)).toBe(true);

    // 应用回退：作废旧 loadSeq 与终态快照
    coord.recordRewindApplied("s1");
    expect(coord.isRewindGuardValid(guard)).toBe(false);
    expect(coord.getTerminalSnapshot("s1")).toBeUndefined();
  });

  it("删除会话过滤迟到列表防复活，删除当前会话递增空白视图序号，卸载时中止全部在途流", () => {
    const coord = createWorkbenchCoordinator();
    const listSeq = coord.beginListRefresh();
    coord.beginSelectSession("s1");

    const del = coord.recordSessionDeleted("s1");
    expect(del).toEqual({ clearedActive: true, nextNewSessionViewId: 1 });
    expect(coord.isListRefreshCurrent(listSeq)).toBe(false);
    expect(
      coord.filterAndHydrateSessions([makeSession({ id: "s1" }), makeSession({ id: "s2" })]).map(
        (item) => item.id,
      ),
    ).toEqual(["s2"]);

    const abortSpy = vi.fn();
    const run = makeRunState();
    run.controller.signal.addEventListener("abort", abortSpy);
    coord.registerActiveRun("s2", run);

    coord.abortAllRuns();
    expect(abortSpy).toHaveBeenCalledOnce();
    expect(coord.isSessionRunning("s2")).toBe(false);
  });

  it("手动压缩与发送/回退/工作区互斥，且后台会话压缩完成不作废当前正在加载的另一会话与列表刷新", () => {
    const coord = createWorkbenchCoordinator();
    const selA = coord.beginSelectSession("sA");
    expect(coord.commitSessionDetail("sA", selA.seq).applied).toBe(true);

    // 抢占压缩槽位并阻塞同会话重入、发送、回退与工作区变更
    expect(coord.tryBeginCompaction("sA")).toBe(true);
    expect(coord.tryBeginCompaction("sA")).toBe(false);
    expect(coord.isSessionCompacting("sA")).toBe(true);
    expect(coord.isCurrentViewRunning()).toBe(true);
    expect(coord.beginRunAttempt(coord.getSendTarget())).toBeNull();
    expect(coord.captureRewindGuard()).toBeNull();

    // 在 sA 压缩等待期间切到 sB 加载详情并同时有在途列表刷新
    const listSeq = coord.beginListRefresh();
    const selB = coord.beginSelectSession("sB");
    expect(coord.isCurrentViewRunning()).toBe(false);

    // 后台 sA 压缩完成：不得击落 sB 的在途 loadSeq 与全局 listSeq
    coord.finishCompaction("sA", true);
    expect(coord.isSessionCompacting("sA")).toBe(false);
    expect(coord.isListRefreshCurrent(listSeq)).toBe(true);
    expect(coord.commitSessionDetail("sB", selB.seq)).toEqual({
      applied: true,
      isRunning: false,
      terminal: undefined,
    });

    // 若在当前活跃会话完成压缩，则正常作废该会话此前未返回的旧详情加载
    const staleB = coord.beginSelectSession("sB");
    expect(coord.tryBeginCompaction("sB")).toBe(true);
    coord.finishCompaction("sB", true);
    expect(coord.commitSessionDetail("sB", staleB.seq)).toEqual({ applied: false });
  });

  it("持久化工作区与权限模式均作废在途 listSeq，并在命中当前会话时作废在途 loadSeq 而不误伤其他会话", () => {
    const coord = createWorkbenchCoordinator();

    // 1. 当前活跃会话 s1 切入重拉详情且后台有列表刷新，先保存权限模式或工作区均须作废二者。
    const list1 = coord.beginListRefresh();
    const sel1 = coord.beginSelectSession("s1");
    coord.recordApprovalModePersisted("s1");
    expect(coord.isListRefreshCurrent(list1)).toBe(false);
    expect(coord.isLoadCurrent(sel1.seq)).toBe(false);
    expect(coord.commitSessionDetail("s1", sel1.seq)).toEqual({ applied: false });

    const list2 = coord.beginListRefresh();
    const sel1Retry = coord.beginSelectSession("s1");
    coord.recordWorkspacePersisted("s1");
    expect(coord.isListRefreshCurrent(list2)).toBe(false);
    expect(coord.isLoadCurrent(sel1Retry.seq)).toBe(false);
    expect(coord.commitSessionDetail("s1", sel1Retry.seq)).toEqual({ applied: false });

    // 2. 用户已切到 s2，后台 s1 持久化完成时仅作废 listSeq，不得击落 s2 在途 loadSeq。
    const list3 = coord.beginListRefresh();
    const sel2 = coord.beginSelectSession("s2");
    coord.recordApprovalModePersisted("s1");
    expect(coord.isListRefreshCurrent(list3)).toBe(false);
    expect(coord.isLoadCurrent(sel2.seq)).toBe(true);
    expect(coord.commitSessionDetail("s2", sel2.seq)).toEqual({
      applied: true,
      isRunning: false,
      terminal: undefined,
    });
  });
});
