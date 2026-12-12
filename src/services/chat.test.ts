import { afterEach, describe, expect, it, vi } from "vitest";

import type {
  ChatStreamEnvelope,
  CompactSessionInput,
  CompactSessionResultDto,
  SessionDetailDto,
  SessionSummaryDto,
  StartRunAck,
} from "@/types/ipc-chat";
import type { SaveSecurityPolicyInput, SecurityPolicyDto } from "@/types/ipc-policy";
import type { TerminalShellsDto } from "@/types/ipc-terminal";
import type {
  RefreshProviderModelsInput,
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SetCompactionSettingsInput,
  SyncProviderModelsInput,
  TestProviderModelInput,
} from "@/types/ipc-provider";

import {
  cancelRun,
  compactSession,
  deleteSession,
  getSessionDetail,
  listSessions,
  normalizeIpcError,
  pickWorkspaceDirectory,
  previewRewind,
  renameSession,
  resolveApproval,
  rewindSession,
  sendMessage,
  setSessionWorkspace,
} from "./chat";
import { isIpcError } from "./ipc-error";
import {
  deleteProviderProfile,
  getRuntimeStatus,
  getSecurityPolicy,
  getTerminalShells,
  refreshProviderModels,
  saveProviderProfile,
  saveSecurityPolicy,
  setActiveModel,
  setCompactionSettings,
  setMaxSteps,
  setModelFavorite,
  setReasoningEffort,
  setTerminalShell,
  syncProviderModels,
  testProviderModel,
} from "./settings";

interface ChannelMessagePacket {
  index: number;
  message?: unknown;
  end?: true;
}

interface TauriChannelMock {
  invoke: ReturnType<typeof vi.fn>;
  callbacks: Map<number, (payload: ChannelMessagePacket) => void>;
  unregistered: number[];
  emitChannel: (channelToken: string, envelope: ChatStreamEnvelope) => void;
  endChannel: (channelToken: string) => void;
}

interface TauriTestWindow extends Window {
  isTauri?: boolean;
  __TAURI_INTERNALS__?: {
    invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    transformCallback: (cb?: (payload: ChannelMessagePacket) => void) => number;
    unregisterCallback: (id: number) => void;
    metadata: {
      currentWindow: { label: string };
      currentWebview: { label: string; windowLabel: string };
    };
  };
}

function installTauriChannelMock(): TauriChannelMock {
  const callbacks = new Map<number, (payload: ChannelMessagePacket) => void>();
  const nextIndices = new Map<number, number>();
  const unregistered: number[] = [];
  let nextId = 100;

  const invoke = vi.fn();
  const win = window as TauriTestWindow;
  win.isTauri = true;
  win.__TAURI_INTERNALS__ = {
    invoke,
    transformCallback(cb) {
      const id = nextId++;
      if (cb) callbacks.set(id, cb);
      nextIndices.set(id, 0);
      return id;
    },
    unregisterCallback(id) {
      unregistered.push(id);
      callbacks.delete(id);
    },
    metadata: {
      currentWindow: { label: "main" },
      currentWebview: { label: "main", windowLabel: "main" },
    },
  };

  function parseChannelId(channelToken: string): number {
    const match = /^__CHANNEL__:(\d+)$/.exec(channelToken);
    if (!match?.[1]) throw new Error(`无效 Channel 标记: ${channelToken}`);
    return Number(match[1]);
  }

  return {
    invoke,
    callbacks,
    unregistered,
    emitChannel(channelToken, envelope) {
      const id = parseChannelId(channelToken);
      const cb = callbacks.get(id);
      const index = nextIndices.get(id) ?? 0;
      nextIndices.set(id, index + 1);
      cb?.({ index, message: envelope });
    },
    endChannel(channelToken) {
      const id = parseChannelId(channelToken);
      const cb = callbacks.get(id);
      const index = nextIndices.get(id) ?? 0;
      nextIndices.set(id, index + 1);
      cb?.({ index, end: true });
    },
  };
}

afterEach(() => {
  const win = window as TauriTestWindow;
  delete win.isTauri;
  delete win.__TAURI_INTERNALS__;
});

describe("chat IPC 服务", () => {
  it("严格按 ADR-0010/0013 键名调用运行时状态、多配置管理、模型同步、安全策略与 cancel_run，并在预览态零调用", async () => {
    const saveProfileInput: SaveProviderProfileInput = {
      id: "ant-main",
      name: "Anthropic 官方",
      preset: "anthropic",
      maxOutputTokens: null,
      syncedModels: ["claude-sonnet-4-5"],
      customModels: [],
      apiKey: "sk-ant-test-key",
      activate: true,
      preferredModel: "claude-sonnet-4-5",
      modelOverrides: {},
    };
    const syncInput: SyncProviderModelsInput = {
      profileId: "ant-main",
      preset: "anthropic",
    };
    const refreshInput: RefreshProviderModelsInput = {
      profileId: "ant-main",
    };
    const savePolicyInput: SaveSecurityPolicyInput = {
      defaultMode: "read_only",
      protectedPaths: ["**/.env"],
    };

    // 无桌面运行时预览守卫：8 项配置、推理强度、步数与策略 IPC 直接抛结构化错误。
    await expect(saveProviderProfile(saveProfileInput)).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });
    await expect(deleteProviderProfile({ profileId: "ant-main" })).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });
    await expect(
      setActiveModel({ profileId: "ant-main", model: "claude-sonnet-4-5" }),
    ).rejects.toMatchObject({ code: "INTERNAL_ERROR" });
    await expect(
      setReasoningEffort({
        effort: "high",
      }),
    ).rejects.toMatchObject({ code: "INTERNAL_ERROR" });
    await expect(setMaxSteps({ maxSteps: 20 })).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });
    await expect(syncProviderModels(syncInput)).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });
    await expect(refreshProviderModels(refreshInput)).rejects.toEqual({
      code: "INTERNAL_ERROR",
      message: "当前为浏览器预览模式，刷新远端模型列表仅在桌面应用中可用",
      retryable: false,
    });
    // 即使页面上存在 __TAURI_INTERNALS__.invoke，只要未标记 isTauri 桌面运行时，守卫必须直接拦截且零调用。
    const previewInvokeSpy = vi.fn();
    (window as TauriTestWindow).__TAURI_INTERNALS__ = {
      invoke: previewInvokeSpy,
      transformCallback: () => 1,
      unregisterCallback: () => undefined,
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main", windowLabel: "main" },
      },
    };
    const testModelInput: TestProviderModelInput = {
      profileId: "ant-main",
      preset: "anthropic",
      model: "claude-sonnet-4-5",
    };
    await expect(refreshProviderModels(refreshInput)).rejects.toEqual({
      code: "INTERNAL_ERROR",
      message: "当前为浏览器预览模式，刷新远端模型列表仅在桌面应用中可用",
      retryable: false,
    });
    await expect(testProviderModel(testModelInput)).rejects.toEqual({
      code: "INTERNAL_ERROR",
      message: "当前为浏览器预览模式，测试模型连通性仅在桌面应用中可用",
      retryable: false,
    });
    await expect(
      setModelFavorite({ profileId: "ant-main", model: "claude-sonnet-4-5", favorite: true }),
    ).rejects.toEqual({
      code: "INTERNAL_ERROR",
      message: "当前为浏览器预览模式，收藏或取消收藏模型仅在桌面应用中可用",
      retryable: false,
    });
    expect(previewInvokeSpy).not.toHaveBeenCalled();
    delete (window as TauriTestWindow).__TAURI_INTERNALS__;
    await expect(getSecurityPolicy()).rejects.toMatchObject({ code: "INTERNAL_ERROR" });
    await expect(saveSecurityPolicy(savePolicyInput)).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });

    const mock = installTauriChannelMock();
    const status: RuntimeStatusDto = {
      platform: "windows",
      activeProfileId: "ant-main",
      activeModel: "claude-sonnet-4-5",
      reasoningEffort: null,
      supportedReasoningEfforts: ["low", "medium", "high", "xhigh", "max"],
      maxSteps: null,
      autoCompactEnabled: true,
      autoCompactThresholdPercent: 85,
      attachmentRetentionDays: 30,
      providerPresets: [],
      favoriteModels: [],
      recentModels: [],
      profiles: [
        {
          id: "ant-main",
          name: "Anthropic 官方",
          preset: "anthropic",
          protocol: "anthropic_messages",
          baseUrl: "https://api.anthropic.com",
          maxOutputTokens: null,
          syncedModels: ["claude-sonnet-4-5"],
          customModels: [],
          supportsModelListing: true,
          apiKeyConfigured: false,
          modelOverrides: {},
          resolvedModels: {},
        },
      ],
    };
    const configuredStatus: RuntimeStatusDto = {
      ...status,
      profiles: status.profiles.map((p) => ({ ...p, apiKeyConfigured: true })),
    };
    const policy: SecurityPolicyDto = {
      defaultMode: savePolicyInput.defaultMode,
      protectedPaths: ["**/.env"],
      defaultProtectedPaths: ["**/.env"],
      workspaceTrust: {},
    };

    mock.invoke
      .mockResolvedValueOnce(status)
      .mockResolvedValueOnce(configuredStatus)
      .mockResolvedValueOnce(configuredStatus)
      .mockResolvedValueOnce(configuredStatus)
      .mockResolvedValueOnce({ models: ["claude-sonnet-4-5", "claude-opus-4-1"], resolvedModels: {} })
      .mockResolvedValueOnce(policy)
      .mockResolvedValueOnce(policy)
      .mockResolvedValueOnce({ accepted: true })
      .mockResolvedValueOnce(configuredStatus)
      .mockResolvedValueOnce(configuredStatus)
      .mockResolvedValueOnce(configuredStatus)
      .mockRejectedValueOnce({
        code: "PROVIDER_ERROR",
        message: "上游模型列表超时",
        retryable: true,
      })
      .mockRejectedValueOnce(new Error("IPC 通道断开"))
      .mockResolvedValueOnce({ model: "claude-sonnet-4-5", latencyMs: 215 })
      .mockRejectedValueOnce({
        code: "PROVIDER_ERROR",
        message: "上游拒绝请求",
        retryable: false,
      })
      .mockResolvedValueOnce(configuredStatus);

    await expect(getRuntimeStatus()).resolves.toEqual(status);
    expect(mock.invoke).toHaveBeenNthCalledWith(1, "get_runtime_status", {}, undefined);

    await expect(saveProviderProfile(saveProfileInput)).resolves.toEqual(configuredStatus);
    expect(mock.invoke).toHaveBeenNthCalledWith(
      2,
      "save_provider_profile",
      { input: saveProfileInput },
      undefined,
    );

    const setActiveInput = { profileId: "ant-main", model: "claude-sonnet-4-5" };
    await expect(setActiveModel(setActiveInput)).resolves.toEqual(configuredStatus);
    expect(mock.invoke).toHaveBeenNthCalledWith(
      3,
      "set_active_model",
      { input: setActiveInput },
      undefined,
    );

    const deleteInput = { profileId: "ant-relay" };
    await expect(deleteProviderProfile(deleteInput)).resolves.toEqual(configuredStatus);
    expect(mock.invoke).toHaveBeenNthCalledWith(
      4,
      "delete_provider_profile",
      { input: deleteInput },
      undefined,
    );

    await expect(syncProviderModels(syncInput)).resolves.toEqual({
      models: ["claude-sonnet-4-5", "claude-opus-4-1"],
      resolvedModels: {},
    });
    expect(mock.invoke).toHaveBeenNthCalledWith(
      5,
      "sync_provider_models",
      { input: syncInput },
      undefined,
    );

    await expect(getSecurityPolicy()).resolves.toEqual(policy);
    expect(mock.invoke).toHaveBeenNthCalledWith(6, "get_security_policy", {}, undefined);

    await expect(saveSecurityPolicy(savePolicyInput)).resolves.toEqual(policy);
    expect(mock.invoke).toHaveBeenNthCalledWith(
      7,
      "save_security_policy",
      { input: savePolicyInput },
      undefined,
    );

    const cancelInput = { sessionId: "sess-1", runId: "run-1" };
    await expect(cancelRun(cancelInput)).resolves.toEqual({ accepted: true });
    expect(mock.invoke).toHaveBeenNthCalledWith(8, "cancel_run", { input: cancelInput }, undefined);

    const setEffortInput = {
      effort: "xhigh" as const,
    };
    await expect(setReasoningEffort(setEffortInput)).resolves.toEqual(configuredStatus);
    expect(mock.invoke).toHaveBeenNthCalledWith(
      9,
      "set_reasoning_effort",
      { input: setEffortInput },
      undefined,
    );

    const setMaxStepsInput = { maxSteps: 30 };
    await expect(setMaxSteps(setMaxStepsInput)).resolves.toEqual(configuredStatus);
    expect(mock.invoke).toHaveBeenNthCalledWith(
      10,
      "set_max_steps",
      { input: setMaxStepsInput },
      undefined,
    );

    await expect(refreshProviderModels(refreshInput)).resolves.toEqual(configuredStatus);
    expect(mock.invoke).toHaveBeenNthCalledWith(
      11,
      "refresh_provider_models",
      { input: refreshInput },
      undefined,
    );

    await expect(refreshProviderModels(refreshInput)).rejects.toEqual({
      code: "PROVIDER_ERROR",
      message: "上游模型列表超时",
      retryable: true,
    });

    await expect(refreshProviderModels(refreshInput)).rejects.toEqual({
      code: "INTERNAL_ERROR",
      message: "IPC 通道断开",
      retryable: false,
    });

    await expect(testProviderModel(testModelInput)).resolves.toEqual({
      model: "claude-sonnet-4-5",
      latencyMs: 215,
    });
    expect(mock.invoke).toHaveBeenNthCalledWith(
      14,
      "test_provider_model",
      { input: testModelInput },
      undefined,
    );

    await expect(testProviderModel(testModelInput)).rejects.toEqual({
      code: "PROVIDER_ERROR",
      message: "上游拒绝请求",
      retryable: false,
    });

    const setFavInput = {
      profileId: "ant-main",
      model: "claude-sonnet-4-5",
      favorite: true,
    };
    await expect(setModelFavorite(setFavInput)).resolves.toEqual(configuredStatus);
    expect(mock.invoke).toHaveBeenNthCalledWith(
      16,
      "set_model_favorite",
      { input: setFavInput },
      undefined,
    );
  });

  it("sendMessage 使用 { input, onEvent }、隔离过期 runId、并在 run_finished 后重置 onmessage 为空操作", async () => {
    const mock = installTauriChannelMock();
    let capturedChannel: { toJSON: () => string; onmessage: (msg: ChatStreamEnvelope) => void } | null = null;

    mock.invoke.mockImplementation((cmd: string, args: Record<string, unknown>) => {
      if (cmd !== "send_message") return Promise.reject(new Error(`unexpected ${cmd}`));
      capturedChannel = args.onEvent as { toJSON: () => string; onmessage: (msg: ChatStreamEnvelope) => void };
      const ack: StartRunAck = { sessionId: "s-1", runId: "r-current", approvalMode: "auto_edit" };
      return Promise.resolve(ack);
    });

    const received: ChatStreamEnvelope[] = [];
    const acks: StartRunAck[] = [];

    const ack = await sendMessage(
      { sessionId: null, content: "你好" },
      {
        onAck: (value) => acks.push(value),
        onEvent: (envelope) => received.push(envelope),
      },
    );

    expect(ack).toEqual({ sessionId: "s-1", runId: "r-current", approvalMode: "auto_edit" });
    expect(acks).toEqual([{ sessionId: "s-1", runId: "r-current", approvalMode: "auto_edit" }]);
    expect(mock.invoke).toHaveBeenCalledWith(
      "send_message",
      expect.objectContaining({
        input: { sessionId: null, content: "你好" },
        onEvent: expect.any(Object),
      }),
      undefined,
    );

    expect(capturedChannel).not.toBeNull();
    const channelObj = capturedChannel as unknown as {
      toJSON: () => string;
      onmessage: (msg: ChatStreamEnvelope) => void;
    };
    const token = channelObj.toJSON();
    const activeHandler = channelObj.onmessage;

    // 不匹配当前 runId 的过期事件必须被隔离丢弃。
    mock.emitChannel(token, {
      sessionId: "s-1",
      runId: "r-stale",
      seq: 0,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "不应到达",
    });

    mock.emitChannel(token, {
      sessionId: "s-1",
      runId: "r-current",
      seq: 0,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "第一段",
    });

    mock.emitChannel(token, {
      sessionId: "s-1",
      runId: "r-current",
      seq: 1,
      type: "run_finished",
      outcome: "completed",
      usage: { inputTokens: 10, outputTokens: 5 },
      finishedAtMs: 1_733_100_030_000,
    });

    // run_finished 之后 channel.onmessage 必须已替换为空操作，后续残留事件不再触发回调。
    expect(channelObj.onmessage).not.toBe(activeHandler);
    expect(channelObj.onmessage.toString()).toMatch(/^\(\)\s*=>\s*\{\s*\}$/);

    mock.emitChannel(token, {
      sessionId: "s-1",
      runId: "r-current",
      seq: 2,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "终态后噪音",
    });

    expect(received).toHaveLength(2);
    expect(received[0]?.type).toBe("text_delta");
    expect(received[1]?.type).toBe("run_finished");
  });

  it("在 invoke 解析前抢先到达的流事件按序缓存并在 onAck 后回放", async () => {
    const mock = installTauriChannelMock();
    const order: string[] = [];

    mock.invoke.mockImplementation((_cmd: string, args: Record<string, unknown>) => {
      const channel = args.onEvent as { toJSON: () => string };
      const token = channel.toJSON();
      // 模拟后台任务抢在 invoke 返回前发送事件。
      mock.emitChannel(token, {
        sessionId: "s-early",
        runId: "r-early",
        seq: 0,
        type: "text_delta",
        stepIndex: 0,
        blockIndex: 0,
        delta: "早到增量",
      });
      mock.emitChannel(token, {
        sessionId: "s-early",
        runId: "r-stale-early",
        seq: 1,
        type: "text_delta",
        stepIndex: 0,
        blockIndex: 0,
        delta: "应过滤",
      });
      return Promise.resolve<StartRunAck>({
        sessionId: "s-early",
        runId: "r-early",
        approvalMode: "auto_edit",
      });
    });

    await sendMessage(
      { content: "早到测试" },
      {
        onAck: (ack) => order.push(`ack:${ack.runId}`),
        onEvent: (env) => order.push(`${env.type}:${env.type === "text_delta" ? env.delta : ""}`),
      },
    );

    expect(order).toEqual(["ack:r-early", "text_delta:早到增量"]);
  });

  it("invoke 同步拒登或外部 signal 中止时清理 channel.onmessage 并返回规范化 IpcError", async () => {
    const mock = installTauriChannelMock();
    let failedChannel: { onmessage: (msg: ChatStreamEnvelope) => void } | null = null;
    mock.invoke.mockImplementationOnce((_cmd: string, args: Record<string, unknown>) => {
      failedChannel = args.onEvent as { onmessage: (msg: ChatStreamEnvelope) => void };
      return Promise.reject({
        code: "MISSING_API_KEY",
        message: "未配置 Anthropic API Key",
        retryable: false,
      });
    });

    await expect(
      sendMessage({ content: "你好" }, { onEvent: vi.fn() }),
    ).rejects.toEqual({
      code: "MISSING_API_KEY",
      message: "未配置 Anthropic API Key",
      retryable: false,
    });
    expect(failedChannel).not.toBeNull();
    expect(
      (failedChannel as unknown as { onmessage: () => void }).onmessage.toString(),
    ).toMatch(/^\(\)\s*=>\s*\{\s*\}$/);

    // 测试 AbortSignal 主动隔离（如点击新建会话）。
    const controller = new AbortController();
    const received: ChatStreamEnvelope[] = [];
    let abortedChannel: { toJSON: () => string; onmessage: () => void } | null = null;
    mock.invoke.mockImplementationOnce((_cmd: string, args: Record<string, unknown>) => {
      abortedChannel = args.onEvent as { toJSON: () => string; onmessage: () => void };
      return Promise.resolve<StartRunAck>({
        sessionId: "s-2",
        runId: "r-2",
        approvalMode: "auto_edit",
      });
    });

    await sendMessage(
      { content: "第二句" },
      { onEvent: (env) => received.push(env), signal: controller.signal },
    );
    controller.abort();

    const ch = abortedChannel as unknown as { toJSON: () => string; onmessage: () => void };
    mock.emitChannel(ch.toJSON(), {
      sessionId: "s-2",
      runId: "r-2",
      seq: 0,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "切新会话后不应进入",
    });

    expect(received).toHaveLength(0);
    expect(ch.onmessage.toString()).toMatch(/^\(\)\s*=>\s*\{\s*\}$/);
  });

  it("invoke 尚未返回期间触发 signal 中止时跳过 onAck/事件并仍返回 ack 供上层取消孤儿运行", async () => {
    const mock = installTauriChannelMock();
    let resolveInvoke: (ack: StartRunAck) => void = () => undefined;
    let pendingChannel: { toJSON: () => string; onmessage: () => void } | null = null;

    mock.invoke.mockImplementationOnce((_cmd: string, args: Record<string, unknown>) => {
      pendingChannel = args.onEvent as { toJSON: () => string; onmessage: () => void };
      return new Promise<StartRunAck>((resolve) => {
        resolveInvoke = resolve;
      });
    });

    const controller = new AbortController();
    const onAck = vi.fn();
    const onEvent = vi.fn();
    const promise = sendMessage(
      { sessionId: null, content: "未决期中止" },
      { onAck, onEvent, signal: controller.signal },
    );

    const ch = pendingChannel as unknown as { toJSON: () => string; onmessage: () => void };
    mock.emitChannel(ch.toJSON(), {
      sessionId: "s-pending",
      runId: "r-pending",
      seq: 0,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "中止前早到事件",
    });

    controller.abort();
    expect(ch.onmessage.toString()).toMatch(/^\(\)\s*=>\s*\{\s*\}$/);

    resolveInvoke({ sessionId: "s-pending", runId: "r-pending", approvalMode: "auto_edit" });
    await expect(promise).resolves.toEqual({
      sessionId: "s-pending",
      runId: "r-pending",
      approvalMode: "auto_edit",
    });
    expect(onAck).not.toHaveBeenCalled();
    expect(onEvent).not.toHaveBeenCalled();
  });

  it("normalizeIpcError 保留结构化 IpcError 并兜底未知错误形态", () => {
    const structured = { code: "PROVIDER_ERROR", message: "上游超时", retryable: true } as const;
    expect(isIpcError(structured)).toBe(true);
    expect(normalizeIpcError(structured)).toEqual(structured);

    expect(isIpcError({ code: "UNKNOWN", message: "x", retryable: false })).toBe(false);
    expect(normalizeIpcError(new Error("网络断开"))).toEqual({
      code: "INTERNAL_ERROR",
      message: "网络断开",
      retryable: false,
    });
    expect(normalizeIpcError("权限拒绝")).toEqual({
      code: "INTERNAL_ERROR",
      message: "权限拒绝",
      retryable: false,
    });
  });

  it("严格按 ADR-0011 键名调用 list_sessions、get_session_detail、rename_session 与 delete_session 并规范化错误", async () => {
    const mock = installTauriChannelMock();
    const summary: SessionSummaryDto = {
      id: "sess-1",
      title: "初始标题",
      model: "claude-sonnet-4-5",
      approvalMode: "auto_edit",
      createdAtMs: 1000,
      updatedAtMs: 2000,
      isActive: false,
    };
    const detail: SessionDetailDto = {
      session: summary,
      messages: [
        { id: "m-1", role: "user", content: "你好", createdAtMs: 1000 },
        { id: "m-2", role: "assistant", content: "你好！", createdAtMs: 1500, status: "completed" },
      ],
      isActive: false,
      compactions: [],
    };
    const renamed: SessionSummaryDto = { ...summary, title: "重命名后标题" };

    mock.invoke
      .mockResolvedValueOnce([summary])
      .mockResolvedValueOnce(detail)
      .mockResolvedValueOnce(renamed)
      .mockResolvedValueOnce({ deleted: true })
      .mockRejectedValueOnce({
        code: "RUN_ALREADY_ACTIVE",
        message: "会话正在生成中，无法删除",
        retryable: false,
      })
      .mockRejectedValueOnce({
        code: "INVALID_INPUT",
        message: "会话标题不能为空",
        retryable: false,
      });

    await expect(listSessions()).resolves.toEqual([summary]);
    expect(mock.invoke).toHaveBeenNthCalledWith(1, "list_sessions", {}, undefined);

    await expect(getSessionDetail({ sessionId: "sess-1" })).resolves.toEqual(detail);
    expect(mock.invoke).toHaveBeenNthCalledWith(
      2,
      "get_session_detail",
      { input: { sessionId: "sess-1" } },
      undefined,
    );

    await expect(renameSession({ sessionId: "sess-1", title: "重命名后标题" })).resolves.toEqual(renamed);
    expect(mock.invoke).toHaveBeenNthCalledWith(
      3,
      "rename_session",
      { input: { sessionId: "sess-1", title: "重命名后标题" } },
      undefined,
    );

    await expect(deleteSession({ sessionId: "sess-1" })).resolves.toEqual({ deleted: true });
    expect(mock.invoke).toHaveBeenNthCalledWith(
      4,
      "delete_session",
      { input: { sessionId: "sess-1" } },
      undefined,
    );

    await expect(deleteSession({ sessionId: "sess-1" })).rejects.toEqual({
      code: "RUN_ALREADY_ACTIVE",
      message: "会话正在生成中，无法删除",
      retryable: false,
    });

    await expect(renameSession({ sessionId: "sess-1", title: "   " })).rejects.toEqual({
      code: "INVALID_INPUT",
      message: "会话标题不能为空",
      retryable: false,
    });
  });

  it("严格按 ADR-0012 调用 set_session_workspace、resolve_approval 与 dialog:open，并在浏览器预览态零调用", async () => {
    // 浏览器预览态（未注入 Tauri 运行时）：pickWorkspaceDirectory 返回 null，其余写命令直接拒绝。
    await expect(pickWorkspaceDirectory()).resolves.toBeNull();
    await expect(
      setSessionWorkspace({ sessionId: "sess-1", workspaceRoot: "C:\\work\\repo" }),
    ).rejects.toMatchObject({ code: "INTERNAL_ERROR" });
    await expect(
      resolveApproval({
        sessionId: "sess-1",
        runId: "run-1",
        toolUseId: "tu-1",
        decision: { kind: "approve_once" },
      }),
    ).rejects.toMatchObject({ code: "INTERNAL_ERROR" });

    // 桌面态：验证命令名、入参形态与 INVALID_WORKSPACE 识别。
    const mock = installTauriChannelMock();
    const updated: SessionSummaryDto = {
      id: "sess-1",
      title: "会话",
      workspaceRoot: "C:\\work\\repo",
      approvalMode: "auto_edit",
      createdAtMs: 1000,
      updatedAtMs: 2000,
      isActive: false,
    };
    mock.invoke
      .mockResolvedValueOnce("C:\\work\\repo")
      .mockResolvedValueOnce(updated)
      .mockResolvedValueOnce({ resolved: true })
      .mockRejectedValueOnce({
        code: "INVALID_WORKSPACE",
        message: "目录不存在",
        retryable: false,
      });

    await expect(pickWorkspaceDirectory()).resolves.toBe("C:\\work\\repo");
    expect(mock.invoke).toHaveBeenNthCalledWith(
      1,
      "plugin:dialog|open",
      { options: { directory: true, multiple: false, title: "选择会话工作区目录" } },
      undefined,
    );

    await expect(
      setSessionWorkspace({ sessionId: "sess-1", workspaceRoot: "C:\\work\\repo" }),
    ).resolves.toEqual(updated);
    expect(mock.invoke).toHaveBeenNthCalledWith(
      2,
      "set_session_workspace",
      { input: { sessionId: "sess-1", workspaceRoot: "C:\\work\\repo" } },
      undefined,
    );

    await expect(
      resolveApproval({
        sessionId: "sess-1",
        runId: "run-1",
        toolUseId: "tu-1",
        decision: { kind: "approve_and_remember", optionId: "tool:mcp_docs", scope: "session" },
      }),
    ).resolves.toEqual({ resolved: true });
    expect(mock.invoke).toHaveBeenNthCalledWith(
      3,
      "resolve_approval",
      {
        input: {
          sessionId: "sess-1",
          runId: "run-1",
          toolUseId: "tu-1",
          decision: { kind: "approve_and_remember", optionId: "tool:mcp_docs", scope: "session" },
        },
      },
      undefined,
    );

    await expect(
      setSessionWorkspace({ sessionId: "sess-1", workspaceRoot: "C:\\missing" }),
    ).rejects.toEqual({
      code: "INVALID_WORKSPACE",
      message: "目录不存在",
      retryable: false,
    });
  });

  it("严格按 ADR-0022 调用 get_terminal_shells 与 set_terminal_shell，并在浏览器预览态零调用", async () => {
    await expect(getTerminalShells()).rejects.toMatchObject({ code: "INTERNAL_ERROR" });
    await expect(setTerminalShell({ shell: "gitBash" })).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });

    const mock = installTauriChannelMock();
    const shells: TerminalShellsDto = {
      selected: null,
      effective: {
        id: "pwsh",
        label: "PowerShell 7",
        syntax: "powerShell",
        available: true,
        path: "C:\\Program Files\\PowerShell\\7\\pwsh.exe",
      },
      selectedUnavailable: false,
      options: [
        {
          id: "pwsh",
          label: "PowerShell 7",
          syntax: "powerShell",
          available: true,
          path: "C:\\Program Files\\PowerShell\\7\\pwsh.exe",
        },
        {
          id: "windowsPowerShell",
          label: "Windows PowerShell 5.1",
          syntax: "powerShell",
          available: true,
          path: "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe",
        },
        {
          id: "gitBash",
          label: "Git Bash",
          syntax: "posix",
          available: true,
          path: "C:\\Program Files\\Git\\bin\\bash.exe",
        },
      ],
    };
    const updatedShells: TerminalShellsDto = {
      ...shells,
      selected: "gitBash",
      effective: shells.options[2] ?? null,
    };

    mock.invoke
      .mockResolvedValueOnce(shells)
      .mockResolvedValueOnce(updatedShells)
      .mockResolvedValueOnce(shells)
      .mockRejectedValueOnce({
        code: "INVALID_INPUT",
        message: "当前系统未检测到可用的「Git Bash」",
        retryable: false,
      });

    await expect(getTerminalShells()).resolves.toEqual(shells);
    expect(mock.invoke).toHaveBeenNthCalledWith(1, "get_terminal_shells", {}, undefined);

    await expect(setTerminalShell({ shell: "gitBash" })).resolves.toEqual(updatedShells);
    expect(mock.invoke).toHaveBeenNthCalledWith(
      2,
      "set_terminal_shell",
      { input: { shell: "gitBash" } },
      undefined,
    );

    await expect(setTerminalShell({ shell: null })).resolves.toEqual(shells);
    expect(mock.invoke).toHaveBeenNthCalledWith(
      3,
      "set_terminal_shell",
      { input: { shell: null } },
      undefined,
    );

    await expect(setTerminalShell({ shell: "gitBash" })).rejects.toEqual({
      code: "INVALID_INPUT",
      message: "当前系统未检测到可用的「Git Bash」",
      retryable: false,
    });
  });

  it("严格按 ADR-0023 键名调用 preview_rewind 与 rewind_session，并在浏览器预览态拦截", async () => {
    const input = { sessionId: "sess-1", messageId: "sess-1:msg:0" };
    await expect(previewRewind(input)).rejects.toMatchObject({ code: "INTERNAL_ERROR" });
    await expect(rewindSession(input)).rejects.toMatchObject({ code: "INTERNAL_ERROR" });

    const mock = installTauriChannelMock();
    const preview = {
      sessionId: "sess-1",
      messageId: "sess-1:msg:0",
      targetContent: "原问题",
      removedUserTurns: 1,
      subsequentUserTurns: 0,
      affectedFiles: [],
      hasTerminalExec: false,
    };
    const result = {
      detail: {
        session: {
          id: "sess-1",
          title: "测试",
          createdAtMs: 1000,
          updatedAtMs: 1000,
          isActive: false,
        },
        messages: [],
        isActive: false,
        compactions: [],
      },
      restoredPrompt: "原问题",
      restoredFileCount: 0,
      deletedFileCount: 0,
      skippedUnrestorableCount: 0,
    };

    mock.invoke
      .mockResolvedValueOnce(preview)
      .mockResolvedValueOnce(result)
      .mockRejectedValueOnce({
        code: "RUN_ALREADY_ACTIVE",
        message: "会话正在生成中",
        retryable: false,
      });

    await expect(previewRewind(input)).resolves.toEqual(preview);
    expect(mock.invoke).toHaveBeenNthCalledWith(1, "preview_rewind", { input }, undefined);

    await expect(rewindSession(input)).resolves.toEqual(result);
    expect(mock.invoke).toHaveBeenNthCalledWith(2, "rewind_session", { input }, undefined);

    await expect(rewindSession(input)).rejects.toEqual({
      code: "RUN_ALREADY_ACTIVE",
      message: "会话正在生成中",
      retryable: false,
    });
  });

  it("compactSession 与 setCompactionSettings 在浏览器预览态拦截且在桌面端按规范化入参与返回透传", async () => {
    const compactInput: CompactSessionInput = {
      sessionId: "sess-1",
      focus: "保留契约边界",
    };
    const settingsInput: SetCompactionSettingsInput = {
      autoCompactEnabled: false,
      autoCompactThresholdPercent: 70,
    };

    // 非桌面运行时守卫必须拦截且零调用
    const previewSpy = vi.fn();
    (window as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = { invoke: previewSpy };
    await expect(compactSession(compactInput)).rejects.toMatchObject({ code: "INTERNAL_ERROR" });
    await expect(setCompactionSettings(settingsInput)).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });
    expect(previewSpy).not.toHaveBeenCalled();

    const mock = installTauriChannelMock();
    const compactResult: CompactSessionResultDto = {
      status: "compacted",
      detail: {
        session: {
          id: "sess-1",
          title: "压缩会话",
          approvalMode: "auto_edit",
          createdAtMs: 1000,
          updatedAtMs: 2000,
          isActive: false,
        },
        messages: [],
        isActive: false,
        compactions: [],
      },
    };
    const updatedStatus: RuntimeStatusDto = {
      platform: "windows",
      activeProfileId: null,
      activeModel: null,
      reasoningEffort: null,
      supportedReasoningEfforts: ["low", "medium", "high", "xhigh", "max"],
      maxSteps: null,
      autoCompactEnabled: false,
      autoCompactThresholdPercent: 70,
      attachmentRetentionDays: 30,
      profiles: [],
      providerPresets: [],
      favoriteModels: [],
      recentModels: [],
    };

    mock.invoke
      .mockResolvedValueOnce(compactResult)
      .mockResolvedValueOnce(updatedStatus)
      .mockRejectedValueOnce({
        code: "INVALID_INPUT",
        message: "自动压缩阈值须在 50 到 85 之间",
        retryable: false,
      });

    await expect(compactSession(compactInput)).resolves.toEqual(compactResult);
    expect(mock.invoke).toHaveBeenNthCalledWith(
      1,
      "compact_session",
      { input: compactInput },
      undefined,
    );

    await expect(setCompactionSettings(settingsInput)).resolves.toEqual(updatedStatus);
    expect(mock.invoke).toHaveBeenNthCalledWith(
      2,
      "set_compaction_settings",
      { input: settingsInput },
      undefined,
    );

    await expect(
      setCompactionSettings({ autoCompactEnabled: true, autoCompactThresholdPercent: 49 }),
    ).rejects.toEqual({
      code: "INVALID_INPUT",
      message: "自动压缩阈值须在 50 到 85 之间",
      retryable: false,
    });
  });

  it("sendMessage 按单调 seq 水位线丢弃重复与倒退乱序事件（含早到缓冲期），过期 runId 大 seq 不污染水位线", async () => {
    const mock = installTauriChannelMock();
    let capturedToken = "";

    mock.invoke.mockImplementationOnce((_cmd: string, args: Record<string, unknown>) => {
      const channel = args.onEvent as { toJSON: () => string };
      capturedToken = channel.toJSON();
      // 早到缓冲期：过期 runId 带更大 seq、目标 runId 的正常与重复 seq。
      mock.emitChannel(capturedToken, {
        sessionId: "s-seq",
        runId: "r-stale-high",
        seq: 99,
        type: "text_delta",
        stepIndex: 0,
        blockIndex: 0,
        delta: "过期运行高序号",
      });
      mock.emitChannel(capturedToken, {
        sessionId: "s-seq",
        runId: "r-seq",
        seq: 0,
        type: "text_delta",
        stepIndex: 0,
        blockIndex: 0,
        delta: "A",
      });
      mock.emitChannel(capturedToken, {
        sessionId: "s-seq",
        runId: "r-seq",
        seq: 0,
        type: "text_delta",
        stepIndex: 0,
        blockIndex: 0,
        delta: "A-dup",
      });
      return Promise.resolve<StartRunAck>({
        sessionId: "s-seq",
        runId: "r-seq",
        approvalMode: "auto_edit",
      });
    });

    const received: ChatStreamEnvelope[] = [];
    await sendMessage(
      { sessionId: "s-seq", content: "seq 去重测试" },
      { onEvent: (env) => received.push(env) },
    );

    // 实时投递：先来 seq=2，再乱序来 seq=1 与重复 seq=2，最后递增 seq=3 与终态 seq=4。
    mock.emitChannel(capturedToken, {
      sessionId: "s-seq",
      runId: "r-seq",
      seq: 2,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "B",
    });
    mock.emitChannel(capturedToken, {
      sessionId: "s-seq",
      runId: "r-seq",
      seq: 1,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "stale-out-of-order",
    });
    mock.emitChannel(capturedToken, {
      sessionId: "s-seq",
      runId: "r-seq",
      seq: 2,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "B-dup",
    });
    mock.emitChannel(capturedToken, {
      sessionId: "s-seq",
      runId: "r-seq",
      seq: 3,
      type: "text_delta",
      stepIndex: 0,
      blockIndex: 0,
      delta: "C",
    });
    mock.emitChannel(capturedToken, {
      sessionId: "s-seq",
      runId: "r-seq",
      seq: 4,
      type: "run_finished",
      outcome: "completed",
      usage: { inputTokens: 1, outputTokens: 3 },
      finishedAtMs: 1_733_100_050_000,
    });

    expect(received.map((item) => [item.seq, item.type])).toEqual([
      [0, "text_delta"],
      [2, "text_delta"],
      [3, "text_delta"],
      [4, "run_finished"],
    ]);
    const joinedText = received
      .filter((item): item is Extract<ChatStreamEnvelope, { type: "text_delta" }> => item.type === "text_delta")
      .map((item) => item.delta)
      .join("");
    expect(joinedText).toBe("ABC");
  });
});
