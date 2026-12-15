import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { SessionDetailDto, SessionSummaryDto } from "@/types/ipc-chat";
import type { ListPresetsResultDto, PresetSummaryDto } from "@/types/ipc-prompts";
import type { ReasoningEffort, RuntimeStatusDto } from "@/types/ipc-provider";

import { readyStatus } from "../tests/chat-workspace-fixtures.test.helper";
import { useChatDomain } from "./use-chat-domain";

const listSessionsMock = vi.fn<() => Promise<SessionSummaryDto[]>>();
const getSessionDetailMock = vi.fn<(input: { sessionId: string }) => Promise<SessionDetailDto>>();
const deleteSessionMock = vi.fn<(input: { sessionId: string }) => Promise<{ deleted: boolean }>>();
const listPresetsMock = vi.fn<() => Promise<ListPresetsResultDto>>();
const setSessionPresetMock =
  vi.fn<(input: { sessionId: string; presetId?: string | null }) => Promise<SessionSummaryDto>>();

vi.mock("@/services/chat", async (importOriginal) => {
  const actual = await importOriginal<Record<string, unknown>>();
  return {
    ...actual,
    listSessions: () => listSessionsMock(),
    getSessionDetail: (input: { sessionId: string }) => getSessionDetailMock(input),
    deleteSession: (input: { sessionId: string }) => deleteSessionMock(input),
  };
});

vi.mock("@/services/prompts", async (importOriginal) => {
  const actual = await importOriginal<Record<string, unknown>>();
  return {
    ...actual,
    listPresets: () => listPresetsMock(),
    setSessionPreset: (input: { sessionId: string; presetId?: string | null }) =>
      setSessionPresetMock(input),
  };
});

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

const PRESET_BOTH: PresetSummaryDto = {
  id: "code-assistant",
  name: "编程助手",
  description: "双建议默认值",
  scope: "builtin",
  readonly: true,
  defaultApprovalMode: "read_only",
  defaultModel: "claude-opus-4-1",
  defaultReasoningEffort: "high",
};

const PRESET_EFFORT_ONLY: PresetSummaryDto = {
  id: "light-reviewer",
  name: "轻量审校",
  description: "仅声明思考档位",
  scope: "global",
  readonly: false,
  defaultApprovalMode: "full_auto",
  defaultReasoningEffort: "low",
};

function makeRuntime(overrides?: Partial<RuntimeStatusDto>): RuntimeStatusDto {
  return {
    ...readyStatus,
    activeProfileId: "ant-main",
    activeModel: "claude-sonnet-4-5",
    reasoningEffort: "medium",
    ...overrides,
  };
}

function makeSession(overrides?: Partial<SessionSummaryDto>): SessionSummaryDto {
  return {
    id: "sess-1",
    title: "历史会话",
    approvalMode: "auto_edit",
    presetId: "code-assistant",
    createdAtMs: 1000,
    updatedAtMs: 1000,
    isActive: false,
    ...overrides,
  };
}

function makeDetail(session: SessionSummaryDto, usageSource: "exact" | "estimated" = "estimated"): SessionDetailDto {
  return {
    session,
    messages: [{ id: "m1", role: "user", content: "历史消息", createdAtMs: 1000 }],
    compactions: [],
    isActive: false,
    resumable: false,
    contextStatus: {
      usedTokens: 12000,
      breakdown: {
        systemTokens: 1200,
        toolsTokens: 3000,
        summaryTokens: 0,
        conversationTokens: 7800,
        toolIoTokens: 0,
        mediaTokens: 0,
      },
      windowTokens: 100000,
      windowTokensKnown: true,
      inputBudgetTokens: 90000,
      autoCompactThresholdTokens: 76500,
      usageSource,
      compactionRecommended: false,
      appliedMicroPrune: false,
      appliedHardTruncate: false,
    },
  };
}

afterEach(() => {
  listSessionsMock.mockReset();
  getSessionDetailMock.mockReset();
  deleteSessionMock.mockReset();
  listPresetsMock.mockReset();
  setSessionPresetMock.mockReset();
});

describe("useChatDomain 预设并发冷启动、草稿生命周期与上下文刷新集成", () => {
  it("冷启动空库：listPresets 先于 runtimeStatus 与 listSessions 完成时延后至全就绪再应用默认预设", async () => {
    const sessionsDef = deferred<SessionSummaryDto[]>();
    const presetsDef = deferred<ListPresetsResultDto>();
    listSessionsMock.mockReturnValueOnce(sessionsDef.promise);
    listPresetsMock.mockReturnValueOnce(presetsDef.promise);

    const onApplyPresetModel = vi.fn().mockResolvedValue(undefined);
    const onApplyPresetReasoningEffort = vi.fn().mockResolvedValue(undefined);

    const { result, rerender } = renderHook(
      ({ status }: { status: RuntimeStatusDto | null }) =>
        useChatDomain({
          isDesktop: true,
          view: "chat",
          activeModel: status?.activeModel ?? null,
          defaultApprovalMode: "auto_edit",
          runtimeStatus: status,
          onRunStarted: vi.fn(),
          onWorkspaceTrustGranted: vi.fn(),
          onApplyPresetModel,
          onApplyPresetReasoningEffort,
        }),
      { initialProps: { status: null as RuntimeStatusDto | null } },
    );

    // 1) listPresets 最先返回：仅同步 UI 状态与建议权限，不提前触发模型/思考 IPC
    await act(async () => {
      presetsDef.resolve({ presets: [PRESET_BOTH], defaultPresetId: "code-assistant" });
      await Promise.resolve();
    });
    expect(result.current.viewModel.preset.presetId).toBe("code-assistant");
    expect(onApplyPresetModel).not.toHaveBeenCalled();

    // 2) runtimeStatus 到达但 listSessions 仍在加载：依旧等待，不盲目写全局配置
    rerender({ status: makeRuntime() });
    await act(async () => {
      await Promise.resolve();
    });
    expect(onApplyPresetModel).not.toHaveBeenCalled();

    // 3) listSessions 返回空库：全部就绪后按序补应用默认预设的推荐模型与思考强度
    await act(async () => {
      sessionsDef.resolve([]);
      await Promise.resolve();
    });
    expect(result.current.viewModel.approvalMode.mode).toBe("read_only");
    expect(onApplyPresetModel).toHaveBeenCalledWith("ant-main", "claude-opus-4-1");
    expect(onApplyPresetReasoningEffort).toHaveBeenCalledWith("high");
  });

  it("冷启动存在历史会话：在 getSessionDetail 完成前绝不因默认预设静默改写全局模型", async () => {
    const session = makeSession({ id: "sess-cold", presetId: "light-reviewer", approvalMode: "full_auto" });
    const sessionsDef = deferred<SessionSummaryDto[]>();
    const detailDef = deferred<SessionDetailDto>();
    listSessionsMock.mockReturnValueOnce(sessionsDef.promise);
    getSessionDetailMock.mockReturnValueOnce(detailDef.promise);
    listPresetsMock.mockResolvedValueOnce({ presets: [PRESET_BOTH, PRESET_EFFORT_ONLY], defaultPresetId: "code-assistant" });

    const onApplyPresetModel = vi.fn().mockResolvedValue(undefined);
    const onApplyPresetReasoningEffort = vi.fn().mockResolvedValue(undefined);

    const { result } = renderHook(() =>
      useChatDomain({
        isDesktop: true,
        view: "chat",
        activeModel: "claude-sonnet-4-5",
        defaultApprovalMode: "auto_edit",
        runtimeStatus: makeRuntime(),
        onRunStarted: vi.fn(),
        onWorkspaceTrustGranted: vi.fn(),
        onApplyPresetModel,
        onApplyPresetReasoningEffort,
      }),
    );

    await act(async () => {
      await Promise.resolve();
    });
    expect(onApplyPresetModel).not.toHaveBeenCalled();

    // listSessions 返回非空并转入 getSessionDetail：isColdStartSessionResolving 期间仍拦截
    await act(async () => {
      sessionsDef.resolve([session]);
      await Promise.resolve();
    });
    expect(onApplyPresetModel).not.toHaveBeenCalled();

    await act(async () => {
      detailDef.resolve(makeDetail(session, "exact"));
      await Promise.resolve();
    });
    expect(result.current.viewModel.conversation.sessionId).toBe("sess-cold");
    expect(result.current.viewModel.preset.presetId).toBe("light-reviewer");
    expect(onApplyPresetModel).not.toHaveBeenCalled();
    expect(onApplyPresetReasoningEffort).not.toHaveBeenCalled();
  });

  it("reapplyDefaultPresetRuntimeDefaults 不覆盖异步期间的新选预设；删除激活会话同步默认预设建议；已有会话切换预设后刷新上下文", async () => {
    const session = makeSession({ id: "sess-1", approvalMode: "auto_edit", presetId: "code-assistant" });
    listSessionsMock.mockResolvedValueOnce([session]);
    getSessionDetailMock.mockResolvedValueOnce(makeDetail(session, "exact"));
    listPresetsMock.mockResolvedValueOnce({ presets: [PRESET_BOTH, PRESET_EFFORT_ONLY], defaultPresetId: "code-assistant" });

    let currentStatus = makeRuntime();
    const onApplyPresetModel = vi.fn(async (profileId: string, model: string) => {
      currentStatus = { ...currentStatus, activeProfileId: profileId, activeModel: model };
    });
    const onApplyPresetReasoningEffort = vi.fn(async (effort: ReasoningEffort | null) => {
      currentStatus = { ...currentStatus, reasoningEffort: effort };
    });
    const onRestoreChatDefaults = vi.fn(async () => {
      currentStatus = makeRuntime({ activeModel: "claude-sonnet-4-5", reasoningEffort: "medium" });
      return currentStatus;
    });

    const { result } = renderHook(() =>
      useChatDomain({
        isDesktop: true,
        view: "chat",
        activeModel: currentStatus.activeModel,
        defaultApprovalMode: "auto_edit",
        runtimeStatus: currentStatus,
        onRunStarted: vi.fn(),
        onWorkspaceTrustGranted: vi.fn(),
        onApplyPresetModel,
        onApplyPresetReasoningEffort,
        onRestoreChatDefaults,
      }),
    );

    await act(async () => {
      await Promise.resolve();
    });
    expect(result.current.viewModel.compaction.contextStatus?.usageSource).toBe("exact");

    // 1) 已有闲置会话切换预设后调用 getSessionDetail 刷新上下文水位（exact -> estimated）
    const updatedSummary = makeSession({ id: "sess-1", presetId: "light-reviewer" });
    setSessionPresetMock.mockResolvedValueOnce(updatedSummary);
    getSessionDetailMock.mockResolvedValueOnce(makeDetail(updatedSummary, "estimated"));
    await act(async () => {
      await result.current.viewModel.preset.onSelect?.("light-reviewer");
      await Promise.resolve();
    });
    expect(getSessionDetailMock).toHaveBeenLastCalledWith({ sessionId: "sess-1" });
    expect(result.current.viewModel.compaction.contextStatus?.usageSource).toBe("estimated");

    // 2) 新建会话后用户立即切换为 light-reviewer，异步回归的 reapplyDefaultPresetRuntimeDefaults 不得覆写
    let newViewId = 0;
    act(() => {
      newViewId = result.current.startNewSession();
    });
    await act(async () => {
      await result.current.viewModel.preset.onSelect?.("light-reviewer");
    });
    const callsBeforeStaleReapply = onApplyPresetModel.mock.calls.length;
    await act(async () => {
      result.current.reapplyDefaultPresetRuntimeDefaults(newViewId, currentStatus);
      await Promise.resolve();
    });
    expect(result.current.viewModel.preset.presetId).toBe("light-reviewer");
    expect(result.current.viewModel.approvalMode.mode).toBe("full_auto");
    expect(onApplyPresetModel).toHaveBeenCalledTimes(callsBeforeStaleReapply);

    // 3) 从仅声明 effort 的预设切到双推荐预设，再切换回单推荐预设应触发基线恢复
    await act(async () => {
      await result.current.viewModel.preset.onSelect?.("code-assistant");
      await Promise.resolve();
    });
    expect(onApplyPresetModel).toHaveBeenLastCalledWith("ant-main", "claude-opus-4-1");
    await act(async () => {
      await result.current.viewModel.preset.onSelect?.("light-reviewer");
      await Promise.resolve();
    });
    expect(onRestoreChatDefaults).toHaveBeenCalledTimes(1);
    expect(onApplyPresetReasoningEffort).toHaveBeenLastCalledWith("low");

    // 4) 切回 sess-1 并删除当前激活会话：回到空白新会话并同步默认预设建议权限/模型/思考
    getSessionDetailMock.mockResolvedValueOnce(makeDetail(updatedSummary, "estimated"));
    await act(async () => {
      result.current.selectSession("sess-1");
      await Promise.resolve();
    });
    deleteSessionMock.mockResolvedValueOnce({ deleted: true });
    onApplyPresetModel.mockClear();
    await act(async () => {
      await result.current.viewModel.sidebar.onDeleteSession("sess-1");
      await Promise.resolve();
    });
    expect(result.current.viewModel.conversation.sessionId).toBeNull();
    expect(result.current.viewModel.preset.presetId).toBe("code-assistant");
    expect(result.current.viewModel.approvalMode.mode).toBe("read_only");
    expect(onApplyPresetModel).toHaveBeenCalledWith("ant-main", "claude-opus-4-1");
  });
});
