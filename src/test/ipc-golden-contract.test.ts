import { afterEach, describe, expect, it, vi } from "vitest";

import { applyStepEvent, buildTimelineRows } from "@/features/chat/trace-steps";
import {
  deleteProviderProfile,
  deleteSession,
  getRuntimeStatus,
  getSecurityPolicy,
  getSessionDetail,
  getTerminalShells,
  isIpcError,
  listSessions,
  pickWorkspaceDirectory,
  previewRewind,
  refreshProviderModels,
  renameSession,
  resolveApproval,
  rewindSession,
  saveProviderProfile,
  saveSecurityPolicy,
  setActiveModel,
  setMaxSteps,
  setModelFavorite,
  setReasoningEffort,
  setSessionWorkspace,
  setTerminalShell,
  syncProviderModels,
  testProviderModel,
} from "@/services/chat";
import type {
  ChatStreamEnvelope,
  DeleteSessionAck,
  RenameSessionInput,
  ResolveApprovalAck,
  ResolveApprovalInput,
  RewindPreviewDto,
  RewindSessionInput,
  RewindSessionResultDto,
  SessionDetailDto,
  SessionIdInput,
  SessionSummaryDto,
  SetSessionWorkspaceInput,
  TraceStepDto,
  TraceToolCallDto,
} from "@/types/ipc-chat";
import type { SaveSecurityPolicyInput, SecurityPolicyDto } from "@/types/ipc-policy";
import type { SetTerminalShellInput, TerminalShellsDto } from "@/types/ipc-terminal";
import type {
  DeleteProviderProfileInput,
  RefreshProviderModelsInput,
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SetActiveModelInput,
  SetMaxStepsInput,
  SetModelFavoriteInput,
  SetReasoningEffortInput,
  SyncProviderModelsInput,
  SyncProviderModelsResult,
  TestProviderModelInput,
  TestProviderModelResult,
} from "@/types/ipc-provider";
import type { TimelineStep } from "@/types/ui-chat";

import GOLDEN from "./fixtures/session-ipc-golden.json";

interface TauriTestWindow extends Window {
  isTauri?: boolean;
  __TAURI_INTERNALS__?: {
    invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    metadata: {
      currentWindow: { label: string };
      currentWebview: { label: string; windowLabel: string };
    };
  };
}

afterEach(() => {
  const win = window as TauriTestWindow;
  delete win.isTauri;
  delete win.__TAURI_INTERNALS__;
});

describe("双端黄金 DTO 契约对齐（共享 src/test/fixtures/session-ipc-golden.json）", () => {
  it("前端服务层按黄金 JSON 精确往返解析 4 个会话管理命令", async () => {
    const invoke = vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
      switch (cmd) {
        case "list_sessions":
          return [GOLDEN.sessionSummary, GOLDEN.sessionSummaryWithoutModel];
        case "get_session_detail":
          expect(args).toEqual({ input: GOLDEN.sessionIdInput });
          return GOLDEN.sessionDetail;
        case "rename_session":
          expect(args).toEqual({ input: GOLDEN.renameSessionInput });
          return GOLDEN.sessionSummary;
        case "delete_session":
          expect(args).toEqual({ input: GOLDEN.sessionIdInput });
          return GOLDEN.deleteSessionAck;
        default:
          throw new Error(`未预期命令: ${cmd}`);
      }
    });

    const win = window as TauriTestWindow;
    win.isTauri = true;
    win.__TAURI_INTERNALS__ = {
      invoke,
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main", windowLabel: "main" },
      },
    };

    const list: SessionSummaryDto[] = await listSessions();
    expect(list).toHaveLength(2);
    expect(list[0]).toEqual(GOLDEN.sessionSummary);
    expect(list[1]).toEqual(GOLDEN.sessionSummaryWithoutModel);
    expect("model" in (list[1] ?? {})).toBe(false);

    const sidInput: SessionIdInput = GOLDEN.sessionIdInput;
    const detail: SessionDetailDto = await getSessionDetail(sidInput);
    expect(detail).toEqual(GOLDEN.sessionDetail);
    expect(detail.messages).toHaveLength(2);
    expect(detail.messages[0]?.role).toBe("user");
    expect("status" in (detail.messages[0] ?? {})).toBe(false);
    expect(detail.messages[1]?.role).toBe("assistant");
    expect(detail.messages[1]?.status).toBe("completed");
    expect(JSON.stringify(detail)).not.toMatch(/"role":"tool"|opaque/);

    const renameInput: RenameSessionInput = GOLDEN.renameSessionInput;
    const renamed: SessionSummaryDto = await renameSession(renameInput);
    expect(renamed).toEqual(GOLDEN.sessionSummary);

    const ack: DeleteSessionAck = await deleteSession(sidInput);
    expect(ack).toEqual(GOLDEN.deleteSessionAck);
  });

  it("带步骤时间轴的会话详情按 Rust 生成的黄金 JSON 解析，字段名与枚举精确对齐且无密文残留", async () => {
    const invoke = vi.fn(async (cmd: string) => {
      if (cmd !== "get_session_detail") throw new Error(`未预期命令: ${cmd}`);
      return GOLDEN.sessionDetailWithSteps;
    });
    const win = window as TauriTestWindow;
    win.isTauri = true;
    win.__TAURI_INTERNALS__ = {
      invoke,
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main", windowLabel: "main" },
      },
    };

    const detail: SessionDetailDto = await getSessionDetail({ sessionId: "sess-golden-3" });
    expect(detail).toEqual(GOLDEN.sessionDetailWithSteps);
    expect(detail.messages.map((m) => [m.role, m.status ?? null])).toEqual([
      ["user", null],
      ["assistant", "completed"],
      ["user", null],
      ["assistant", "failed"],
      ["user", null],
      ["assistant", "cancelled"],
    ]);
    expect("steps" in (detail.messages[0] ?? {})).toBe(false);
    expect("usage" in (detail.messages[0] ?? {})).toBe(false);

    const assistant = detail.messages[1];
    expect(assistant?.content).toBe("先检查 README 与环境。\n\n已完成工具读取。\n\n配置正常");
    expect(assistant?.usage).toEqual({ inputTokens: 250, outputTokens: 50 });
    const steps: TraceStepDto[] = assistant?.steps ?? [];
    expect(steps.map((s) => [s.id, s.stepIndex, s.status, s.stopReason?.kind])).toEqual([
      ["run-g:step:0", 0, "completed", "tool_use"],
      ["run-g:step:1", 1, "completed", "end_turn"],
    ]);
    expect(steps[0]?.hasRedactedThinking).toBe(true);
    expect(steps[0]?.firstTokenMs).toBe(320);
    expect(steps[0]?.modelDurationMs).toBe(1420);
    expect(steps[0]?.text).toBe("先检查 README 与环境。\n\n已完成工具读取。");
    const calls: TraceToolCallDto[] = steps[0]?.toolCalls ?? [];
    expect(calls.map((c) => [c.toolUseId, c.status, c.output?.isError])).toEqual([
      ["tu-1", "completed", false],
      ["tu-2", "error", true],
    ]);
    expect(calls[1]?.arguments).toMatchObject({ api_key: "[REDACTED]" });
    expect(steps[1]?.firstTokenMs).toBe(250);
    expect(steps[1]?.modelDurationMs).toBe(780);
    expect(steps[1]?.text).toBe("配置正常");
    expect(steps[1]?.toolCalls).toEqual([]);

    const failedStep = detail.messages[3]?.steps?.[0];
    expect(failedStep?.status).toBe("failed");
    expect("text" in (failedStep ?? {})).toBe(false);
    expect("firstTokenMs" in (failedStep ?? {})).toBe(false);
    expect(failedStep?.modelDurationMs).toBe(50);
    expect(failedStep?.error).toContain("[REDACTED]");
    expect(buildTimelineRows(detail.messages[3]?.steps ?? []).map((row) => row.kind)).toEqual([
      "model",
      "abnormal",
    ]);

    // 执行中被停止的工具：status 为 cancelled，与出参 isError（仍为 true）无关；由它承接中止，不另补中止行。
    const cancelledStep = detail.messages[5]?.steps?.[0];
    expect(cancelledStep?.status).toBe("cancelled");
    expect("text" in (cancelledStep ?? {})).toBe(false);
    expect(cancelledStep?.firstTokenMs).toBe(110);
    expect(cancelledStep?.modelDurationMs).toBe(150);
    const cancelledCall: TraceToolCallDto | undefined = cancelledStep?.toolCalls[0];
    expect(cancelledCall).toMatchObject({ toolUseId: "tu-3", status: "cancelled", durationMs: 250 });
    expect(cancelledCall?.output?.isError).toBe(true);
    expect(buildTimelineRows(detail.messages[5]?.steps ?? []).map((row) => row.kind)).toEqual(["tool"]);

    const raw = JSON.stringify(detail);
    expect(raw).not.toMatch(/"role":"tool"|opaque|payload|item_id|signature/);
    expect(raw).not.toMatch(/sk-ant-|ghp_/);
  });

  it("Rust 生成的流事件黄金样本可被实时归并为与历史同构的步骤，脱敏占位原样保留", () => {
    const envelopes = GOLDEN.streamEvents as unknown as ChatStreamEnvelope[];
    expect(envelopes.map((e) => e.type)).toEqual([
      "step_started",
      "model_progress",
      "redacted_thinking",
      "model_progress",
      "model_finished",
      "tool_call_started",
      "tool_output_delta",
      "tool_output_delta",
      "tool_output_delta",
      "tool_call_finished",
      "step_finished",
    ]);
    for (const envelope of envelopes) {
      expect(Object.keys(envelope)).toEqual(expect.arrayContaining(["sessionId", "runId", "seq", "stepIndex"]));
    }

    // 流首 MessageStart 投影的 model_progress 仅携带输入与缓存用量，绝不虚构 outputTokens。
    const afterStartProgress = envelopes
      .slice(0, 2)
      .reduce<TimelineStep[]>((acc, envelope) => applyStepEvent(acc, envelope.runId, envelope, 1000), []);
    expect(afterStartProgress[0]).toMatchObject({
      id: "r1:step:0",
      status: "running",
      model: "claude-sonnet-4-5-20250929",
      liveUsage: { inputTokens: 12, cacheReadTokens: 4, cacheCreationTokens: 2 },
    });
    expect("outputTokens" in (afterStartProgress[0]?.liveUsage ?? {})).toBe(false);

    // 独立首字 model_progress 黄金样本精确锁定 firstTokenMs 且不污染 liveUsage。
    const firstTokenEnvelope = GOLDEN.modelProgressFirstToken as unknown as ChatStreamEnvelope;
    const afterFirstToken = applyStepEvent(afterStartProgress, firstTokenEnvelope.runId, firstTokenEnvelope, 1240);
    expect(afterFirstToken[0]?.firstTokenMs).toBe(240);
    expect(afterFirstToken[0]?.liveUsage).toEqual({
      inputTokens: 12,
      cacheReadTokens: 4,
      cacheCreationTokens: 2,
    });

    // MessageDelta 投影的 model_progress 非破坏性合入 outputTokens。
    const afterDeltaProgress = envelopes
      .slice(0, 4)
      .reduce<TimelineStep[]>((acc, envelope) => applyStepEvent(acc, envelope.runId, envelope, 1500), []);
    expect(afterDeltaProgress[0]?.liveUsage).toEqual({
      inputTokens: 12,
      cacheReadTokens: 4,
      cacheCreationTokens: 2,
      outputTokens: 34,
    });

    // model_finished 到达后（尚未进入 tool_call_finished / step_finished）即已更新上游快照模型与计时指标，并清空 liveUsage。
    const afterModelSteps = envelopes
      .slice(0, 5)
      .reduce<TimelineStep[]>((acc, envelope) => applyStepEvent(acc, envelope.runId, envelope, 2000), []);
    expect(afterModelSteps[0]).toMatchObject({
      id: "r1:step:0",
      status: "running",
      model: "claude-sonnet-4-5-20250929",
      firstTokenMs: 240,
      modelDurationMs: 1180,
      usage: { inputTokens: 12, outputTokens: 34 },
      stopReason: { kind: "other", value: "custom [REDACTED]" },
    });
    expect("liveUsage" in (afterModelSteps[0] ?? {})).toBe(false);

    const deltas = envelopes.filter((e) => e.type === "tool_output_delta");
    expect(deltas).toHaveLength(3);
    expect(deltas.map((d) => [d.toolUseId, d.channel, d.text])).toEqual([
      ["tu-1", "stdout", "running 2 tests\n"],
      ["tu-1", "stderr", "export API_KEY=[REDACTED]\n"],
      ["tu-1", "stdout", "[REDACTED]\n"],
    ]);

    // tool_call_finished 之前：增量依次归并进视图层 liveOutput，脱敏文本完整保留。
    const midSteps = envelopes
      .slice(0, 9)
      .reduce<TimelineStep[]>((acc, envelope) => applyStepEvent(acc, envelope.runId, envelope, 2500), []);
    expect(midSteps[0]?.toolCalls[0]?.liveOutput).toEqual({
      text: "running 2 tests\nexport API_KEY=[REDACTED]\n[REDACTED]\n",
      truncated: false,
    });

    const steps = envelopes.reduce<TimelineStep[]>(
      (acc, envelope) => applyStepEvent(acc, envelope.runId, envelope, 3000),
      [],
    );
    expect(steps).toHaveLength(1);
    const step = steps[0];
    expect(step).toMatchObject({
      id: "r1:step:0",
      status: "completed",
      hasRedactedThinking: true,
      durationMs: 1234,
      firstTokenMs: 240,
      modelDurationMs: 1180,
      usage: { inputTokens: 12, outputTokens: 34 },
      stopReason: { kind: "other", value: "custom" },
      model: "claude-sonnet-4-5-20250929",
    });
    expect("liveUsage" in (step ?? {})).toBe(false);
    expect("startedAtMs" in (step ?? {})).toBe(false);
    const call = step?.toolCalls[0];
    expect(call).toMatchObject({ toolUseId: "tu-1", toolName: "read_file", status: "error", durationMs: 42 });
    expect("liveOutput" in (call ?? {})).toBe(false);
    expect("startedAtMs" in (call ?? {})).toBe(false);
    expect(call?.arguments).toMatchObject({ api_key: "[REDACTED]", path: "README.md" });
    expect(call?.output?.content[1]).toMatchObject({ type: "image", source: { type: "url" } });

    const raw = JSON.stringify([envelopes, firstTokenEnvelope]);
    expect(raw).not.toMatch(/opaque|payload|item_id|signature|"data"|responseId|response_id/);
    expect(raw).not.toMatch(/sk-ant-|ghp_|hunter2|MIIE_GOLDEN_PEM/);
  });

  it("工作区绑定、审批恢复 DTO、INVALID_WORKSPACE、预览守卫与 approval_* 流事件与黄金样本一致", async () => {
    // 无桌面运行时预览守卫：不触发任何 Tauri IPC，目录选择直接返回 null，写操作抛结构化错误。
    expect(await pickWorkspaceDirectory()).toBeNull();
    await expect(
      setSessionWorkspace({ sessionId: "s1", workspaceRoot: "/repo" }),
    ).rejects.toMatchObject({ code: "INTERNAL_ERROR" });
    await expect(
      resolveApproval({ sessionId: "s1", runId: "r1", toolUseId: "tu-1", decision: "once" }),
    ).rejects.toMatchObject({ code: "INTERNAL_ERROR" });

    const invoke = vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
      switch (cmd) {
        case "set_session_workspace":
          expect(args).toEqual({ input: GOLDEN.setSessionWorkspaceInput });
          return GOLDEN.sessionSummaryWithWorkspace;
        case "resolve_approval":
          expect(args).toEqual({ input: GOLDEN.resolveApprovalInput });
          return GOLDEN.resolveApprovalAck;
        default:
          throw new Error(`未预期命令: ${cmd}`);
      }
    });
    const win = window as TauriTestWindow;
    win.isTauri = true;
    win.__TAURI_INTERNALS__ = {
      invoke,
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main", windowLabel: "main" },
      },
    };

    const wsInput: SetSessionWorkspaceInput = GOLDEN.setSessionWorkspaceInput;
    const updated: SessionSummaryDto = await setSessionWorkspace(wsInput);
    expect(updated).toEqual(GOLDEN.sessionSummaryWithWorkspace);
    expect(updated.workspaceRoot).toBe("/repo/zach-agent");

    const approveInput: ResolveApprovalInput = GOLDEN.resolveApprovalInput as ResolveApprovalInput;
    const ack: ResolveApprovalAck = await resolveApproval(approveInput);
    expect(ack).toEqual(GOLDEN.resolveApprovalAck);

    expect(isIpcError(GOLDEN.invalidWorkspaceError)).toBe(true);
    expect(GOLDEN.invalidWorkspaceError.code).toBe("INVALID_WORKSPACE");

    const approvalEvents = GOLDEN.approvalStreamEvents as unknown as ChatStreamEnvelope[];
    expect(approvalEvents.map((e) => e.type)).toEqual(["approval_requested", "approval_resolved"]);
    const rawApproval = JSON.stringify(approvalEvents);
    expect(rawApproval).toContain("[REDACTED]");
    expect(rawApproval).not.toMatch(/sk-ant-|ghp_/);
    // 审批事件不破坏时间轴步骤归并。
    expect(
      approvalEvents.reduce<TraceStepDto[]>((acc, env) => applyStepEvent(acc, env.runId, env), []),
    ).toEqual([]);
  });

  it("多 Profile 配置、推理强度、步数上限、模型同步与持久化安全策略 DTO 及预览守卫与 ADR-0013/0014 黄金样本逐字段对齐", async () => {
    const saveProfileSample = GOLDEN.saveProviderProfileInput as SaveProviderProfileInput;
    const deleteProfileSample: DeleteProviderProfileInput = GOLDEN.deleteProviderProfileInput;
    const setActiveSample: SetActiveModelInput = GOLDEN.setActiveModelInput;
    const setEffortSample = GOLDEN.setReasoningEffortInput as SetReasoningEffortInput;
    const setEffortClearSample = GOLDEN.setReasoningEffortClearInput as SetReasoningEffortInput;
    const setFavSample: SetModelFavoriteInput = GOLDEN.setModelFavoriteInput;
    const setFavRemoveSample: SetModelFavoriteInput = GOLDEN.setModelFavoriteRemoveInput;
    const setMaxStepsSample: SetMaxStepsInput = GOLDEN.setMaxStepsInput;
    const setMaxStepsClearSample: SetMaxStepsInput = GOLDEN.setMaxStepsClearInput;
    const syncInputSample = GOLDEN.syncProviderModelsInput as SyncProviderModelsInput;
    const refreshInputSample: RefreshProviderModelsInput = GOLDEN.refreshProviderModelsInput;
    const testModelInputSample = GOLDEN.testProviderModelInput as TestProviderModelInput;
    const savePolicySample = GOLDEN.saveSecurityPolicyInput as SaveSecurityPolicyInput;

    // 浏览器预览态（无 Tauri 运行时）：10 个新配置/推理/步数/刷新/探测/策略命令全部结构化拒登且不触碰 IPC。
    await expect(saveProviderProfile(saveProfileSample)).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });
    await expect(deleteProviderProfile(deleteProfileSample)).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });
    await expect(setActiveModel(setActiveSample)).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });
    await expect(setReasoningEffort(setEffortSample)).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });
    await expect(setModelFavorite(setFavSample)).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });
    await expect(setMaxSteps(setMaxStepsSample)).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });
    await expect(syncProviderModels(syncInputSample)).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });
    await expect(refreshProviderModels(refreshInputSample)).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });
    await expect(testProviderModel(testModelInputSample)).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });
    await expect(getSecurityPolicy()).rejects.toMatchObject({ code: "INTERNAL_ERROR" });
    await expect(saveSecurityPolicy(savePolicySample)).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });

    const invoke = vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
      switch (cmd) {
        case "get_runtime_status":
          return GOLDEN.runtimeStatus;
        case "save_provider_profile":
          expect(args).toEqual({ input: GOLDEN.saveProviderProfileInput });
          return GOLDEN.runtimeStatus;
        case "delete_provider_profile":
          expect(args).toEqual({ input: GOLDEN.deleteProviderProfileInput });
          return GOLDEN.runtimeStatus;
        case "set_active_model":
          expect(args).toEqual({ input: GOLDEN.setActiveModelInput });
          return GOLDEN.runtimeStatus;
        case "set_reasoning_effort":
          expect(
            args?.input === GOLDEN.setReasoningEffortInput ||
              args?.input === GOLDEN.setReasoningEffortClearInput,
          ).toBe(true);
          return GOLDEN.runtimeStatus;
        case "set_model_favorite":
          expect(
            args?.input === GOLDEN.setModelFavoriteInput ||
              args?.input === GOLDEN.setModelFavoriteRemoveInput,
          ).toBe(true);
          return GOLDEN.runtimeStatus;
        case "set_max_steps":
          expect(
            args?.input === GOLDEN.setMaxStepsInput || args?.input === GOLDEN.setMaxStepsClearInput,
          ).toBe(true);
          return GOLDEN.runtimeStatus;
        case "sync_provider_models":
          expect(args).toEqual({ input: GOLDEN.syncProviderModelsInput });
          return GOLDEN.syncProviderModelsResult;
        case "refresh_provider_models":
          expect(args).toEqual({ input: GOLDEN.refreshProviderModelsInput });
          return GOLDEN.runtimeStatus;
        case "test_provider_model":
          expect(args).toEqual({ input: GOLDEN.testProviderModelInput });
          return GOLDEN.testProviderModelResult;
        case "get_security_policy":
          return GOLDEN.securityPolicy;
        case "save_security_policy":
          expect(args).toEqual({ input: GOLDEN.saveSecurityPolicyInput });
          return GOLDEN.securityPolicy;
        default:
          throw new Error(`未预期命令: ${cmd}`);
      }
    });
    const win = window as TauriTestWindow;
    win.isTauri = true;
    win.__TAURI_INTERNALS__ = {
      invoke,
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main", windowLabel: "main" },
      },
    };

    const status: RuntimeStatusDto = await getRuntimeStatus();
    expect(status).toEqual(GOLDEN.runtimeStatus);
    expect(status.maxSteps).toBe(32);
    expect(status.favoriteModels).toEqual([{ profileId: "ant-main", model: "claude-sonnet-4-5" }]);
    expect(status.recentModels).toEqual([
      { profileId: "ant-main", model: "claude-sonnet-4-5" },
      { profileId: "resp-official", model: "gpt-5" },
    ]);
    expect(status.providerPresets.map((preset) => preset.id)).toEqual([
      "anthropic",
      "openai",
      "deepseek",
      "openrouter",
      "moonshot",
      "zhipu",
      "dashscope",
    ]);
    expect(status.profiles.map((p) => p.preset)).toEqual(["anthropic", "custom", "openai"]);
    expect(status.profiles.map((p) => p.protocol)).toEqual([
      "anthropic_messages",
      "openai_chat_completions",
      "openai_responses",
    ]);
    expect(status.reasoningEffort).toBe("high");
    expect(status.supportedReasoningEfforts).toEqual(["low", "medium", "high", "xhigh", "max"]);
    expect(status.profiles[0]?.maxOutputTokens).toBe(8192);
    expect(status.profiles[0]?.custom).toBeUndefined();
    expect(status.profiles[0]?.supportsModelListing).toBe(true);
    expect(status.profiles[1]?.custom).toEqual({
      protocol: "openai_chat_completions",
      baseUrl: "https://relay.example.com",
      includeUsage: true,
    });
    expect(status.profiles[2]?.maxOutputTokens).toBeNull();

    expect(await saveProviderProfile(saveProfileSample)).toEqual(GOLDEN.runtimeStatus);
    expect(await deleteProviderProfile(deleteProfileSample)).toEqual(GOLDEN.runtimeStatus);
    expect(await setActiveModel(setActiveSample)).toEqual(GOLDEN.runtimeStatus);
    expect(await setReasoningEffort(setEffortSample)).toEqual(GOLDEN.runtimeStatus);
    expect(await setReasoningEffort(setEffortClearSample)).toEqual(GOLDEN.runtimeStatus);
    expect(await setModelFavorite(setFavSample)).toEqual(GOLDEN.runtimeStatus);
    expect(await setModelFavorite(setFavRemoveSample)).toEqual(GOLDEN.runtimeStatus);
    expect(await setMaxSteps(setMaxStepsSample)).toEqual(GOLDEN.runtimeStatus);
    expect(await setMaxSteps(setMaxStepsClearSample)).toEqual(GOLDEN.runtimeStatus);

    const synced: SyncProviderModelsResult = await syncProviderModels(syncInputSample);
    expect(synced).toEqual(GOLDEN.syncProviderModelsResult);

    expect(await refreshProviderModels(refreshInputSample)).toEqual(GOLDEN.runtimeStatus);

    const tested: TestProviderModelResult = await testProviderModel(testModelInputSample);
    expect(tested).toEqual(GOLDEN.testProviderModelResult);

    const policy: SecurityPolicyDto = await getSecurityPolicy();
    expect(policy).toEqual(GOLDEN.securityPolicy);
    expect(policy.enableHighRiskCommandBaseline).toBe(true);
    expect(policy.defaultDeniedPathPatterns).toHaveLength(9);
    expect("enableHighRiskCommandBaseline" in GOLDEN.saveSecurityPolicyInput).toBe(false);
    expect(await saveSecurityPolicy(savePolicySample)).toEqual(GOLDEN.securityPolicy);
  });

  it("受控终端 shell 查询与设置 DTO 及预览守卫与 ADR-0022 黄金样本逐字段对齐", async () => {
    const setShellSample = GOLDEN.setTerminalShellInput as SetTerminalShellInput;
    const clearShellSample = GOLDEN.setTerminalShellClearInput as SetTerminalShellInput;

    await expect(getTerminalShells()).rejects.toMatchObject({ code: "INTERNAL_ERROR" });
    await expect(setTerminalShell(setShellSample)).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });

    let getCount = 0;
    const invoke = vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
      switch (cmd) {
        case "get_terminal_shells":
          getCount += 1;
          return getCount === 1 ? GOLDEN.terminalShells : GOLDEN.terminalShellsUnixFallback;
        case "set_terminal_shell":
          expect(
            args?.input === GOLDEN.setTerminalShellInput ||
              args?.input === GOLDEN.setTerminalShellClearInput,
          ).toBe(true);
          return GOLDEN.terminalShells;
        default:
          throw new Error(`未预期命令: ${cmd}`);
      }
    });
    const win = window as TauriTestWindow;
    win.isTauri = true;
    win.__TAURI_INTERNALS__ = {
      invoke,
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main", windowLabel: "main" },
      },
    };

    const winShells: TerminalShellsDto = await getTerminalShells();
    expect(winShells).toEqual(GOLDEN.terminalShells);
    expect(winShells.selected).toBe("gitBash");
    expect(winShells.effective?.id).toBe("gitBash");
    expect(winShells.selectedUnavailable).toBe(false);
    expect(winShells.options.map((o) => [o.id, o.syntax, o.available])).toEqual([
      ["pwsh", "powerShell", true],
      ["windowsPowerShell", "powerShell", true],
      ["gitBash", "posix", true],
    ]);

    const unixShells: TerminalShellsDto = await getTerminalShells();
    expect(unixShells).toEqual(GOLDEN.terminalShellsUnixFallback);
    expect(unixShells.selected).toBe("zsh");
    expect(unixShells.selectedUnavailable).toBe(true);
    expect(unixShells.effective?.id).toBe("sh");
    expect(unixShells.options.map((o) => [o.id, o.available, o.path])).toEqual([
      ["bash", true, "/bin/bash"],
      ["zsh", false, null],
    ]);

    expect(await setTerminalShell(setShellSample)).toEqual(GOLDEN.terminalShells);
    expect(await setTerminalShell(clearShellSample)).toEqual(GOLDEN.terminalShells);
  });

  it("消息时间戳、user_message_committed、run_finished.finishedAtMs 与会话回退 DTO 与 ADR-0023 黄金样本逐字段对齐", async () => {
    const rewindInput: RewindSessionInput = GOLDEN.rewindSessionInput;

    await expect(previewRewind(rewindInput)).rejects.toMatchObject({ code: "INTERNAL_ERROR" });
    await expect(rewindSession(rewindInput)).rejects.toMatchObject({ code: "INTERNAL_ERROR" });

    let previewCount = 0;
    const invoke = vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
      switch (cmd) {
        case "preview_rewind":
          expect(args).toEqual({ input: GOLDEN.rewindSessionInput });
          previewCount += 1;
          return previewCount === 1 ? GOLDEN.rewindPreview : GOLDEN.rewindPreviewBlocked;
        case "rewind_session":
          expect(args).toEqual({ input: GOLDEN.rewindSessionInput });
          return GOLDEN.rewindSessionResult;
        default:
          throw new Error(`未预期命令: ${cmd}`);
      }
    });
    const win = window as TauriTestWindow;
    win.isTauri = true;
    win.__TAURI_INTERNALS__ = {
      invoke,
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main", windowLabel: "main" },
      },
    };

    const preview: RewindPreviewDto = await previewRewind(rewindInput);
    expect(preview).toEqual(GOLDEN.rewindPreview);
    expect(preview.removedUserTurns).toBe(2);
    expect(preview.subsequentUserTurns).toBe(1);
    expect(preview.hasTerminalExec).toBe(true);
    expect("blockedReason" in preview).toBe(false);
    expect(preview.affectedFiles.map((f) => [f.displayPath, f.action, f.insideWorkspace])).toEqual([
      ["src/main.rs", "restore", true],
      ["notes/new.md", "delete", true],
      ["/outside/big.bin", "unrestorable", false],
    ]);
    expect(preview.affectedFiles[2]?.unrestorableByteLen).toBe(3145728);

    const blocked: RewindPreviewDto = await previewRewind(rewindInput);
    expect(blocked).toEqual(GOLDEN.rewindPreviewBlocked);
    expect(blocked.blockedReason).toBe("历史工作区目录不可用");

    const result: RewindSessionResultDto = await rewindSession(rewindInput);
    expect(result).toEqual(GOLDEN.rewindSessionResult);
    expect(result.detail.session.workspaceRoot).toBe("/repo/app");
    expect(result.detail.messages).toEqual([]);
    expect(result.restoredPrompt).toBe("重做这一步");

    // 锚点流事件与终态时间流事件均满足 ChatStreamEnvelope 契约且不干扰步骤归并。
    const committedEvent = GOLDEN.userMessageCommittedEvent as unknown as ChatStreamEnvelope;
    const finishedEvent = GOLDEN.runFinishedEvent as unknown as ChatStreamEnvelope;
    expect(committedEvent.type).toBe("user_message_committed");
    expect(finishedEvent.type).toBe("run_finished");
    if (committedEvent.type === "user_message_committed") {
      expect(committedEvent.messageId).toBe("s1:msg:0");
      expect(committedEvent.turnSeq).toBe(0);
      expect(committedEvent.createdAtMs).toBe(1733100010000);
    }
    if (finishedEvent.type === "run_finished") {
      expect(finishedEvent.finishedAtMs).toBe(1733100030000);
    }
    expect(applyStepEvent([], committedEvent.runId, committedEvent)).toEqual([]);
    expect(applyStepEvent([], finishedEvent.runId, finishedEvent)).toEqual([]);
  });
});
