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
    expect(status.profiles[2]?.resolvedModels["gpt-5"]?.pricingSource).toBe("catalog");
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
    expect(ctxStatus?.systemTokens).toBe(1800);
    expect(ctxStatus?.toolsTokens).toBe(3200);
    expect(ctxStatus?.messagesTokens).toBe(59000);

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

// ---- G-09：Rust DTO 枚举与前端 TS 类型 / 运行时错误码集合双向对齐扫描 ----

const RUST_DTO_SOURCES = import.meta.glob<string>("../../crates/agent-runtime/src/dto/**/*.rs", {
  query: "?raw",
  import: "default",
  eager: true,
});

const TS_TYPE_SOURCES = import.meta.glob<string>("../types/**/*.ts", {
  query: "?raw",
  import: "default",
  eager: true,
});

type SerdeRenameRule = "lowercase" | "snake_case" | "SCREAMING_SNAKE_CASE" | "camelCase" | null;

interface RustEnumMapping {
  rustEnum: string;
  tsType: string;
  /** 若为 tagged union（如 StopReasonDto / ChatStreamEvent），填判别字段名；标量枚举省略。 */
  tagField?: string;
  /** 若前端内联在接口字段上（如 ChatMessageDto.role），填接口字段名。 */
  interfaceField?: string;
  /** Rust 侧保留但仅由前端视图态产生的变体（ipc-*.ts 严格排除，ui-*.ts 对应联合类型精确承接）。 */
  frontendOnlyVariants?: {
    variants: readonly string[];
    uiTsType: string;
  };
}

const DUAL_ENUM_MAPPINGS: readonly RustEnumMapping[] = [
  { rustEnum: "PlatformDto", tsType: "Platform" },
  { rustEnum: "IpcErrorCode", tsType: "IpcErrorCode" },
  { rustEnum: "ApprovalDecisionDto", tsType: "ApprovalDecision", tagField: "kind" },
  { rustEnum: "RevokeTrustTargetDto", tsType: "RevokeTrustTarget", tagField: "kind" },
  { rustEnum: "ProtocolKindDto", tsType: "ProtocolKind" },
  { rustEnum: "ProviderPresetIdDto", tsType: "ProviderPresetId" },
  { rustEnum: "MetadataSourceDto", tsType: "MetadataSource" },
  { rustEnum: "AuthModeDto", tsType: "AuthMode" },
  { rustEnum: "ReasoningEffortDto", tsType: "ReasoningEffort" },
  { rustEnum: "TerminalShellPreferenceDto", tsType: "TerminalShellPreference" },
  { rustEnum: "TerminalShellKindDto", tsType: "TerminalShellKind" },
  { rustEnum: "TerminalShellSyntaxDto", tsType: "TerminalShellSyntax" },
  { rustEnum: "TerminalCwdTrustDto", tsType: "TerminalCwdTrust" },
  { rustEnum: "TerminalCommandStateDto", tsType: "TerminalCommandState", tagField: "kind" },
  { rustEnum: "TerminalStreamEventDto", tsType: "TerminalStreamEvent", tagField: "kind" },
  { rustEnum: "TerminalRegistryEventDto", tsType: "TerminalRegistryEvent", tagField: "kind" },
  { rustEnum: "ChatMessageRoleDto", tsType: "ChatMessageDto", interfaceField: "role" },
  { rustEnum: "RunFinishedOutcomeDto", tsType: "RunFinishedOutcome" },
  { rustEnum: "RewindFileActionDto", tsType: "RewindFileAction" },
  { rustEnum: "StopReasonDto", tsType: "StopReasonDto", tagField: "kind" },
  { rustEnum: "ImageSourceDto", tsType: "ImageSourceDto", tagField: "type" },
  { rustEnum: "ToolResultContentDto", tsType: "ToolResultContentDto", tagField: "type" },
  {
    rustEnum: "ToolCallStatusDto",
    tsType: "ToolCallStatus",
    frontendOnlyVariants: { variants: ["running"], uiTsType: "TimelineToolCallStatus" },
  },
  {
    rustEnum: "TraceStepStatusDto",
    tsType: "TraceStepStatus",
    frontendOnlyVariants: { variants: ["running"], uiTsType: "TimelineStepStatus" },
  },
  { rustEnum: "ToolOutputChannelDto", tsType: "ToolOutputChannel" },
  { rustEnum: "CompactionTriggerKindDto", tsType: "CompactionTriggerKind" },
  { rustEnum: "ContextUsageSourceDto", tsType: "ContextUsageSource" },
  { rustEnum: "CompactSessionOutcomeDto", tsType: "CompactSessionOutcome" },
  { rustEnum: "ChatStreamEvent", tsType: "ChatStreamEvent", tagField: "type" },
];

function stripRustComments(src: string): string {
  let out = "";
  let i = 0;
  let blockDepth = 0;
  while (i < src.length) {
    const ch = src[i] ?? "";
    const next = src[i + 1] ?? "";
    if (blockDepth > 0) {
      if (ch === "/" && next === "*") {
        blockDepth += 1;
        i += 2;
      } else if (ch === "*" && next === "/") {
        blockDepth -= 1;
        i += 2;
      } else {
        if (ch === "\n") out += "\n";
        i += 1;
      }
      continue;
    }
    if (ch === "/" && next === "/") {
      while (i < src.length && src[i] !== "\n") i += 1;
      continue;
    }
    if (ch === "/" && next === "*") {
      blockDepth = 1;
      i += 2;
      continue;
    }
    if (ch === '"') {
      out += ch;
      i += 1;
      while (i < src.length) {
        const c = src[i] ?? "";
        out += c;
        i += 1;
        if (c === "\\" && i < src.length) {
          out += src[i] ?? "";
          i += 1;
        } else if (c === '"') {
          break;
        }
      }
      continue;
    }
    out += ch;
    i += 1;
  }
  return out;
}

function applySerdeRename(variant: string, rule: SerdeRenameRule): string {
  if (!rule) return variant;
  if (rule === "lowercase") return variant.toLowerCase();
  if (rule === "camelCase") {
    return variant.length === 0 ? variant : (variant[0] ?? "").toLowerCase() + variant.slice(1);
  }
  // 与 serde_derive rename_all = "snake_case" / "SCREAMING_SNAKE_CASE" 同口径：在大写字母边界插入下划线。
  let snake = "";
  for (let i = 0; i < variant.length; i += 1) {
    const ch = variant[i] ?? "";
    if (i > 0 && ch >= "A" && ch <= "Z") snake += "_";
    snake += ch.toLowerCase();
  }
  return rule === "SCREAMING_SNAKE_CASE" ? snake.toUpperCase() : snake;
}

function splitTopLevelCommas(body: string): string[] {
  const parts: string[] = [];
  let depth = 0;
  let start = 0;
  for (let i = 0; i < body.length; i += 1) {
    const ch = body[i];
    if (ch === "{" || ch === "(" || ch === "[") depth += 1;
    else if (ch === "}" || ch === ")" || ch === "]") depth = Math.max(0, depth - 1);
    else if (ch === "," && depth === 0) {
      parts.push(body.slice(start, i));
      start = i + 1;
    }
  }
  parts.push(body.slice(start));
  return parts;
}

/** 从 `pub enum` 起始偏移向回收集紧邻它的全部外层 `#[...]` 属性文本（遇到其他语法符号即停，不串扰前置 struct）。 */
function collectPrecedingAttrs(src: string, enumStart: number): string {
  const attrs: string[] = [];
  let pos = enumStart;
  while (pos > 0) {
    while (pos > 0 && /\s/.test(src[pos - 1] ?? "")) pos -= 1;
    if (pos === 0 || src[pos - 1] !== "]") break;
    let depth = 0;
    let i = pos - 1;
    while (i >= 0) {
      if (src[i] === "]") depth += 1;
      else if (src[i] === "[") {
        depth -= 1;
        if (depth === 0) break;
      }
      i -= 1;
    }
    if (i <= 0 || src[i - 1] !== "#") break;
    attrs.push(src.slice(i - 1, pos));
    pos = i - 1;
  }
  return attrs.reverse().join("\n");
}

function extractRustDtoEnums(rustSources: Record<string, string>): Map<string, string[]> {
  const result = new Map<string, string[]>();
  for (const raw of Object.values(rustSources)) {
    const src = stripRustComments(raw);
    const enumRe = /\bpub\s+enum\s+([A-Za-z_][A-Za-z0-9_]*)\s*\{/g;
    for (const match of src.matchAll(enumRe)) {
      const name = match[1];
      if (!name || match.index === undefined) continue;
      const attrs = collectPrecedingAttrs(src, match.index);
      const bodyStart = match.index + match[0].length;
      let depth = 1;
      let i = bodyStart;
      while (i < src.length && depth > 0) {
        if (src[i] === "{") depth += 1;
        else if (src[i] === "}") depth -= 1;
        i += 1;
      }
      const body = src.slice(bodyStart, i - 1);
      const renameAllMatch = /\brename_all\s*=\s*"([^"]+)"/.exec(attrs);
      const rule = (renameAllMatch?.[1] ?? null) as SerdeRenameRule;

      const variants: string[] = [];
      for (const chunk of splitTopLevelCommas(body)) {
        const trimmed = chunk.trim();
        if (!trimmed) continue;
        // 剥离变体前所有 #[...] 属性后再读取变体名
        let cursor = 0;
        let vAttrs = "";
        while (cursor < trimmed.length) {
          while (cursor < trimmed.length && /\s/.test(trimmed[cursor] ?? "")) cursor += 1;
          if (trimmed[cursor] === "#" && trimmed[cursor + 1] === "[") {
            let d = 0;
            const start = cursor;
            cursor += 1;
            while (cursor < trimmed.length) {
              if (trimmed[cursor] === "[") d += 1;
              else if (trimmed[cursor] === "]") {
                d -= 1;
                cursor += 1;
                if (d === 0) break;
                continue;
              }
              cursor += 1;
            }
            vAttrs += trimmed.slice(start, cursor) + "\n";
            continue;
          }
          break;
        }
        const vNameMatch = /^([A-Za-z_][A-Za-z0-9_]*)/.exec(trimmed.slice(cursor));
        if (!vNameMatch?.[1]) continue;
        const vName = vNameMatch[1];
        const explicitRename = /#\[serde\([^)]*\brename\s*=\s*"([^"]+)"/.exec(vAttrs);
        variants.push(explicitRename?.[1] ?? applySerdeRename(vName, rule));
      }
      result.set(name, [...new Set(variants)].sort());
    }
  }
  return result;
}

function buildTsTypeIndex(tsSources: Record<string, string>) {
  const typeAliases = new Map<string, ts.TypeNode>();
  const typeAliasFiles = new Map<string, string>();
  const interfaces = new Map<string, ts.InterfaceDeclaration>();
  const interfaceFiles = new Map<string, string>();
  for (const [file, content] of Object.entries(tsSources)) {
    const sf = ts.createSourceFile(file, content, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS);
    sf.forEachChild((node) => {
      if (ts.isTypeAliasDeclaration(node)) {
        typeAliases.set(node.name.text, node.type);
        typeAliasFiles.set(node.name.text, file);
      } else if (ts.isInterfaceDeclaration(node)) {
        interfaces.set(node.name.text, node);
        interfaceFiles.set(node.name.text, file);
      }
    });
  }

  function collectStringLiterals(node: ts.TypeNode, visited = new Set<string>()): string[] {
    if (ts.isLiteralTypeNode(node) && ts.isStringLiteral(node.literal)) {
      return [node.literal.text];
    }
    if (ts.isUnionTypeNode(node)) {
      return node.types.flatMap((t) => collectStringLiterals(t, visited));
    }
    if (ts.isParenthesizedTypeNode(node)) {
      return collectStringLiterals(node.type, visited);
    }
    if (ts.isTypeReferenceNode(node) && ts.isIdentifier(node.typeName)) {
      const ref = node.typeName.text;
      if (visited.has(ref)) return [];
      const target = typeAliases.get(ref);
      if (!target) return [];
      const next = new Set(visited);
      next.add(ref);
      return collectStringLiterals(target, next);
    }
    return [];
  }

  function collectTaggedValues(node: ts.TypeNode, tagField: string): string[] {
    if (ts.isUnionTypeNode(node)) {
      return node.types.flatMap((t) => collectTaggedValues(t, tagField));
    }
    if (ts.isParenthesizedTypeNode(node)) {
      return collectTaggedValues(node.type, tagField);
    }
    if (ts.isTypeLiteralNode(node)) {
      for (const member of node.members) {
        if (
          ts.isPropertySignature(member) &&
          member.type &&
          ((ts.isIdentifier(member.name) && member.name.text === tagField) ||
            (ts.isStringLiteral(member.name) && member.name.text === tagField))
        ) {
          return collectStringLiterals(member.type);
        }
      }
    }
    return [];
  }

  function resolveVariants(mapping: RustEnumMapping): string[] {
    if (mapping.interfaceField) {
      const iface = interfaces.get(mapping.tsType);
      if (!iface) return [];
      for (const member of iface.members) {
        if (
          ts.isPropertySignature(member) &&
          member.type &&
          ts.isIdentifier(member.name) &&
          member.name.text === mapping.interfaceField
        ) {
          return [...new Set(collectStringLiterals(member.type))].sort();
        }
      }
      return [];
    }
    const alias = typeAliases.get(mapping.tsType);
    if (!alias) return [];
    const raw = mapping.tagField
      ? collectTaggedValues(alias, mapping.tagField)
      : collectStringLiterals(alias);
    return [...new Set(raw)].sort();
  }

  function getTypeFile(name: string): string | undefined {
    return typeAliasFiles.get(name) ?? interfaceFiles.get(name);
  }

  return { resolveVariants, getTypeFile };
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

function extractRustStructCamelFields(
  rustSources: Record<string, string>,
  structName: string,
): string[] {
  for (const raw of Object.values(rustSources)) {
    const src = stripRustComments(raw);
    const re = new RegExp(`\\bpub\\s+struct\\s+${structName}\\s*\\{`);
    const match = re.exec(src);
    if (!match || match.index === undefined) continue;
    const bodyStart = match.index + match[0].length;
    let depth = 1;
    let i = bodyStart;
    while (i < src.length && depth > 0) {
      if (src[i] === "{") depth += 1;
      else if (src[i] === "}") depth -= 1;
      i += 1;
    }
    const body = src.slice(bodyStart, i - 1);
    const fields: string[] = [];
    for (const m of body.matchAll(/\bpub\s+([a-z_][a-z0-9_]*)\s*:/g)) {
      const snake = m[1];
      if (!snake) continue;
      fields.push(snake.replace(/_([a-z0-9])/g, (_, ch: string) => ch.toUpperCase()));
    }
    return [...new Set(fields)].sort();
  }
  return [];
}

function extractTsInterfaceFields(
  tsSources: Record<string, string>,
  interfaceName: string,
): string[] {
  for (const [file, content] of Object.entries(tsSources)) {
    const sf = ts.createSourceFile(file, content, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS);
    const fields: string[] = [];
    sf.forEachChild((node) => {
      if (ts.isInterfaceDeclaration(node) && node.name.text === interfaceName) {
        for (const member of node.members) {
          if (ts.isPropertySignature(member) && ts.isIdentifier(member.name)) {
            fields.push(member.name.text);
          }
        }
      }
    });
    if (fields.length > 0) return [...new Set(fields)].sort();
  }
  return [];
}

function diffDualEnums(
  rustSources: Record<string, string>,
  tsSources: Record<string, string>,
  chatServiceSource: string,
  mappings: readonly RustEnumMapping[],
): string[] {
  const rustEnums = extractRustDtoEnums(rustSources);
  const ipcTsSources = Object.fromEntries(
    Object.entries(tsSources).filter(([file]) => /(?:^|\/)ipc-[^/]+\.ts$/.test(file)),
  );
  const ipcTsIndex = buildTsTypeIndex(ipcTsSources);
  const allTsIndex = buildTsTypeIndex(tsSources);
  const issues: string[] = [];

  const mappedRust = new Set(mappings.map((m) => m.rustEnum));
  for (const name of [...rustEnums.keys()].sort()) {
    if (!mappedRust.has(name)) {
      issues.push(`Rust DTO 新增枚举 ${name} 未登记到 G-09 双端对齐映射表`);
    }
  }

  for (const mapping of mappings) {
    const rustVariants = rustEnums.get(mapping.rustEnum);
    if (!rustVariants || rustVariants.length === 0) {
      issues.push(`Rust DTO 缺少枚举 ${mapping.rustEnum}`);
      continue;
    }
    const ipcVariants = ipcTsIndex.resolveVariants(mapping);
    if (mapping.frontendOnlyVariants) {
      const feOnly = new Set(mapping.frontendOnlyVariants.variants);
      const missingInRust = [...feOnly].filter((v) => !rustVariants.includes(v));
      if (missingInRust.length > 0) {
        issues.push(
          `${mapping.rustEnum} 已移除前端态变体 ${JSON.stringify(missingInRust)}，请清理 frontendOnlyVariants 配置`,
        );
      }
      const expectedIpcVariants = rustVariants.filter((v) => !feOnly.has(v));
      if (JSON.stringify(expectedIpcVariants) !== JSON.stringify(ipcVariants)) {
        issues.push(
          `${mapping.rustEnum} <-> ipc ${mapping.tsType} 失步：期望=${JSON.stringify(expectedIpcVariants)} vs TS=${JSON.stringify(ipcVariants)}`,
        );
      }
      const uiDeclFile = allTsIndex.getTypeFile(mapping.frontendOnlyVariants.uiTsType);
      if (!uiDeclFile || !/(?:^|\/)ui-[^/]+\.ts$/.test(uiDeclFile)) {
        issues.push(
          `${mapping.rustEnum} 的前端态类型 ${mapping.frontendOnlyVariants.uiTsType} 必须声明在 src/types/ui-*.ts 中（实际：${uiDeclFile ?? "缺失"}）`,
        );
      }
      const uiVariants = allTsIndex.resolveVariants({
        rustEnum: mapping.rustEnum,
        tsType: mapping.frontendOnlyVariants.uiTsType,
      });
      if (JSON.stringify(rustVariants) !== JSON.stringify(uiVariants)) {
        issues.push(
          `${mapping.rustEnum} <-> ui ${mapping.frontendOnlyVariants.uiTsType} 失步：Rust=${JSON.stringify(rustVariants)} vs TS=${JSON.stringify(uiVariants)}`,
        );
      }
      continue;
    }
    if (JSON.stringify(rustVariants) !== JSON.stringify(ipcVariants)) {
      issues.push(
        `${mapping.rustEnum} <-> ${mapping.tsType} 失步：Rust=${JSON.stringify(rustVariants)} vs TS=${JSON.stringify(ipcVariants)}`,
      );
    }
  }

  const rustErrorCodes = rustEnums.get("IpcErrorCode") ?? [];
  const runtimeErrorCodes = extractIpcErrorCodes(chatServiceSource);
  if (JSON.stringify(rustErrorCodes) !== JSON.stringify(runtimeErrorCodes)) {
    issues.push(
      `IpcErrorCode 与 src/services/ipc-error.ts#IPC_ERROR_CODES 失步：Rust=${JSON.stringify(rustErrorCodes)} vs ipc-error.ts=${JSON.stringify(runtimeErrorCodes)}`,
    );
  }

  return issues;
}

describe("G-09 双端 DTO 枚举与运行时错误码集合双向扫描", () => {
  it("负向自检：Rust 增删变体、TS 失步、ipc 混入前端态、chat.ts 漏同步或新增未登记枚举均被拦截", () => {
    const sampleRust = {
      "common.rs": [
        '#[serde(rename_all = "SCREAMING_SNAKE_CASE")]',
        "pub enum IpcErrorCode { InvalidInput, ExtraBackendCode }",
        "pub enum UnmappedDto { Foo }",
      ].join("\n"),
      "provider.rs": [
        '#[serde(rename_all = "camelCase")]',
        "pub struct PrecedingStruct { pub ok: bool }",
        '#[serde(rename_all = "snake_case")]',
        "pub enum AuthModeDto { ApiKey, Bearer }",
        "pub enum ProtocolKindDto {",
        '  #[serde(rename = "anthropic_messages")] AnthropicMessages,',
        '  #[serde(rename = "openai_responses")] OpenAiResponses,',
        "}",
      ].join("\n"),
      "session.rs": [
        '#[serde(rename_all = "snake_case")]',
        "pub enum ToolCallStatusDto { Running, Completed, Error }",
        '#[serde(rename_all = "snake_case")]',
        "pub enum TraceStepStatusDto { Running, Completed, Failed }",
      ].join("\n"),
    };
    const sampleTs = {
      "ipc-common.ts": 'export type IpcErrorCode = "INVALID_INPUT";\n',
      "ipc-provider.ts":
        'export type AuthMode = "api_key" | "bearer";\nexport type ProtocolKind = "anthropic_messages";\n',
      "ipc-chat.ts": [
        'export type ToolCallStatus = "running" | "completed" | "error";',
        'export type TraceStepStatus = "completed" | "failed";',
        // 故意将应归属 ui-*.ts 的前端态类型误放进 ipc-chat.ts，验证文件归属检查拦截。
        'export type TimelineStepStatus = "running" | TraceStepStatus;',
      ].join("\n"),
      "ui-chat.ts": 'export type TimelineToolCallStatus = "completed" | "error";\n',
    };
    const sampleService = 'const IPC_ERROR_CODES = new Set(["INVALID_INPUT"]);\n';
    const subset: RustEnumMapping[] = [
      { rustEnum: "IpcErrorCode", tsType: "IpcErrorCode" },
      { rustEnum: "AuthModeDto", tsType: "AuthMode" },
      { rustEnum: "ProtocolKindDto", tsType: "ProtocolKind" },
      {
        rustEnum: "ToolCallStatusDto",
        tsType: "ToolCallStatus",
        frontendOnlyVariants: { variants: ["running"], uiTsType: "TimelineToolCallStatus" },
      },
      {
        rustEnum: "TraceStepStatusDto",
        tsType: "TraceStepStatus",
        frontendOnlyVariants: { variants: ["running"], uiTsType: "TimelineStepStatus" },
      },
    ];
    const issues = diffDualEnums(sampleRust, sampleTs, sampleService, subset);
    expect(issues.some((i) => i.includes("UnmappedDto"))).toBe(true);
    expect(issues.some((i) => i.includes("IpcErrorCode <-> IpcErrorCode"))).toBe(true);
    expect(issues.some((i) => i.includes("AuthModeDto"))).toBe(false);
    expect(issues.some((i) => i.includes("ProtocolKindDto <-> ProtocolKind"))).toBe(true);
    expect(issues.some((i) => i.includes("ToolCallStatusDto <-> ipc ToolCallStatus"))).toBe(true);
    expect(issues.some((i) => i.includes("ToolCallStatusDto <-> ui TimelineToolCallStatus"))).toBe(
      true,
    );
    expect(
      issues.some((i) => i.includes("TimelineStepStatus 必须声明在 src/types/ui-*.ts 中")),
    ).toBe(true);
    expect(issues.some((i) => i.includes("IPC_ERROR_CODES"))).toBe(true);
  });

  it("真仓断言：crates/agent-runtime/src/dto 全部 33 个 pub enum、AppInfo 与 src/types 与 src/services/ipc-error.ts 100% 一致", () => {
    expect(Object.keys(RUST_DTO_SOURCES).length).toBeGreaterThanOrEqual(7);
    expect(Object.keys(TS_TYPE_SOURCES).length).toBeGreaterThanOrEqual(6);
    // G-03：src/types/ 下所有文件均须遵循 ipc-*.ts 或 ui-*.ts 命名，防止绕过类型分层。
    const unnamedTypes = Object.keys(TS_TYPE_SOURCES).filter(
      (file) => !/(?:^|\/)(?:ipc|ui)-[^/]+\.ts$/.test(file),
    );
    expect(unnamedTypes, "src/types/ 仅允许 ipc-*.ts 与 ui-*.ts 命名").toEqual([]);
    expect(
      diffDualEnums(RUST_DTO_SOURCES, TS_TYPE_SOURCES, IPC_ERROR_SERVICE_SOURCE, DUAL_ENUM_MAPPINGS),
    ).toEqual([]);
    const ipcTsSources = Object.fromEntries(
      Object.entries(TS_TYPE_SOURCES).filter(([file]) => /(?:^|\/)ipc-[^/]+\.ts$/.test(file)),
    );
    expect(extractTsInterfaceFields(ipcTsSources, "AppInfo")).toEqual(
      extractRustStructCamelFields(RUST_DTO_SOURCES, "AppInfo"),
    );
    for (const structName of [
      "SessionSummaryDto",
      "SessionCostSummaryDto",
      "SessionDetailDto",
      "TraceStepDto",
      "SessionCompactionDto",
    ]) {
      expect(extractTsInterfaceFields(ipcTsSources, structName), `${structName} 字段集合漂移`).toEqual(
        extractRustStructCamelFields(RUST_DTO_SOURCES, structName),
      );
    }
  });
});

// ---- G-09（扩展）：crates/agent-runtime/src/dto 全部 pub struct 字段名与必填/可选/可空双向扫描（T-111） ----

interface RustStructMapping {
  rustStruct: string;
  tsType: string;
  /** "dto" 为 Rust 序列化下发（或双向传输）结构体；"input" 为仅由前端构造传入 Rust 反序列化的入参结构体。 */
  kind: "dto" | "input";
  /**
   * 仅用于 kind="input"：Rust 带有 #[serde(default)] 兜底，但 TS 侧刻意声明为必填以强制调用方显式传值
   * （如 SetMaxStepsInput.maxSteps: number | null、SaveProviderProfileInput.syncedModels: string[]）。
   */
  strictRequiredInputs?: readonly string[];
  /** 若 Rust 侧含 #[serde(flatten)] 字段，填 TS 交叉类型中应组合的类型名（如 ChatStreamEnvelope & ChatStreamEvent）。 */
  flattenedType?: string;
}

interface RustStructFieldInfo {
  wireName: string;
  isOption: boolean;
  hasDefault: boolean;
  skipSerializingIf: boolean;
}

interface RustStructDef {
  fields: Map<string, RustStructFieldInfo>;
  flattenedCount: number;
}

interface TsStructFieldInfo {
  optional: boolean;
  nullable: boolean;
}

interface TsStructDef {
  fields: Map<string, TsStructFieldInfo>;
  intersectedTypes: string[];
}

const DUAL_STRUCT_MAPPINGS: readonly RustStructMapping[] = [
  // common.rs (2)
  { rustStruct: "AppInfo", tsType: "AppInfo", kind: "dto" },
  { rustStruct: "IpcError", tsType: "IpcError", kind: "dto" },
  // approval.rs (2)
  { rustStruct: "ResolveApprovalInput", tsType: "ResolveApprovalInput", kind: "input" },
  { rustStruct: "ResolveApprovalAck", tsType: "ResolveApprovalAck", kind: "dto" },
  // model_catalog.rs (5)
  { rustStruct: "FlatModelPricingDto", tsType: "FlatModelPricingDto", kind: "dto" },
  { rustStruct: "ContextPricingTierDto", tsType: "ContextPricingTierDto", kind: "dto" },
  { rustStruct: "ModelPricingDto", tsType: "ModelPricingDto", kind: "dto" },
  { rustStruct: "ModelOverrideDto", tsType: "ModelOverrideDto", kind: "dto" },
  { rustStruct: "ResolvedModelMetaDto", tsType: "ResolvedModelMetaDto", kind: "dto" },
  // policy.rs (6)
  { rustStruct: "CommandPrefixRuleDto", tsType: "CommandPrefixRuleDto", kind: "dto" },
  { rustStruct: "WorkspaceExtraDirDto", tsType: "WorkspaceExtraDirDto", kind: "dto" },
  { rustStruct: "WorkspaceTrustEntryDto", tsType: "WorkspaceTrustEntryDto", kind: "dto" },
  { rustStruct: "SecurityPolicyDto", tsType: "SecurityPolicyDto", kind: "dto" },
  { rustStruct: "SaveSecurityPolicyInput", tsType: "SaveSecurityPolicyInput", kind: "input" },
  { rustStruct: "RevokeWorkspaceTrustInput", tsType: "RevokeWorkspaceTrustInput", kind: "input" },
  // provider.rs (17)
  { rustStruct: "ProviderPresetDto", tsType: "ProviderPresetDto", kind: "dto" },
  { rustStruct: "CustomConnectionDto", tsType: "CustomConnectionDto", kind: "dto" },
  { rustStruct: "ProviderProfileDto", tsType: "ProviderProfileDto", kind: "dto" },
  { rustStruct: "ModelRefDto", tsType: "ModelRefDto", kind: "dto" },
  { rustStruct: "RuntimeStatusDto", tsType: "RuntimeStatusDto", kind: "dto" },
  {
    rustStruct: "SaveProviderProfileInput",
    tsType: "SaveProviderProfileInput",
    kind: "input",
    strictRequiredInputs: ["syncedModels", "customModels", "modelOverrides"],
  },
  { rustStruct: "DeleteProviderProfileInput", tsType: "DeleteProviderProfileInput", kind: "input" },
  { rustStruct: "SetActiveModelInput", tsType: "SetActiveModelInput", kind: "input" },
  {
    rustStruct: "SetReasoningEffortInput",
    tsType: "SetReasoningEffortInput",
    kind: "input",
    strictRequiredInputs: ["effort"],
  },
  { rustStruct: "SetModelFavoriteInput", tsType: "SetModelFavoriteInput", kind: "input" },
  {
    rustStruct: "SetMaxStepsInput",
    tsType: "SetMaxStepsInput",
    kind: "input",
    strictRequiredInputs: ["maxSteps"],
  },
  { rustStruct: "SetCompactionSettingsInput", tsType: "SetCompactionSettingsInput", kind: "input" },
  { rustStruct: "SyncProviderModelsInput", tsType: "SyncProviderModelsInput", kind: "input" },
  { rustStruct: "SyncProviderModelsResult", tsType: "SyncProviderModelsResult", kind: "dto" },
  { rustStruct: "RefreshProviderModelsInput", tsType: "RefreshProviderModelsInput", kind: "input" },
  { rustStruct: "TestProviderModelInput", tsType: "TestProviderModelInput", kind: "input" },
  { rustStruct: "TestProviderModelResult", tsType: "TestProviderModelResult", kind: "dto" },
  // compaction.rs (4)
  { rustStruct: "SessionCompactionDto", tsType: "SessionCompactionDto", kind: "dto" },
  { rustStruct: "ContextStatusDto", tsType: "ContextStatusDto", kind: "dto" },
  { rustStruct: "CompactSessionInput", tsType: "CompactSessionInput", kind: "input" },
  { rustStruct: "CompactSessionResultDto", tsType: "CompactSessionResultDto", kind: "dto" },
  // session.rs (21)
  { rustStruct: "SendMessageInput", tsType: "SendMessageInput", kind: "input" },
  { rustStruct: "StartRunAck", tsType: "StartRunAck", kind: "dto" },
  { rustStruct: "CancelRunInput", tsType: "CancelRunInput", kind: "input" },
  { rustStruct: "CancelRunAck", tsType: "CancelRunAck", kind: "dto" },
  { rustStruct: "SessionIdInput", tsType: "SessionIdInput", kind: "input" },
  { rustStruct: "RenameSessionInput", tsType: "RenameSessionInput", kind: "input" },
  { rustStruct: "SetSessionWorkspaceInput", tsType: "SetSessionWorkspaceInput", kind: "input" },
  { rustStruct: "SetSessionApprovalModeInput", tsType: "SetSessionApprovalModeInput", kind: "input" },
  { rustStruct: "SessionSummaryDto", tsType: "SessionSummaryDto", kind: "dto" },
  { rustStruct: "SessionCostSummaryDto", tsType: "SessionCostSummaryDto", kind: "dto" },
  { rustStruct: "DeleteSessionAck", tsType: "DeleteSessionAck", kind: "dto" },
  { rustStruct: "TokenUsageDto", tsType: "TokenUsageDto", kind: "dto" },
  { rustStruct: "ChatMessageDto", tsType: "ChatMessageDto", kind: "dto" },
  { rustStruct: "RewindSessionInput", tsType: "RewindSessionInput", kind: "input" },
  { rustStruct: "RewindAffectedFileDto", tsType: "RewindAffectedFileDto", kind: "dto" },
  { rustStruct: "RewindPreviewDto", tsType: "RewindPreviewDto", kind: "dto" },
  { rustStruct: "RewindSessionResultDto", tsType: "RewindSessionResultDto", kind: "dto" },
  { rustStruct: "SessionDetailDto", tsType: "SessionDetailDto", kind: "dto" },
  { rustStruct: "ToolOutputDto", tsType: "ToolOutputDto", kind: "dto" },
  { rustStruct: "TraceToolCallDto", tsType: "TraceToolCallDto", kind: "dto" },
  { rustStruct: "TraceStepDto", tsType: "TraceStepDto", kind: "dto" },
  // stream.rs (2)
  { rustStruct: "PartialUsageDto", tsType: "PartialTokenUsageDto", kind: "dto" },
  {
    rustStruct: "ChatStreamEnvelope",
    tsType: "ChatStreamEnvelope",
    kind: "dto",
    flattenedType: "ChatStreamEvent",
  },
  // terminal.rs (10)
  { rustStruct: "TerminalShellOptionDto", tsType: "TerminalShellOptionDto", kind: "dto" },
  { rustStruct: "TerminalShellsDto", tsType: "TerminalShellsDto", kind: "dto" },
  {
    rustStruct: "SetTerminalShellInput",
    tsType: "SetTerminalShellInput",
    kind: "input",
    strictRequiredInputs: ["shell"],
  },
  { rustStruct: "TerminalSessionDto", tsType: "TerminalSessionDto", kind: "dto" },
  { rustStruct: "TerminalSnapshotDto", tsType: "TerminalSnapshotDto", kind: "dto" },
  { rustStruct: "TerminalCreateInput", tsType: "TerminalCreateInput", kind: "input" },
  { rustStruct: "TerminalAttachInput", tsType: "TerminalAttachInput", kind: "input" },
  { rustStruct: "TerminalWriteInput", tsType: "TerminalWriteInput", kind: "input" },
  { rustStruct: "TerminalResizeInput", tsType: "TerminalResizeInput", kind: "input" },
  { rustStruct: "TerminalCloseInput", tsType: "TerminalCloseInput", kind: "input" },
];

function splitTopLevelStructFields(body: string): string[] {
  const parts: string[] = [];
  let depth = 0;
  let angle = 0;
  let inString = false;
  let start = 0;
  for (let i = 0; i < body.length; i += 1) {
    const ch = body[i];
    if (inString) {
      if (ch === "\\") {
        i += 1;
      } else if (ch === '"') {
        inString = false;
      }
      continue;
    }
    if (ch === '"') {
      inString = true;
      continue;
    }
    if (ch === "{" || ch === "(" || ch === "[") depth += 1;
    else if (ch === "}" || ch === ")" || ch === "]") depth = Math.max(0, depth - 1);
    else if (ch === "<" && depth === 0) angle += 1;
    else if (ch === ">" && depth === 0) angle = Math.max(0, angle - 1);
    else if (ch === "," && depth === 0 && angle === 0) {
      parts.push(body.slice(start, i));
      start = i + 1;
    }
  }
  parts.push(body.slice(start));
  return parts;
}

function snakeToCamel(name: string): string {
  return name.replace(/_([a-z0-9])/g, (_, ch: string) => ch.toUpperCase());
}

function extractRustDtoStructs(rustSources: Record<string, string>): Map<string, RustStructDef> {
  const result = new Map<string, RustStructDef>();
  for (const raw of Object.values(rustSources)) {
    const src = stripRustComments(raw);
    const structRe = /\bpub\s+struct\s+([A-Za-z_][A-Za-z0-9_]*)\s*\{/g;
    for (const match of src.matchAll(structRe)) {
      const name = match[1];
      if (!name || match.index === undefined) continue;
      const structAttrs = collectPrecedingAttrs(src, match.index);
      const renameAllMatch = /\brename_all\s*=\s*"([^"]+)"/.exec(structAttrs);
      const renameAll = renameAllMatch?.[1] ?? null;
      const bodyStart = match.index + match[0].length;
      let depth = 1;
      let i = bodyStart;
      while (i < src.length && depth > 0) {
        if (src[i] === "{") depth += 1;
        else if (src[i] === "}") depth -= 1;
        i += 1;
      }
      const body = src.slice(bodyStart, i - 1);
      const fields = new Map<string, RustStructFieldInfo>();
      let flattenedCount = 0;

      for (const chunk of splitTopLevelStructFields(body)) {
        const trimmed = chunk.trim();
        if (!trimmed) continue;
        let cursor = 0;
        let fieldAttrs = "";
        while (cursor < trimmed.length) {
          while (cursor < trimmed.length && /\s/.test(trimmed[cursor] ?? "")) cursor += 1;
          if (trimmed[cursor] === "#" && trimmed[cursor + 1] === "[") {
            let d = 0;
            let inStr = false;
            const attrStart = cursor;
            cursor += 1;
            while (cursor < trimmed.length) {
              const c = trimmed[cursor];
              if (inStr) {
                if (c === "\\") cursor += 2;
                else {
                  if (c === '"') inStr = false;
                  cursor += 1;
                }
                continue;
              }
              if (c === '"') {
                inStr = true;
                cursor += 1;
                continue;
              }
              if (c === "[") d += 1;
              else if (c === "]") {
                d -= 1;
                cursor += 1;
                if (d === 0) break;
                continue;
              }
              cursor += 1;
            }
            fieldAttrs += trimmed.slice(attrStart, cursor) + "\n";
            continue;
          }
          break;
        }
        const decl = trimmed.slice(cursor);
        const fieldMatch = /^pub\s+([a-z_][a-z0-9_]*)\s*:\s*([\s\S]+)$/.exec(decl);
        if (!fieldMatch?.[1] || !fieldMatch[2]) continue;
        const rustName = fieldMatch[1];
        const rustType = fieldMatch[2].trim();
        if (/#\[serde\([^)]*\bflatten\b/.test(fieldAttrs)) {
          flattenedCount += 1;
          continue;
        }
        const explicitRename = /#\[serde\([^)]*\brename\s*=\s*"([^"]+)"/.exec(fieldAttrs)?.[1];
        const wireName =
          explicitRename ?? (renameAll === "camelCase" ? snakeToCamel(rustName) : rustName);
        fields.set(wireName, {
          wireName,
          isOption: /^Option\s*</.test(rustType),
          hasDefault: /#\[serde\([^)]*\bdefault\b/.test(fieldAttrs),
          skipSerializingIf: /#\[serde\([^)]*\bskip_serializing_if\s*=/.test(fieldAttrs),
        });
      }
      result.set(name, { fields, flattenedCount });
    }
  }
  return result;
}

function isTsNullType(node: ts.TypeNode | undefined): boolean {
  if (!node) return false;
  if (node.kind === ts.SyntaxKind.NullKeyword) return true;
  if (ts.isLiteralTypeNode(node) && node.literal.kind === ts.SyntaxKind.NullKeyword) return true;
  if (ts.isParenthesizedTypeNode(node)) return isTsNullType(node.type);
  if (ts.isUnionTypeNode(node)) return node.types.some((t) => isTsNullType(t));
  return false;
}

function collectTsObjectProperties(
  members: ts.NodeArray<ts.TypeElement>,
  out: Map<string, TsStructFieldInfo>,
): void {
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
    });
  }
}

function extractTsStructDefs(tsSources: Record<string, string>): Map<string, TsStructDef> {
  const result = new Map<string, TsStructDef>();
  for (const [file, content] of Object.entries(tsSources)) {
    const sf = ts.createSourceFile(file, content, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS);
    sf.forEachChild((node) => {
      if (ts.isInterfaceDeclaration(node)) {
        const fields = new Map<string, TsStructFieldInfo>();
        collectTsObjectProperties(node.members, fields);
        result.set(node.name.text, { fields, intersectedTypes: [] });
      } else if (ts.isTypeAliasDeclaration(node) && ts.isIntersectionTypeNode(node.type)) {
        const fields = new Map<string, TsStructFieldInfo>();
        const intersectedTypes: string[] = [];
        for (const branch of node.type.types) {
          if (ts.isTypeLiteralNode(branch)) {
            collectTsObjectProperties(branch.members, fields);
          } else if (ts.isTypeReferenceNode(branch) && ts.isIdentifier(branch.typeName)) {
            intersectedTypes.push(branch.typeName.text);
          }
        }
        result.set(node.name.text, { fields, intersectedTypes });
      }
    });
  }
  return result;
}

function diffDualStructs(
  rustSources: Record<string, string>,
  tsSources: Record<string, string>,
  mappings: readonly RustStructMapping[],
): string[] {
  const rustStructs = extractRustDtoStructs(rustSources);
  const ipcTsSources = Object.fromEntries(
    Object.entries(tsSources).filter(([file]) => /(?:^|\/)ipc-[^/]+\.ts$/.test(file)),
  );
  const tsStructs = extractTsStructDefs(ipcTsSources);
  const issues: string[] = [];

  const mappedRust = new Set(mappings.map((m) => m.rustStruct));
  for (const name of [...rustStructs.keys()].sort()) {
    if (!mappedRust.has(name)) {
      issues.push(`Rust DTO 新增结构体 ${name} 未登记到 G-09 结构体对齐映射表`);
    }
  }

  for (const mapping of mappings) {
    const rDef = rustStructs.get(mapping.rustStruct);
    if (!rDef) {
      issues.push(`Rust DTO 缺少结构体 ${mapping.rustStruct}`);
      continue;
    }
    const tDef = tsStructs.get(mapping.tsType);
    if (!tDef) {
      issues.push(`src/types/ipc-*.ts 缺少类型 ${mapping.tsType}（对应 Rust ${mapping.rustStruct}）`);
      continue;
    }

    if (rDef.flattenedCount > 0) {
      if (!mapping.flattenedType || !tDef.intersectedTypes.includes(mapping.flattenedType)) {
        issues.push(
          `${mapping.rustStruct} <-> ${mapping.tsType} 缺少 #[serde(flatten)] 对应的交叉类型 ${mapping.flattenedType ?? "<未登记>"}`,
        );
      }
    } else if (mapping.flattenedType) {
      issues.push(
        `${mapping.rustStruct} 无 #[serde(flatten)] 字段，请移除冗余 flattenedType=${mapping.flattenedType}`,
      );
    }

    const rKeys = [...rDef.fields.keys()].sort();
    const tKeys = [...tDef.fields.keys()].sort();
    if (JSON.stringify(rKeys) !== JSON.stringify(tKeys)) {
      issues.push(
        `${mapping.rustStruct} <-> ${mapping.tsType} 字段集合失步：Rust=${JSON.stringify(rKeys)} vs TS=${JSON.stringify(tKeys)}`,
      );
      continue;
    }

    const strictSet = new Set(mapping.strictRequiredInputs ?? []);
    for (const strictField of strictSet) {
      const rf = rDef.fields.get(strictField);
      const tf = tDef.fields.get(strictField);
      if (!rf || !tf || !rf.hasDefault || tf.optional) {
        issues.push(
          `${mapping.rustStruct}.${strictField} 的 strictRequiredInputs 豁免已失效（须满足 Rust #[serde(default)] 且 TS 必填）`,
        );
      }
    }

    for (const key of rKeys) {
      const rf = rDef.fields.get(key);
      const tf = tDef.fields.get(key);
      if (!rf || !tf) continue;

      if (mapping.kind === "dto") {
        if (rf.skipSerializingIf) {
          if (!tf.optional || tf.nullable) {
            issues.push(
              `${mapping.rustStruct}.${key} 在 Rust 含 skip_serializing_if，TS ${mapping.tsType}.${key} 必须标记为可选 (?) 且非 null`,
            );
          }
        } else if (rf.isOption) {
          if (tf.optional || !tf.nullable) {
            issues.push(
              `${mapping.rustStruct}.${key} 为无 skip_serializing_if 的 Option<T>，TS ${mapping.tsType}.${key} 须为必填且可空 (| null)`,
            );
          }
        } else if (tf.optional || tf.nullable) {
          issues.push(
            `${mapping.rustStruct}.${key} 为 Rust 必填非空字段，TS ${mapping.tsType}.${key} 不应标为可选 (?) 或可空 (| null)`,
          );
        }
      } else {
        if (tf.optional && !rf.hasDefault) {
          issues.push(
            `TS ${mapping.tsType}.${key} 标为可选 (?)，但 Rust ${mapping.rustStruct}.${key} 缺少 #[serde(default)]`,
          );
        }
        if (tf.nullable && !rf.isOption) {
          issues.push(
            `TS ${mapping.tsType}.${key} 允许 null，但 Rust ${mapping.rustStruct}.${key} 非 Option<T>`,
          );
        }
        if (rf.hasDefault && !tf.optional && !strictSet.has(key)) {
          issues.push(
            `Rust ${mapping.rustStruct}.${key} 含 #[serde(default)]，但 TS ${mapping.tsType}.${key} 标为必填且未在 strictRequiredInputs 登记`,
          );
        }
        if (rf.isOption && !rf.hasDefault && (tf.optional || !tf.nullable)) {
          issues.push(
            `Rust ${mapping.rustStruct}.${key} 为无 default 的 Option<T>，TS ${mapping.tsType}.${key} 须为必填可空 (| null)`,
          );
        }
      }
    }
  }

  return issues;
}

describe("G-09 双端 DTO 结构体字段与可选/可空语义全量双向扫描", () => {
  it("负向自检：Rust 新增未登记结构体、字段名漂移、skip_serializing_if/Option/default 可选性与可空性失步、flatten 缺失均被拦截", () => {
    const sampleRust = {
      "demo.rs": [
        '#[serde(rename_all = "camelCase")]',
        "pub struct UnregisteredDto { pub ok: bool }",
        '#[serde(rename_all = "camelCase")]',
        "pub struct SampleOutputDto {",
        "  pub required_id: String,",
        '  #[serde(default, skip_serializing_if = "Option::is_none")]',
        "  pub omitted_note: Option<String>,",
        "  pub nullable_code: Option<String>,",
        "  pub items: BTreeMap<String, u64>,",
        "}",
        '#[serde(rename_all = "camelCase")]',
        "pub struct SampleInput {",
        "  pub target_id: String,",
        "  #[serde(default)]",
        "  pub extra_flag: Option<bool>,",
        "}",
        '#[serde(rename_all = "camelCase")]',
        "pub struct SampleEnvelope {",
        "  pub seq: u64,",
        "  #[serde(flatten)]",
        "  pub event: SampleEvent,",
        "}",
      ].join("\n"),
    };
    const sampleTs = {
      "ipc-demo.ts": [
        "export interface SampleOutputDto {",
        "  requiredId: string | null;",
        "  omittedNote: string;",
        "  nullableCode?: string;",
        "  items: Record<string, number>;",
        "}",
        "export interface SampleInput {",
        "  targetId?: string | null;",
        "  extraFlag: boolean | null;",
        "}",
        "export interface SampleEnvelope {",
        "  seq: number;",
        "}",
      ].join("\n"),
    };
    const subset: RustStructMapping[] = [
      { rustStruct: "SampleOutputDto", tsType: "SampleOutputDto", kind: "dto" },
      { rustStruct: "SampleInput", tsType: "SampleInput", kind: "input" },
      {
        rustStruct: "SampleEnvelope",
        tsType: "SampleEnvelope",
        kind: "dto",
        flattenedType: "SampleEvent",
      },
    ];
    const issues = diffDualStructs(sampleRust, sampleTs, subset);
    expect(issues.some((i) => i.includes("UnregisteredDto"))).toBe(true);
    expect(issues.some((i) => i.includes("SampleOutputDto.requiredId"))).toBe(true);
    expect(issues.some((i) => i.includes("SampleOutputDto.omittedNote"))).toBe(true);
    expect(issues.some((i) => i.includes("SampleOutputDto.nullableCode"))).toBe(true);
    expect(issues.some((i) => i.includes("SampleOutputDto.items"))).toBe(false);
    expect(issues.some((i) => i.includes("SampleInput.targetId 标为可选"))).toBe(true);
    expect(issues.some((i) => i.includes("SampleInput.targetId 允许 null"))).toBe(true);
    expect(issues.some((i) => i.includes("SampleInput.extraFlag"))).toBe(true);
    expect(issues.some((i) => i.includes("SampleEnvelope") && i.includes("flatten"))).toBe(true);
  });

  it("真仓断言：crates/agent-runtime/src/dto 全部 66 个 pub struct 与 src/types/ipc-*.ts 字段名及可选/可空语义 100% 一致", () => {
    expect(DUAL_STRUCT_MAPPINGS.length).toBeGreaterThanOrEqual(66);
    expect(diffDualStructs(RUST_DTO_SOURCES, TS_TYPE_SOURCES, DUAL_STRUCT_MAPPINGS)).toEqual([]);
  });
});
