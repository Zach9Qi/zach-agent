// 会话生命周期、工作区绑定、上下文压缩、审批裁决与会话回退的薄命令 stub。

import type {
  CancelRunAck,
  CancelRunInput,
  CompactSessionInput,
  CompactSessionResultDto,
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
  SetSessionApprovalModeInput,
  SetSessionWorkspaceInput,
} from "../../types/ipc-chat";
import type {
  EffectivePromptPreviewDto,
  GetEffectivePromptPreviewInput,
  ListPresetsResultDto,
  SetSessionPresetInput,
} from "../../types/ipc-prompts";
import { cloneDto, invalidInput } from "./defaults";
import { concludeRun, isSessionRunning, listSortedSessions, sendEnvelope } from "./session-stream";
import type { MockRuntimeContext } from "./types";

function resolveRewindPreviewOverride(
  ctx: MockRuntimeContext,
  messageId: string,
): Partial<RewindPreviewDto> | undefined {
  return ctx.hooks?.getDynamicRewindPreviews?.()?.[messageId] ?? ctx.config.rewindPreviews?.[messageId];
}

export function handleListSessions(ctx: MockRuntimeContext): Promise<SessionSummaryDto[]> {
  const snapshot = listSortedSessions(ctx);
  return ctx.hooks?.interceptListSessions?.(snapshot) ?? Promise.resolve(snapshot);
}

export function handleGetSessionDetail(
  ctx: MockRuntimeContext,
  input: SessionIdInput | undefined,
): Promise<SessionDetailDto> {
  const found = input?.sessionId ? ctx.sessions.get(input.sessionId) : undefined;
  if (!found) return Promise.reject(invalidInput(`会话 \`${input?.sessionId ?? ""}\` 不存在`));
  const active = isSessionRunning(ctx, found.id);
  const rawMessages = ctx.messagesBySession.get(found.id) ?? [];
  const messages = ctx.normalizeAssistantStatusOnDetail
    ? rawMessages.map((m) => ({ ...m, ...(m.role === "assistant" ? { status: "completed" as const } : {}) }))
    : [...rawMessages];
  const ctxStatus = ctx.contextStatusBySession.get(found.id);
  const snapshot: SessionDetailDto = {
    session: { ...found, isActive: active },
    messages,
    isActive: active,
    compactions: [...(ctx.compactionsBySession.get(found.id) ?? [])],
    ...(ctxStatus ? { contextStatus: { ...ctxStatus } } : {}),
  };
  return ctx.hooks?.interceptGetSessionDetail?.(found.id, snapshot) ?? Promise.resolve(snapshot);
}

export function handleRenameSession(
  ctx: MockRuntimeContext,
  input: RenameSessionInput | undefined,
): Promise<SessionSummaryDto> {
  const found = input?.sessionId ? ctx.sessions.get(input.sessionId) : undefined;
  if (!found || !input) return Promise.reject(invalidInput("会话不存在"));
  const updated: SessionSummaryDto = {
    ...found,
    title: input.title.trim(),
    isActive: isSessionRunning(ctx, found.id),
  };
  ctx.sessions.set(found.id, updated);
  return Promise.resolve(updated);
}

export function handleDeleteSession(
  ctx: MockRuntimeContext,
  input: SessionIdInput | undefined,
): Promise<DeleteSessionAck> {
  if (!input?.sessionId) return Promise.resolve({ deleted: false });
  const deleted = ctx.sessions.delete(input.sessionId);
  ctx.messagesBySession.delete(input.sessionId);
  ctx.compactionsBySession.delete(input.sessionId);
  ctx.contextStatusBySession.delete(input.sessionId);
  return Promise.resolve({ deleted });
}

export function handleCompactSession(
  ctx: MockRuntimeContext,
  input: CompactSessionInput | undefined,
): Promise<CompactSessionResultDto> {
  const found = input?.sessionId ? ctx.sessions.get(input.sessionId) : undefined;
  if (!found) return Promise.reject(invalidInput("会话不存在"));
  const ctxStatus = ctx.contextStatusBySession.get(found.id);
  return Promise.resolve({
    status: "skipped",
    detail: {
      session: { ...found, isActive: false },
      messages: [...(ctx.messagesBySession.get(found.id) ?? [])],
      isActive: false,
      compactions: [...(ctx.compactionsBySession.get(found.id) ?? [])],
      ...(ctxStatus ? { contextStatus: { ...ctxStatus } } : {}),
    },
  });
}

export function handleSetSessionWorkspace(
  ctx: MockRuntimeContext,
  input: SetSessionWorkspaceInput | undefined,
): Promise<SessionSummaryDto> {
  const found = input?.sessionId ? ctx.sessions.get(input.sessionId) : undefined;
  if (!found) return Promise.reject(invalidInput("会话不存在"));
  const nextWorkspace = input?.workspaceRoot?.trim() || undefined;
  const updated: SessionSummaryDto = {
    id: found.id,
    title: found.title,
    approvalMode: found.approvalMode,
    ...(found.presetId !== undefined ? { presetId: found.presetId } : {}),
    ...(found.model !== undefined ? { model: found.model } : {}),
    ...(nextWorkspace !== undefined ? { workspaceRoot: nextWorkspace } : {}),
    createdAtMs: found.createdAtMs,
    updatedAtMs: found.updatedAtMs,
    isActive: isSessionRunning(ctx, found.id),
  };
  ctx.sessions.set(found.id, updated);
  return Promise.resolve(updated);
}

export function handleSetSessionApprovalMode(
  ctx: MockRuntimeContext,
  input: SetSessionApprovalModeInput | undefined,
): Promise<SessionSummaryDto> {
  const found = input?.sessionId ? ctx.sessions.get(input.sessionId) : undefined;
  if (!found || !input) return Promise.reject(invalidInput("会话不存在"));
  const updated: SessionSummaryDto = {
    ...found,
    approvalMode: input.approvalMode,
    isActive: isSessionRunning(ctx, found.id),
  };
  ctx.sessions.set(found.id, updated);
  return Promise.resolve(updated);
}

export function handleListPresets(ctx: MockRuntimeContext): Promise<ListPresetsResultDto> {
  return Promise.resolve(cloneDto(ctx.presets));
}

export function handleSetSessionPreset(
  ctx: MockRuntimeContext,
  input: SetSessionPresetInput | undefined,
): Promise<SessionSummaryDto> {
  const found = input?.sessionId ? ctx.sessions.get(input.sessionId) : undefined;
  if (!found || !input) return Promise.reject(invalidInput("会话不存在"));
  if (isSessionRunning(ctx, found.id)) {
    return Promise.reject({ code: "RUN_ALREADY_ACTIVE", message: `会话 \`${found.id}\` 正在生成中，无法切换角色预设`, retryable: false });
  }
  if (input.presetId !== undefined && input.presetId !== null && input.presetId.trim() === "") {
    return Promise.reject(invalidInput("preset_id 不能为空或纯空白"));
  }
  const nextPreset = input.presetId?.trim() || undefined;
  if (nextPreset !== undefined && !ctx.presets.presets.some((p) => p.id === nextPreset)) {
    return Promise.reject(invalidInput(`角色预设 \`${nextPreset}\` 不存在或未启用`));
  }
  const updated: SessionSummaryDto = { ...found, isActive: false };
  if (nextPreset === undefined) {
    delete updated.presetId;
  } else {
    updated.presetId = nextPreset;
  }
  ctx.sessions.set(found.id, updated);
  return Promise.resolve(updated);
}

export function handleGetEffectivePromptPreview(
  ctx: MockRuntimeContext,
  input: GetEffectivePromptPreviewInput | undefined,
): Promise<EffectivePromptPreviewDto> {
  if (ctx.config.effectivePromptPreview) return Promise.resolve(cloneDto(ctx.config.effectivePromptPreview));
  const session = input?.sessionId ? ctx.sessions.get(input.sessionId) : undefined;
  if (input?.sessionId && !session) return Promise.reject(invalidInput(`会话 \`${input.sessionId}\` 不存在`));
  const presetId = session ? session.presetId : (input?.presetId ?? undefined);
  const workspaceRoot = session ? session.workspaceRoot : (input?.workspaceRoot ?? undefined);
  const approvalMode = session ? session.approvalMode : (input?.approvalMode ?? ctx.policy.defaultMode);
  const preset = presetId ? ctx.presets.presets.find((p) => p.id === presetId) : undefined;
  const workspaceTrusted = Boolean(workspaceRoot && ctx.policy.workspaceTrust[workspaceRoot]?.contentTrust === "trusted");
  return Promise.resolve({
    cacheKey: "mock-cache-key",
    ...(presetId !== undefined ? { requestedPresetId: presetId } : {}),
    ...(preset ? { effectivePreset: cloneDto(preset) } : {}),
    ...(workspaceRoot !== undefined ? { workspaceRoot } : {}),
    workspaceTrusted,
    externalInstructionsEnabled: true,
    approvalMode,
    localDate: "2026-12-14",
    effectiveTools: [],
    segments: [
      { kind: "static", text: "核心行为与安全底线", estimatedTokens: 64, blockCount: 1 },
      { kind: "session", text: preset ? `## Preset: ${preset.name} (${preset.id})` : "", estimatedTokens: preset ? 24 : 0, blockCount: preset ? 1 : 0 },
      { kind: "dynamic", text: `日期：2026-12-14`, estimatedTokens: 16, blockCount: 1 },
    ],
    breakdown: { l0CoreTokens: 64, presetTokens: preset ? 24 : 0, profileTokens: 0, globalRulesTokens: 0, workspaceRulesTokens: 0, skillIndexTokens: 0, dynamicTailTokens: 16, totalTokens: preset ? 104 : 80 },
    sources: [],
    diagnostics: [],
  });
}

export function handleResolveApproval(
  ctx: MockRuntimeContext,
  input: ResolveApprovalInput | undefined,
): Promise<ResolveApprovalAck> {
  if (!input?.sessionId || !input.runId || !input.toolUseId) {
    return Promise.reject(invalidInput("审批决议参数不完整"));
  }
  const planned = ctx.resolveApprovalOutcomes.shift();
  if (planned?.error) return Promise.reject(planned.error);
  if (ctx.streamMode === "manual") return Promise.resolve({ resolved: planned?.resolved ?? true });

  const run = ctx.runs.get(input.runId);
  const activeMatch = run !== undefined && run.sessionId === input.sessionId && !run.finished;
  const resolved = planned?.resolved ?? activeMatch;
  const approvalKey = `${input.runId}:${input.toolUseId}`;
  if (resolved && activeMatch) {
    if (input.decision.kind === "approve_and_remember" && input.decision.scope === "workspace") {
      const targetOptionId = input.decision.optionId;
      const matched = (ctx.pendingApprovalOptions.get(approvalKey) ?? []).find((o) => o.optionId === targetOptionId);
      const wsKey = ctx.sessions.get(input.sessionId)?.workspaceRoot;
      if (matched && wsKey) {
        const nextTrust = cloneDto(ctx.policy.workspaceTrust);
        const existing = nextTrust[wsKey] ?? { commandPrefixes: [], extraDirs: [], allowedTools: [] };
        if (matched.payload.kind === "tool" && !existing.allowedTools.includes(matched.payload.toolName)) {
          existing.allowedTools.push(matched.payload.toolName);
        }
        nextTrust[wsKey] = existing;
        ctx.policy = { ...ctx.policy, workspaceTrust: nextTrust };
      }
    }
    if (planned?.autoEmit !== false && run) {
      const approved = input.decision.kind !== "deny";
      const denyFeedback = input.decision.kind === "deny" ? input.decision.feedback?.trim() : undefined;
      const reason = planned?.reason ?? (approved ? undefined : denyFeedback || "用户拒绝了本次工具调用");
      const stepIndex = ctx.pendingApprovalSteps.get(approvalKey) ?? 0;
      ctx.pendingApprovalSteps.delete(approvalKey);
      ctx.pendingApprovalOptions.delete(approvalKey);
      sendEnvelope(ctx, run, {
        sessionId: run.sessionId,
        runId: run.runId,
        seq: run.seq++,
        type: "approval_resolved",
        stepIndex,
        toolUseId: input.toolUseId,
        approved,
        ...(reason !== undefined ? { reason } : {}),
      });
    }
  }
  return Promise.resolve({ resolved });
}

export function handleCancelRun(
  ctx: MockRuntimeContext,
  input: CancelRunInput | undefined,
): Promise<CancelRunAck> {
  if (ctx.streamMode === "manual") return Promise.resolve({ accepted: true });
  if (!input) return Promise.resolve({ accepted: false });
  for (const run of ctx.runs.values()) {
    if (run.sessionId === input.sessionId && (!input.runId || run.runId === input.runId) && !run.finished) {
      concludeRun(ctx, run, "cancelled");
      return Promise.resolve({ accepted: true });
    }
  }
  return Promise.resolve({ accepted: false });
}

export function handlePreviewRewind(
  ctx: MockRuntimeContext,
  input: RewindSessionInput | undefined,
): Promise<RewindPreviewDto> {
  if (!input?.sessionId || !input.messageId) return Promise.reject(invalidInput("参数不完整"));
  const list = ctx.messagesBySession.get(input.sessionId) ?? [];
  const targetIdx = list.findIndex((m) => m.id === input.messageId);
  const target = targetIdx >= 0 ? list[targetIdx] : undefined;
  if (!target) return Promise.reject(invalidInput("目标消息不存在"));
  const removedUserTurns = list.slice(targetIdx).filter((m) => m.role === "user").length;
  const preview: RewindPreviewDto = {
    sessionId: input.sessionId,
    messageId: input.messageId,
    targetContent: target.content,
    removedUserTurns,
    subsequentUserTurns: Math.max(0, removedUserTurns - 1),
    affectedFiles: [],
    hasTerminalExec: false,
    ...resolveRewindPreviewOverride(ctx, input.messageId),
  };
  return ctx.hooks?.interceptPreviewRewind?.(preview) ?? Promise.resolve(preview);
}

export function handleRewindSession(
  ctx: MockRuntimeContext,
  input: RewindSessionInput | undefined,
): Promise<RewindSessionResultDto> {
  if (ctx.config.rewindError) return Promise.reject(ctx.config.rewindError);
  const session = input?.sessionId ? ctx.sessions.get(input.sessionId) : undefined;
  if (!session || !input) return Promise.reject(invalidInput("会话不存在"));
  const list = ctx.messagesBySession.get(input.sessionId) ?? [];
  const targetIdx = list.findIndex((m) => m.id === input.messageId);
  const target = targetIdx >= 0 ? list[targetIdx] : undefined;
  if (!target) return Promise.reject(invalidInput("目标消息不存在"));
  const remaining = list.slice(0, targetIdx);
  ctx.messagesBySession.set(input.sessionId, remaining);
  const lastTs = remaining.at(-1)?.createdAtMs ?? session.createdAtMs;
  const updatedSession: SessionSummaryDto = { ...session, updatedAtMs: Math.max(session.createdAtMs, lastTs), isActive: false };
  ctx.sessions.set(input.sessionId, updatedSession);
  const files = resolveRewindPreviewOverride(ctx, input.messageId)?.affectedFiles ?? [];
  return Promise.resolve({
    detail: {
      session: updatedSession,
      messages: ctx.normalizeAssistantStatusOnDetail
        ? remaining.map((m) => ({ ...m, ...(m.role === "assistant" && !m.status ? { status: "completed" as const } : {}) }))
        : [...remaining],
      isActive: false,
      compactions: [],
    },
    restoredPrompt: target.content,
    restoredFileCount: files.filter((f) => f.action === "restore").length,
    deletedFileCount: files.filter((f) => f.action === "delete").length,
    skippedUnrestorableCount: files.filter((f) => f.action === "unrestorable").length,
  });
}
