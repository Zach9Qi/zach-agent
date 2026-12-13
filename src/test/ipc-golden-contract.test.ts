import ts from "typescript";
import { afterEach, describe, expect, it, vi } from "vitest";

import IPC_ERROR_SERVICE_SOURCE from "@/services/ipc-error.ts?raw";

import { buildStepRows } from "@/features/chat/timeline/step-projection";
import { applyStepEvent, stripLiveOutput } from "@/features/chat/timeline/step-reducer";
import { fetchAppInfo } from "@/services/app-info";
import {
  cancelRun,
  compactSession,
  deleteSession,
  getSessionDetail,
  listSessions,
  pickWorkspaceDirectory,
  previewRewind,
  renameSession,
  resolveApproval,
  rewindSession,
  setSessionApprovalMode,
  setSessionWorkspace,
} from "@/services/chat";
import { isIpcError } from "@/services/ipc-error";
import {
  deleteProviderProfile,
  getRuntimeStatus,
  getSecurityPolicy,
  getTerminalShells,
  refreshProviderModels,
  revokeWorkspaceTrust,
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
} from "@/services/settings";
import {
  attachTerminal,
  closeTerminal,
  createTerminal,
  listTerminalSessions,
  resizeTerminal,
  watchTerminalStatus,
  writeTerminalInput,
} from "@/services/terminal";
import type { AppInfo } from "@/types/ipc-app-info";
import type {
  ChatStreamEnvelope,
  CompactSessionInput,
  CompactSessionResultDto,
  ContextStatusDto,
  DeleteSessionAck,
  RenameSessionInput,
  ResolveApprovalAck,
  ResolveApprovalInput,
  RewindPreviewDto,
  RewindSessionInput,
  RewindSessionResultDto,
  SessionCompactionDto,
  SessionCostSummaryDto,
  SessionDetailDto,
  SessionIdInput,
  SessionSummaryDto,
  SetSessionApprovalModeInput,
  SetSessionWorkspaceInput,
  TraceStepDto,
  TraceToolCallDto,
} from "@/types/ipc-chat";
import type {
  RevokeWorkspaceTrustInput,
  SaveSecurityPolicyInput,
  SecurityPolicyDto,
} from "@/types/ipc-policy";
import type {
  SetTerminalShellInput,
  TerminalAttachInput,
  TerminalCloseInput,
  TerminalCreateInput,
  TerminalRegistryEvent,
  TerminalResizeInput,
  TerminalSessionDto,
  TerminalShellsDto,
  TerminalSnapshotDto,
  TerminalStreamEvent,
  TerminalWriteInput,
} from "@/types/ipc-terminal";
import type {
  DeleteProviderProfileInput,
  RefreshProviderModelsInput,
  RuntimeStatusDto,
  SaveProviderProfileInput,
  SetActiveModelInput,
  SetCompactionSettingsInput,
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

    const summaryWithCost = GOLDEN.sessionSummaryWithCost as SessionSummaryDto;
    expect(summaryWithCost.costMicroUsd).toBe(1250);
    const detailWithCost = GOLDEN.sessionDetailWithCost as unknown as SessionDetailDto;
    const costSummary: SessionCostSummaryDto | undefined = detailWithCost.costSummary;
    expect(costSummary).toEqual({
      totalMicroUsd: 1250,
      pricedSteps: 1,
      unpricedSteps: 1,
      pricedCompactions: 1,
      unpricedCompactions: 0,
    });
    expect(detailWithCost.messages[1]?.steps?.[0]?.costMicroUsd).toBe(700);
    expect("costMicroUsd" in (detailWithCost.messages[1]?.steps?.[1] ?? {})).toBe(false);
    expect(detailWithCost.compactions[0]?.costMicroUsd).toBe(550);

    const billedEnvelopes = GOLDEN.billedStreamEvents as ChatStreamEnvelope[];
    const billedSteps = billedEnvelopes.reduce<TimelineStep[]>(
      (acc, envelope) => applyStepEvent(acc, envelope.runId, envelope, 1000),
      [],
    );
    expect(billedSteps[0]?.costMicroUsd).toBe(700);
    expect(billedSteps[1]?.costMicroUsd).toBe(0);
    const strippedBilled = stripLiveOutput(billedSteps);
    expect(strippedBilled[0]?.costMicroUsd).toBe(700);
    expect(strippedBilled[1]?.costMicroUsd).toBe(0);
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
    expect(
      (detail.messages[3]?.steps ?? []).flatMap((step) => buildStepRows(step, { hideText: true })).map((row) => row.kind),
    ).toEqual([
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
    expect(
      (detail.messages[5]?.steps ?? []).flatMap((step) => buildStepRows(step, { hideText: true })).map((row) => row.kind),
    ).toEqual(["tool"]);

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
      setSessionApprovalMode({ sessionId: "s1", approvalMode: "read_only" }),
    ).rejects.toMatchObject({ code: "INTERNAL_ERROR" });
    await expect(
      resolveApproval({
        sessionId: "s1",
        runId: "r1",
        toolUseId: "tu-1",
        decision: { kind: "approve_once" },
      }),
    ).rejects.toMatchObject({ code: "INTERNAL_ERROR" });

    const invoke = vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
      switch (cmd) {
        case "set_session_workspace":
          expect(args).toEqual({ input: GOLDEN.setSessionWorkspaceInput });
          return GOLDEN.sessionSummaryWithWorkspace;
        case "set_session_approval_mode":
          expect(args).toEqual({ input: GOLDEN.setSessionApprovalModeInput });
          return { ...GOLDEN.sessionSummary, approvalMode: "read_only" };
        case "resolve_approval":
          expect(
            args?.input === GOLDEN.resolveApprovalInput ||
              JSON.stringify(args?.input) === JSON.stringify(GOLDEN.resolveApprovalRememberInput),
          ).toBe(true);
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
    expect(updated.approvalMode).toBe("auto_edit");

    const modeUpdated = await setSessionApprovalMode(
      GOLDEN.setSessionApprovalModeInput as SetSessionApprovalModeInput,
    );
    expect(modeUpdated.approvalMode).toBe("read_only");

    const approveInput: ResolveApprovalInput = GOLDEN.resolveApprovalInput as ResolveApprovalInput;
    const ack: ResolveApprovalAck = await resolveApproval(approveInput);
    expect(ack).toEqual(GOLDEN.resolveApprovalAck);
    expect(
      await resolveApproval(GOLDEN.resolveApprovalRememberInput as ResolveApprovalInput),
    ).toEqual(GOLDEN.resolveApprovalAck);

    expect(isIpcError(GOLDEN.invalidWorkspaceError)).toBe(true);
    expect(GOLDEN.invalidWorkspaceError.code).toBe("INVALID_WORKSPACE");

    const approvalEvents = GOLDEN.approvalStreamEvents as unknown as ChatStreamEnvelope[];
    expect(approvalEvents.map((e) => e.type)).toEqual(["approval_requested", "approval_resolved"]);
    const rawApproval = JSON.stringify(approvalEvents);
    expect(rawApproval).toContain("[REDACTED]");
    expect(rawApproval).not.toMatch(/sk-ant-|ghp_/);
    // 审批事件不破坏时间轴步骤归并。
    expect(
      approvalEvents.reduce<TimelineStep[]>((acc, env) => applyStepEvent(acc, env.runId, env), []),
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
    const setCompactionSettingsSample: SetCompactionSettingsInput = GOLDEN.setCompactionSettingsInput;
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
    await expect(setCompactionSettings(setCompactionSettingsSample)).rejects.toMatchObject({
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
    await expect(
      revokeWorkspaceTrust(GOLDEN.revokeWorkspaceTrustInput as RevokeWorkspaceTrustInput),
    ).rejects.toMatchObject({ code: "INTERNAL_ERROR" });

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
        case "set_compaction_settings":
          expect(args).toEqual({ input: GOLDEN.setCompactionSettingsInput });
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
        case "revoke_workspace_trust":
          expect(args).toEqual({ input: GOLDEN.revokeWorkspaceTrustInput });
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
    expect(status.autoCompactEnabled).toBe(true);
    expect(status.autoCompactThresholdPercent).toBe(85);
    expect(status.profiles[0]?.modelOverrides).toEqual({});
    expect(status.profiles[2]?.resolvedModels["gpt-5"]?.contextWindow).toBe(400_000);
    expect(status.profiles[2]?.resolvedModels["gpt-5"]?.pricing?.inputPerMillion).toBe(1.25);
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
    expect(await setCompactionSettings(setCompactionSettingsSample)).toEqual(GOLDEN.runtimeStatus);

    const synced: SyncProviderModelsResult = await syncProviderModels(syncInputSample);
    expect(synced).toEqual(GOLDEN.syncProviderModelsResult);

    expect(await refreshProviderModels(refreshInputSample)).toEqual(GOLDEN.runtimeStatus);

    const tested: TestProviderModelResult = await testProviderModel(testModelInputSample);
    expect(tested).toEqual(GOLDEN.testProviderModelResult);

    const policy: SecurityPolicyDto = await getSecurityPolicy();
    expect(policy).toEqual(GOLDEN.securityPolicy);
    expect(policy.defaultMode).toBe("auto_edit");
    expect(policy.defaultProtectedPaths).toHaveLength(9);
    expect("workspaceTrust" in GOLDEN.saveSecurityPolicyInput).toBe(false);
    expect(await saveSecurityPolicy(savePolicySample)).toEqual(GOLDEN.securityPolicy);
    expect(
      await revokeWorkspaceTrust(GOLDEN.revokeWorkspaceTrustInput as RevokeWorkspaceTrustInput),
    ).toEqual(GOLDEN.securityPolicy);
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

  it("app_info 命令预览守卫与 Rust AppInfo DTO 字段一一对齐（src/types/ipc-app-info.ts）", async () => {
    await expect(fetchAppInfo()).rejects.toThrow("未检测到桌面端 Tauri 运行时");

    const sample: AppInfo = {
      coreName: "agent-core",
      coreVersion: "0.1.0",
      shellVersion: "0.1.0",
    };
    const invoke = vi.fn(async (cmd: string) => {
      if (cmd !== "app_info") throw new Error(`未预期命令: ${cmd}`);
      return sample;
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

    const info: AppInfo = await fetchAppInfo();
    expect(info).toEqual(sample);
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke.mock.calls[0]?.[0]).toBe("app_info");
  });

  it("compact_session DTO、预览守卫、4 条上下文压缩流事件及 step-reducer 兜底与 ADR-0025 黄金样本逐字段对齐", async () => {
    const compactIn = GOLDEN.compactSessionInput as CompactSessionInput;
    const compactMinIn = GOLDEN.compactSessionInputMinimal as CompactSessionInput;

    // 预览守卫拦截 compactSession 且零调用 IPC
    await expect(compactSession(compactIn)).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });

    const invoke = vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "compact_session") {
        expect(
          args?.input === GOLDEN.compactSessionInput ||
            args?.input === GOLDEN.compactSessionInputMinimal,
        ).toBe(true);
        return GOLDEN.compactSessionResult;
      }
      if (cmd === "cancel_run") {
        return { accepted: true };
      }
      throw new Error(`未预期命令: ${cmd}`);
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

    const compacted: CompactSessionResultDto = await compactSession(compactIn);
    expect(compacted).toEqual(GOLDEN.compactSessionResult);
    expect(compacted.status).toBe("compacted");
    expect(compacted.detail.compactions).toHaveLength(1);

    const ctxStatus: ContextStatusDto | undefined = compacted.detail.contextStatus;
    expect(ctxStatus).toEqual(GOLDEN.contextStatus);
    expect(ctxStatus?.breakdown).toEqual({
      systemTokens: 1800,
      toolsTokens: 3200,
      summaryTokens: 6400,
      conversationTokens: 24600,
      toolIoTokens: 24800,
      mediaTokens: 3200,
    });
    expect(ctxStatus?.windowTokensKnown).toBe(true);
    expect(ctxStatus?.usageSource).toBe("exact");

    const cmpDto: SessionCompactionDto | undefined = compacted.compaction;
    expect(cmpDto).toEqual(GOLDEN.sessionCompaction);

    expect(await compactSession(compactMinIn)).toEqual(GOLDEN.compactSessionResult);
    const skipped = GOLDEN.compactSessionSkippedResult as CompactSessionResultDto;
    const cancelled = GOLDEN.compactSessionCancelledResult as CompactSessionResultDto;
    expect(skipped.status).toBe("skipped");
    expect(cancelled.status).toBe("cancelled");
    expect((await cancelRun({ sessionId: compactIn.sessionId })).accepted).toBe(true);

    const streamEvents = GOLDEN.compactionStreamEvents as ChatStreamEnvelope[];
    expect(streamEvents.map((ev) => ev.type)).toEqual([
      "context_status_updated",
      "context_compaction_started",
      "context_compacted",
      "context_compaction_failed",
    ]);
    // 4 条上下文压缩/遥测事件不干扰 step-reducer 时间轴步骤数组
    expect(
      streamEvents.reduce<TimelineStep[]>((acc, env) => applyStepEvent(acc, env.runId, env), []),
    ).toEqual([]);
  });

  it("内置 PTY 终端 7 项命令与 ToolOutputDto.displayText 契约与 ADR-0026 黄金样本逐字段对齐", async () => {
    const createIn: TerminalCreateInput = GOLDEN.terminalCreateInput;
    const attachIn: TerminalAttachInput = GOLDEN.terminalAttachInput;
    const writeIn: TerminalWriteInput = GOLDEN.terminalWriteInput;
    const resizeIn: TerminalResizeInput = GOLDEN.terminalResizeInput;
    const closeIn: TerminalCloseInput = GOLDEN.terminalCloseInput;

    // 浏览器预览态守卫：7 项终端 IPC 命令一律结构化拒登且零 IPC 调用。
    await expect(createTerminal(createIn)).rejects.toMatchObject({ code: "INTERNAL_ERROR" });
    await expect(attachTerminal(attachIn, { onEvent: vi.fn() })).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });
    await expect(watchTerminalStatus({ onEvent: vi.fn() })).rejects.toMatchObject({
      code: "INTERNAL_ERROR",
    });
    await expect(writeTerminalInput(writeIn)).rejects.toMatchObject({ code: "INTERNAL_ERROR" });
    await expect(resizeTerminal(resizeIn)).rejects.toMatchObject({ code: "INTERNAL_ERROR" });
    await expect(closeTerminal(closeIn)).rejects.toMatchObject({ code: "INTERNAL_ERROR" });
    await expect(listTerminalSessions()).rejects.toMatchObject({ code: "INTERNAL_ERROR" });

    const invoke = vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
      switch (cmd) {
        case "terminal_create":
          expect(args).toEqual({ input: GOLDEN.terminalCreateInput });
          return GOLDEN.terminalSessionUser;
        case "terminal_attach":
          expect(args?.input).toEqual(GOLDEN.terminalAttachInput);
          expect(args?.onData).toBeDefined();
          return GOLDEN.terminalSnapshot;
        case "terminal_watch_status":
          expect(args?.onStatus).toBeDefined();
          return [GOLDEN.terminalSessionUser, GOLDEN.terminalSessionRunning];
        case "terminal_write_input":
          expect(args).toEqual({ input: GOLDEN.terminalWriteInput });
          return undefined;
        case "terminal_resize":
          expect(args).toEqual({ input: GOLDEN.terminalResizeInput });
          return undefined;
        case "terminal_close":
          expect(args).toEqual({ input: GOLDEN.terminalCloseInput });
          return undefined;
        case "terminal_list_sessions":
          expect(args).toEqual({});
          return [
            GOLDEN.terminalSessionUser,
            GOLDEN.terminalSessionRunning,
            GOLDEN.terminalSessionExited,
          ];
        default:
          throw new Error(`未预期命令: ${cmd}`);
      }
    });
    const win = window as TauriTestWindow & {
      __TAURI_INTERNALS__?: TauriTestWindow["__TAURI_INTERNALS__"] & {
        transformCallback?: (cb?: (payload: unknown) => void) => number;
        unregisterCallback?: (id: number) => void;
      };
    };
    win.isTauri = true;
    win.__TAURI_INTERNALS__ = {
      invoke,
      transformCallback: () => 1,
      unregisterCallback: () => undefined,
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main", windowLabel: "main" },
      },
    };

    const created: TerminalSessionDto = await createTerminal(createIn);
    expect(created).toEqual(GOLDEN.terminalSessionUser);
    expect("sessionId" in created).toBe(false);
    expect("role" in created).toBe(false);

    const snapshot: TerminalSnapshotDto = await attachTerminal(attachIn, { onEvent: vi.fn() });
    expect(snapshot).toEqual(GOLDEN.terminalSnapshot);

    const watched: TerminalSessionDto[] = await watchTerminalStatus({ onEvent: vi.fn() });
    expect(watched).toEqual([GOLDEN.terminalSessionUser, GOLDEN.terminalSessionRunning]);

    await expect(writeTerminalInput(writeIn)).resolves.toBeUndefined();
    await expect(resizeTerminal(resizeIn)).resolves.toBeUndefined();
    await expect(closeTerminal(closeIn)).resolves.toBeUndefined();

    const listed: TerminalSessionDto[] = await listTerminalSessions();
    expect(listed.map((s) => [s.terminalId, s.commandState.kind])).toEqual([
      ["term_1", "idle"],
      ["term_2", "running"],
      ["term_3", "exited"],
    ]);

    const streamEvents = GOLDEN.terminalStreamEvents as TerminalStreamEvent[];
    expect(streamEvents.map((e) => [e.kind, e.seq])).toEqual([
      ["data", 5],
      ["exited", 6],
    ]);

    const registryEvents = GOLDEN.terminalRegistryEvents as TerminalRegistryEvent[];
    expect(registryEvents.map((e) => e.kind)).toEqual(["created", "updated", "exited", "closed"]);

    const styledEvent = GOLDEN.toolCallFinishedWithDisplayText as unknown as ChatStreamEnvelope;
    expect(styledEvent.type).toBe("tool_call_finished");
    if (styledEvent.type === "tool_call_finished") {
      expect(styledEvent.output.displayText).toBe("\u001b[32mok\u001b[0m\ntoken=[REDACTED]");
      expect(styledEvent.output.isError).toBe(false);
    }
    const styledSteps = applyStepEvent([], styledEvent.runId, styledEvent);
    expect(styledSteps[0]?.toolCalls[0]?.output?.displayText).toBe(
      "\u001b[32mok\u001b[0m\ntoken=[REDACTED]",
    );
  });
});

// ---- G-09：基于 ts-rs 生成产物的命令名、错误码集合、窄化别名、零 bigint/any 与 strictRequiredInputs 回归守卫 ----

const GENERATED_IPC_SOURCES = import.meta.glob<string>("../types/ipc-*.generated.ts", {
  query: "?raw",
  import: "default",
  eager: true,
});

const TS_TYPE_SOURCES = import.meta.glob<string>("../types/**/*.ts", {
  query: "?raw",
  import: "default",
  eager: true,
});

const SERVICE_SOURCES = import.meta.glob<string>(
  ["../services/*.ts", "!../services/*.test.ts"],
  { query: "?raw", import: "default", eager: true },
);

const EXPECTED_GENERATED_IPC_FILES = [
  "../types/ipc-app-info.generated.ts",
  "../types/ipc-chat.generated.ts",
  "../types/ipc-common.generated.ts",
  "../types/ipc-policy.generated.ts",
  "../types/ipc-provider.generated.ts",
  "../types/ipc-terminal.generated.ts",
] as const;

const EXPECTED_TAURI_COMMANDS = [
  "app_info",
  "cancel_run",
  "compact_session",
  "delete_provider_profile",
  "delete_session",
  "get_attachment_data",
  "get_runtime_status",
  "get_security_policy",
  "get_session_detail",
  "get_terminal_shells",
  "list_sessions",
  "pick_image_files",
  "preview_rewind",
  "refresh_provider_models",
  "rename_session",
  "resolve_approval",
  "revoke_workspace_trust",
  "rewind_session",
  "save_provider_profile",
  "save_security_policy",
  "send_message",
  "set_active_model",
  "set_attachment_retention_days",
  "set_compaction_settings",
  "set_max_steps",
  "set_model_favorite",
  "set_reasoning_effort",
  "set_session_approval_mode",
  "set_session_workspace",
  "set_terminal_shell",
  "sync_provider_models",
  "terminal_attach",
  "terminal_close",
  "terminal_create",
  "terminal_list_sessions",
  "terminal_resize",
  "terminal_watch_status",
  "terminal_write_input",
  "test_provider_model",
  "watch_image_drops",
] as const;

interface TsFieldShape {
  optional: boolean;
  nullable: boolean;
  typeText: string;
}

interface TsObjectTypeInfo {
  fields: Map<string, TsFieldShape>;
  intersectedTypes: string[];
}

function isTsNullType(node: ts.TypeNode | undefined): boolean {
  if (!node) return false;
  if (node.kind === ts.SyntaxKind.NullKeyword) return true;
  if (ts.isLiteralTypeNode(node) && node.literal.kind === ts.SyntaxKind.NullKeyword) return true;
  if (ts.isParenthesizedTypeNode(node)) return isTsNullType(node.type);
  if (ts.isUnionTypeNode(node)) return node.types.some((t) => isTsNullType(t));
  return false;
}

function parseTsTypeIndex(tsSources: Record<string, string>) {
  const typeAliases = new Map<string, { node: ts.TypeNode; sf: ts.SourceFile; file: string }>();
  const objectTypes = new Map<string, TsObjectTypeInfo>();

  const collectMembers = (
    members: ts.NodeArray<ts.TypeElement>,
    sf: ts.SourceFile,
    out: Map<string, TsFieldShape>,
  ): void => {
    for (const member of members) {
      if (!ts.isPropertySignature(member)) continue;
      const name = ts.isIdentifier(member.name)
        ? member.name.text
        : ts.isStringLiteral(member.name)
          ? member.name.text
          : null;
      if (!name) continue;
      out.set(name, {
        optional: Boolean(member.questionToken),
        nullable: isTsNullType(member.type),
        typeText: member.type ? member.type.getText(sf).trim() : "",
      });
    }
  };

  for (const [file, content] of Object.entries(tsSources)) {
    const sf = ts.createSourceFile(file, content, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS);
    sf.forEachChild((node) => {
      if (ts.isTypeAliasDeclaration(node)) {
        typeAliases.set(node.name.text, { node: node.type, sf, file });
        if (ts.isTypeLiteralNode(node.type)) {
          const fields = new Map<string, TsFieldShape>();
          collectMembers(node.type.members, sf, fields);
          objectTypes.set(node.name.text, { fields, intersectedTypes: [] });
        } else if (ts.isIntersectionTypeNode(node.type)) {
          const fields = new Map<string, TsFieldShape>();
          const intersectedTypes: string[] = [];
          for (const branch of node.type.types) {
            if (ts.isTypeLiteralNode(branch)) {
              collectMembers(branch.members, sf, fields);
            } else if (ts.isTypeReferenceNode(branch) && ts.isIdentifier(branch.typeName)) {
              intersectedTypes.push(branch.typeName.text);
            }
          }
          objectTypes.set(node.name.text, { fields, intersectedTypes });
        }
      } else if (ts.isInterfaceDeclaration(node)) {
        const fields = new Map<string, TsFieldShape>();
        collectMembers(node.members, sf, fields);
        objectTypes.set(node.name.text, { fields, intersectedTypes: [] });
      }
    });
  }

  function resolveStringLiterals(node: ts.TypeNode, visited = new Set<string>()): string[] {
    if (ts.isLiteralTypeNode(node) && ts.isStringLiteral(node.literal)) {
      return [node.literal.text];
    }
    if (ts.isUnionTypeNode(node)) {
      return node.types.flatMap((t) => resolveStringLiterals(t, visited));
    }
    if (ts.isParenthesizedTypeNode(node)) {
      return resolveStringLiterals(node.type, visited);
    }
    if (ts.isTypeReferenceNode(node) && ts.isIdentifier(node.typeName)) {
      const ref = node.typeName.text;
      if (ref === "Exclude" && node.typeArguments && node.typeArguments.length === 2) {
        const [baseNode, excludedNode] = node.typeArguments;
        if (!baseNode || !excludedNode) return [];
        const excluded = new Set(resolveStringLiterals(excludedNode, visited));
        return resolveStringLiterals(baseNode, visited).filter((v) => !excluded.has(v));
      }
      if (visited.has(ref)) return [];
      const target = typeAliases.get(ref);
      if (!target) return [];
      const next = new Set(visited);
      next.add(ref);
      return resolveStringLiterals(target.node, next);
    }
    return [];
  }

  function getLiterals(name: string): string[] {
    const entry = typeAliases.get(name);
    if (!entry) return [];
    return [...new Set(resolveStringLiterals(entry.node))].sort();
  }

  function getFile(name: string): string | undefined {
    return typeAliases.get(name)?.file;
  }

  return { getLiterals, getFile, objectTypes };
}

function extractIpcErrorCodes(ipcErrorServiceSource: string): string[] {
  const sf = ts.createSourceFile(
    "src/services/ipc-error.ts",
    ipcErrorServiceSource,
    ts.ScriptTarget.Latest,
    true,
    ts.ScriptKind.TS,
  );
  const codes: string[] = [];
  function visit(node: ts.Node): void {
    if (
      ts.isVariableDeclaration(node) &&
      ts.isIdentifier(node.name) &&
      node.name.text === "IPC_ERROR_CODES" &&
      node.initializer &&
      ts.isNewExpression(node.initializer)
    ) {
      const arg = node.initializer.arguments?.[0];
      if (arg && ts.isArrayLiteralExpression(arg)) {
        for (const el of arg.elements) {
          if (ts.isStringLiteral(el)) codes.push(el.text);
        }
      }
    }
    ts.forEachChild(node, visit);
  }
  visit(sf);
  return [...new Set(codes)].sort();
}

function extractInvokedCommands(serviceSources: Record<string, string>): string[] {
  const commands: string[] = [];
  for (const [file, content] of Object.entries(serviceSources)) {
    const sf = ts.createSourceFile(file, content, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS);
    const visit = (node: ts.Node): void => {
      if (
        ts.isCallExpression(node) &&
        ts.isIdentifier(node.expression) &&
        node.expression.text === "invoke" &&
        node.arguments[0] &&
        ts.isStringLiteral(node.arguments[0])
      ) {
        commands.push(node.arguments[0].text);
      }
      ts.forEachChild(node, visit);
    };
    visit(sf);
  }
  return [...new Set(commands)].sort();
}

function findForbiddenGeneratedTypes(sources: Record<string, string>): string[] {
  const violations: string[] = [];
  for (const [file, content] of Object.entries(sources).sort(([a], [b]) => a.localeCompare(b))) {
    const sf = ts.createSourceFile(file, content, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS);
    const visit = (node: ts.Node): void => {
      if (node.kind === ts.SyntaxKind.BigIntKeyword) {
        violations.push(`${file}: 禁止生成 bigint`);
      } else if (node.kind === ts.SyntaxKind.AnyKeyword) {
        violations.push(`${file}: 禁止生成 any`);
      }
      ts.forEachChild(node, visit);
    };
    visit(sf);
  }
  return violations;
}

interface FieldExpectation {
  typeName: string;
  field: string;
  optional: boolean;
  nullable: boolean;
}

function checkInputFieldExpectations(
  sources: Record<string, string>,
  expectations: readonly FieldExpectation[],
): string[] {
  const { objectTypes } = parseTsTypeIndex(sources);
  const issues: string[] = [];
  for (const exp of expectations) {
    const obj = objectTypes.get(exp.typeName);
    if (!obj) {
      issues.push(`缺少生成类型 ${exp.typeName}`);
      continue;
    }
    const actual = obj.fields.get(exp.field);
    if (!actual) {
      issues.push(`${exp.typeName} 缺少字段 ${exp.field}`);
      continue;
    }
    if (actual.optional !== exp.optional || actual.nullable !== exp.nullable) {
      issues.push(
        `${exp.typeName}.${exp.field} 可选/可空漂移：期望 optional=${String(exp.optional)}, nullable=${String(exp.nullable)}，实际 optional=${String(actual.optional)}, nullable=${String(actual.nullable)}`,
      );
    }
  }
  return issues;
}

const INPUT_CONTRACT_EXPECTATIONS: readonly FieldExpectation[] = [
  // strictRequiredInputs：虽在 Rust 带 #[serde(default)]，但契约要求前端显式传值
  { typeName: "SaveProviderProfileInput", field: "syncedModels", optional: false, nullable: false },
  { typeName: "SaveProviderProfileInput", field: "customModels", optional: false, nullable: false },
  { typeName: "SaveProviderProfileInput", field: "modelOverrides", optional: false, nullable: false },
  { typeName: "SetReasoningEffortInput", field: "effort", optional: false, nullable: true },
  { typeName: "SetMaxStepsInput", field: "maxSteps", optional: false, nullable: true },
  { typeName: "SetTerminalShellInput", field: "shell", optional: false, nullable: true },
  // 既可省略又可显式传 null 的入参字段与非 Option default 字段
  { typeName: "SendMessageInput", field: "sessionId", optional: true, nullable: true },
  { typeName: "SendMessageInput", field: "workspaceRoot", optional: true, nullable: true },
  { typeName: "SendMessageInput", field: "approvalMode", optional: true, nullable: true },
  { typeName: "CancelRunInput", field: "runId", optional: true, nullable: true },
  { typeName: "SetSessionWorkspaceInput", field: "workspaceRoot", optional: true, nullable: true },
  { typeName: "CompactSessionInput", field: "focus", optional: true, nullable: true },
  { typeName: "TerminalCreateInput", field: "cwd", optional: true, nullable: true },
  { typeName: "TerminalCreateInput", field: "cols", optional: true, nullable: true },
  { typeName: "TerminalCreateInput", field: "rows", optional: true, nullable: true },
  { typeName: "SaveProviderProfileInput", field: "apiKey", optional: true, nullable: true },
  { typeName: "SaveProviderProfileInput", field: "clearApiKey", optional: true, nullable: false },
];

describe("G-09 ts-rs 生成契约守卫：命令名、错误码集合、零 bigint/any、窄化语义与 strictRequiredInputs", () => {
  it("负向自检：拦截 bigint/any 泄漏、IPC_ERROR_CODES 漂移以及 strictRequiredInputs 退化为可选", () => {
    const anyKeyword = ["an", "y"].join("");
    const badGenerated = {
      "ipc-bad.generated.ts": [
        `export type BadDto = { seq: bigint; payload: ${anyKeyword} };`,
        "export type SetMaxStepsInput = { maxSteps?: number | null };",
        'export type IpcErrorCode = "INVALID_INPUT" | "EXTRA_CODE";',
      ].join("\n"),
    };
    const forbidden = findForbiddenGeneratedTypes(badGenerated);
    expect(forbidden.some((m) => m.includes("bigint"))).toBe(true);
    expect(forbidden.some((m) => m.includes("any"))).toBe(true);

    const strictIssues = checkInputFieldExpectations(badGenerated, [
      { typeName: "SetMaxStepsInput", field: "maxSteps", optional: false, nullable: true },
    ]);
    expect(strictIssues.some((m) => m.includes("SetMaxStepsInput.maxSteps"))).toBe(true);

    const generatedCodes = parseTsTypeIndex(badGenerated).getLiterals("IpcErrorCode");
    const serviceCodes = extractIpcErrorCodes('const IPC_ERROR_CODES = new Set(["INVALID_INPUT"]);');
    expect(generatedCodes).not.toEqual(serviceCodes);
  });

  it("真仓断言：6 份分域生成产物零 bigint/any、命令名与错误码集合完全对齐、窄化与 strictRequiredInputs 无漂移", () => {
    expect(Object.keys(GENERATED_IPC_SOURCES).sort()).toEqual([...EXPECTED_GENERATED_IPC_FILES]);

    // G-03：src/types/ 下仅允许 ipc-*.ts（含 *.generated.ts）与 ui-*.ts
    const unnamedTypes = Object.keys(TS_TYPE_SOURCES).filter(
      (file) => !/(?:^|\/)(?:ipc|ui)-[^/]+\.ts$/.test(file),
    );
    expect(unnamedTypes, "src/types/ 仅允许 ipc-*.ts 与 ui-*.ts 命名").toEqual([]);

    // 1. 全部生成产物零 bigint、零 any
    expect(findForbiddenGeneratedTypes(GENERATED_IPC_SOURCES)).toEqual([]);

    // 2. 前端 services 层 invoke 命令名集合与 40 项 IPC 命令精确对齐
    expect(extractInvokedCommands(SERVICE_SOURCES)).toEqual([...EXPECTED_TAURI_COMMANDS]);

    // 3. 运行时 IPC_ERROR_CODES 与 ts-rs 生成的 IpcErrorCode 逐项一致
    const allTs = parseTsTypeIndex(TS_TYPE_SOURCES);
    expect(extractIpcErrorCodes(IPC_ERROR_SERVICE_SOURCE)).toEqual(allTs.getLiterals("IpcErrorCode"));

    // 4. 窄化别名与 ui-chat.ts 前端态联合精确对齐
    expect(allTs.getLiterals("BuiltInProviderPresetId")).toEqual(
      allTs.getLiterals("ProviderPresetId").filter((v) => v !== "custom"),
    );
    expect(allTs.objectTypes.get("ProviderPresetDto")?.fields.get("id")?.typeText).toBe(
      "BuiltInProviderPresetId",
    );
    expect(allTs.getLiterals("ToolCallStatus")).toEqual(
      allTs.getLiterals("ToolCallStatusDto").filter((v) => v !== "running"),
    );
    expect(allTs.getLiterals("TimelineToolCallStatus")).toEqual(
      allTs.getLiterals("ToolCallStatusDto"),
    );
    expect(allTs.getFile("TimelineToolCallStatus")).toMatch(/(?:^|\/)ui-[^/]+\.ts$/);
    expect(allTs.objectTypes.get("TraceToolCallDto")?.fields.get("status")?.typeText).toBe(
      "ToolCallStatus",
    );
    expect(allTs.getLiterals("TraceStepStatus")).toEqual(
      allTs.getLiterals("TraceStepStatusDto").filter((v) => v !== "running"),
    );
    expect(allTs.getLiterals("TimelineStepStatus")).toEqual(
      allTs.getLiterals("TraceStepStatusDto"),
    );
    expect(allTs.getFile("TimelineStepStatus")).toMatch(/(?:^|\/)ui-[^/]+\.ts$/);
    expect(allTs.objectTypes.get("TraceStepDto")?.fields.get("status")?.typeText).toBe(
      "TraceStepStatus",
    );
    expect(allTs.objectTypes.get("ChatStreamEnvelope")?.intersectedTypes).toEqual([
      "ChatStreamEvent",
    ]);

    // 5. strictRequiredInputs 与入参可选/可空契约回归守卫
    expect(checkInputFieldExpectations(GENERATED_IPC_SOURCES, INPUT_CONTRACT_EXPECTATIONS)).toEqual(
      [],
    );
  });
});
