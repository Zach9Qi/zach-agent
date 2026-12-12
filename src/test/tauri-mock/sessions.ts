// 会话生命周期、工作区绑定、上下文压缩、审批裁决与会话回退处理器。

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
import {
  cloneWorkspaceTrust,
  hasControlChar,
  invalidInput,
  validateWorkspacePath,
} from "./defaults";
import { concludeRun, isSessionRunning, listSortedSessions, sendEnvelope } from "./session-stream";
import type { MockRuntimeContext } from "./types";

function resolveRewindPreviewOverride(
  ctx: MockRuntimeContext,
  messageId: string,
): Partial<RewindPreviewDto> | undefined {
  const dynamic = ctx.hooks?.getDynamicRewindPreviews?.();
  return dynamic?.[messageId] ?? ctx.config.rewindPreviews?.[messageId];
}

export function handleListSessions(ctx: MockRuntimeContext): Promise<SessionSummaryDto[]> {
  const snapshot = listSortedSessions(ctx);
  const intercepted = ctx.hooks?.interceptListSessions?.(snapshot);
  return intercepted ?? Promise.resolve(snapshot);
}

export function handleGetSessionDetail(
  ctx: MockRuntimeContext,
  input: SessionIdInput | undefined,
): Promise<SessionDetailDto> {
  if (!input || !input.sessionId.trim()) {
    return Promise.reject(invalidInput("sessionId 不能为空"));
  }
  const found = ctx.sessions.get(input.sessionId);
  if (!found) {
    return Promise.reject(invalidInput(`会话 \`${input.sessionId}\` 不存在`));
  }
  const active = isSessionRunning(ctx, found.id);
  const rawMessages = ctx.messagesBySession.get(found.id) ?? [];
  const messages = ctx.normalizeAssistantStatusOnDetail
    ? rawMessages.map((m) => ({
        ...m,
        ...(m.role === "assistant" ? { status: "completed" as const } : {}),
      }))
    : [...rawMessages];
  const ctxStatus = ctx.contextStatusBySession.get(found.id);
  const snapshot: SessionDetailDto = {
    session: { ...found, isActive: active },
    messages,
    isActive: active,
    compactions: [...(ctx.compactionsBySession.get(found.id) ?? [])],
    ...(ctxStatus ? { contextStatus: { ...ctxStatus } } : {}),
  };
  const intercepted = ctx.hooks?.interceptGetSessionDetail?.(input.sessionId, snapshot);
  return intercepted ?? Promise.resolve(snapshot);
}

export function handleRenameSession(
  ctx: MockRuntimeContext,
  input: RenameSessionInput | undefined,
): Promise<SessionSummaryDto> {
  if (!input || !input.sessionId.trim()) {
    return Promise.reject(invalidInput("sessionId 不能为空"));
  }
  const trimmed = input.title.trim();
  if (!trimmed) return Promise.reject(invalidInput("会话标题不能为空"));
  if (Array.from(trimmed).length > 120) {
    return Promise.reject(invalidInput("会话标题不能超过 120 个字符"));
  }
  if (hasControlChar(trimmed)) {
    return Promise.reject(invalidInput("会话标题不能包含控制字符"));
  }
  const found = ctx.sessions.get(input.sessionId);
  if (!found) {
    return Promise.reject(invalidInput(`会话 \`${input.sessionId}\` 不存在`));
  }
  const updated: SessionSummaryDto = {
    ...found,
    title: trimmed,
    isActive: isSessionRunning(ctx, found.id),
  };
  ctx.sessions.set(found.id, updated);
  return Promise.resolve(updated);
}

export function handleDeleteSession(
  ctx: MockRuntimeContext,
  input: SessionIdInput | undefined,
): Promise<DeleteSessionAck> {
  if (!input || !input.sessionId.trim()) {
    return Promise.reject(invalidInput("sessionId 不能为空"));
  }
  if (isSessionRunning(ctx, input.sessionId)) {
    return Promise.reject({
      code: "RUN_ALREADY_ACTIVE",
      message: "会话正在生成中，无法删除",
      retryable: false,
    });
  }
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
  if (!input || !input.sessionId.trim()) {
    return Promise.reject(invalidInput("sessionId 不能为空"));
  }
  if (input.focus !== undefined && input.focus !== null) {
    if (hasControlChar(input.focus) || Array.from(input.focus.trim()).length > 1000) {
      return Promise.reject(invalidInput("focus 参数非法"));
    }
  }
  if (isSessionRunning(ctx, input.sessionId)) {
    return Promise.reject({
      code: "RUN_ALREADY_ACTIVE",
      message: "会话正在生成中，无法压缩上下文",
      retryable: false,
    });
  }
  const found = ctx.sessions.get(input.sessionId);
  if (!found) {
    return Promise.reject(invalidInput(`会话 \`${input.sessionId}\` 不存在`));
  }
  const ctxStatus = ctx.contextStatusBySession.get(found.id);
  const detail: SessionDetailDto = {
    session: { ...found, isActive: false },
    messages: [...(ctx.messagesBySession.get(found.id) ?? [])],
    isActive: false,
    compactions: [...(ctx.compactionsBySession.get(found.id) ?? [])],
    ...(ctxStatus ? { contextStatus: { ...ctxStatus } } : {}),
  };
  return Promise.resolve({ status: "skipped", detail });
}

export function handleSetSessionWorkspace(
  ctx: MockRuntimeContext,
  input: SetSessionWorkspaceInput | undefined,
): Promise<SessionSummaryDto> {
  if (!input || !input.sessionId.trim()) {
    return Promise.reject(invalidInput("sessionId 不能为空"));
  }
  if (isSessionRunning(ctx, input.sessionId)) {
    return Promise.reject({
      code: "RUN_ALREADY_ACTIVE",
      message: "会话正在生成中，无法修改工作区绑定",
      retryable: false,
    });
  }
  const found = ctx.sessions.get(input.sessionId);
  if (!found) {
    return Promise.reject(invalidInput(`会话 \`${input.sessionId}\` 不存在`));
  }
  let nextWorkspace: string | undefined;
  if (input.workspaceRoot !== null && input.workspaceRoot !== undefined) {
    const wsErr = validateWorkspacePath(input.workspaceRoot, ctx.invalidWorkspaces);
    if (wsErr) return Promise.reject(wsErr);
    nextWorkspace = input.workspaceRoot.trim();
  }
  // ADR-0012 第 3 节：更新工作区绑定不改变 updatedAtMs。
  const updated: SessionSummaryDto = {
    id: found.id,
    title: found.title,
    approvalMode: found.approvalMode,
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
  if (!input || !input.sessionId.trim()) {
    return Promise.reject(invalidInput("sessionId 不能为空"));
  }
  if (isSessionRunning(ctx, input.sessionId)) {
    return Promise.reject({
      code: "RUN_ALREADY_ACTIVE",
      message: "会话正在生成中，无法修改审批模式",
      retryable: false,
    });
  }
  const found = ctx.sessions.get(input.sessionId);
  if (!found) {
    return Promise.reject(invalidInput(`会话 \`${input.sessionId}\` 不存在`));
  }
  const updated: SessionSummaryDto = {
    ...found,
    approvalMode: input.approvalMode,
    isActive: isSessionRunning(ctx, found.id),
  };
  ctx.sessions.set(found.id, updated);
  return Promise.resolve(updated);
}

export function handleResolveApproval(
  ctx: MockRuntimeContext,
  input: ResolveApprovalInput | undefined,
): Promise<ResolveApprovalAck> {
  if (!input || !input.sessionId.trim() || !input.runId.trim() || !input.toolUseId.trim()) {
    return Promise.reject(invalidInput("审批决议参数不完整"));
  }
  const planned = ctx.resolveApprovalOutcomes.shift();
  if (planned?.error) return Promise.reject(planned.error);
  if (ctx.streamMode === "manual") {
    return Promise.resolve({ resolved: planned?.resolved ?? true });
  }
  const run = ctx.runs.get(input.runId);
  const activeMatch = run !== undefined && run.sessionId === input.sessionId && !run.finished;
  const resolved = planned?.resolved ?? activeMatch;
  const approvalKey = `${input.runId}:${input.toolUseId}`;
  if (resolved && activeMatch) {
    if (input.decision.kind === "approve_and_remember" && input.decision.scope === "workspace") {
      const targetOptionId = input.decision.optionId;
      const matchedOption = (ctx.pendingApprovalOptions.get(approvalKey) ?? []).find(
        (opt) => opt.optionId === targetOptionId,
      );
      const wsKey = ctx.sessions.get(input.sessionId)?.workspaceRoot;
      if (matchedOption && wsKey) {
        const nextTrust = cloneWorkspaceTrust(ctx.policy.workspaceTrust);
        const existing = nextTrust[wsKey] ?? {
          commandPrefixes: [],
          extraDirs: [],
          allowedTools: [],
        };
        const p = matchedOption.payload;
        if (p.kind === "command_prefix") {
          if (
            !existing.commandPrefixes.some(
              (rule) =>
                rule.shell === p.shell &&
                rule.prefix.length === p.prefix.length &&
                rule.prefix.every((seg, i) => seg === p.prefix[i]),
            )
          ) {
            existing.commandPrefixes.push({ shell: p.shell, prefix: [...p.prefix] });
          }
        } else if (p.kind === "external_directory") {
          const dirIdx = existing.extraDirs.findIndex((d) => d.canonicalDir === p.canonicalDir);
          if (dirIdx >= 0) {
            const prevDir = existing.extraDirs[dirIdx];
            if (prevDir && p.access === "write") {
              prevDir.access = "write";
            }
          } else {
            existing.extraDirs.push({ canonicalDir: p.canonicalDir, access: p.access });
          }
        } else if (p.kind === "tool") {
          if (!existing.allowedTools.includes(p.toolName)) {
            existing.allowedTools.push(p.toolName);
          }
        }
        nextTrust[wsKey] = existing;
        ctx.policy = { ...ctx.policy, workspaceTrust: nextTrust };
      }
    }
    if (planned?.autoEmit !== false && run) {
      const approved = input.decision.kind !== "deny";
      const denyFeedback =
        input.decision.kind === "deny" ? input.decision.feedback?.trim() : undefined;
      const resolvedReason =
        planned?.reason ?? (approved ? undefined : denyFeedback || "用户拒绝了本次工具调用");
      const matchedStepIndex = ctx.pendingApprovalSteps.get(approvalKey) ?? 0;
      ctx.pendingApprovalSteps.delete(approvalKey);
      ctx.pendingApprovalOptions.delete(approvalKey);
      sendEnvelope(ctx, run, {
        sessionId: run.sessionId,
        runId: run.runId,
        seq: run.seq++,
        type: "approval_resolved",
        stepIndex: matchedStepIndex,
        toolUseId: input.toolUseId,
        approved,
        ...(resolvedReason !== undefined ? { reason: resolvedReason } : {}),
      });
    }
  }
  return Promise.resolve({ resolved });
}

export function handleCancelRun(
  ctx: MockRuntimeContext,
  input: CancelRunInput | undefined,
): Promise<CancelRunAck> {
  if (ctx.streamMode === "manual") {
    return Promise.resolve({ accepted: true });
  }
  if (!input) return Promise.resolve({ accepted: false });
  for (const run of ctx.runs.values()) {
    const matchSession = run.sessionId === input.sessionId;
    const matchRun = !input.runId || run.runId === input.runId;
    if (matchSession && matchRun && !run.finished) {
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
  if (!input || !input.sessionId.trim() || !input.messageId.trim()) {
    return Promise.reject(invalidInput("sessionId 与 messageId 不能为空"));
  }
  if (isSessionRunning(ctx, input.sessionId)) {
    return Promise.reject({
      code: "RUN_ALREADY_ACTIVE",
      message: "会话正在生成中，无法预览回退",
      retryable: false,
    });
  }
  if (!ctx.sessions.has(input.sessionId)) {
    return Promise.reject(invalidInput(`会话 \`${input.sessionId}\` 不存在`));
  }
  const list = ctx.messagesBySession.get(input.sessionId) ?? [];
  const targetIdx = list.findIndex((m) => m.id === input.messageId);
  const target = targetIdx >= 0 ? list[targetIdx] : undefined;
  if (!target || target.role !== "user") {
    return Promise.reject(invalidInput("目标消息不存在或不是用户消息"));
  }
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
  const intercepted = ctx.hooks?.interceptPreviewRewind?.(preview);
  return intercepted ?? Promise.resolve(preview);
}

export function handleRewindSession(
  ctx: MockRuntimeContext,
  input: RewindSessionInput | undefined,
): Promise<RewindSessionResultDto> {
  if (!input || !input.sessionId.trim() || !input.messageId.trim()) {
    return Promise.reject(invalidInput("sessionId 与 messageId 不能为空"));
  }
  if (isSessionRunning(ctx, input.sessionId)) {
    return Promise.reject({
      code: "RUN_ALREADY_ACTIVE",
      message: "会话正在生成中，无法执行回退",
      retryable: false,
    });
  }
  if (ctx.config.rewindError) return Promise.reject(ctx.config.rewindError);
  const session = ctx.sessions.get(input.sessionId);
  if (!session) {
    return Promise.reject(invalidInput(`会话 \`${input.sessionId}\` 不存在`));
  }
  const list = ctx.messagesBySession.get(input.sessionId) ?? [];
  const targetIdx = list.findIndex((m) => m.id === input.messageId);
  const target = targetIdx >= 0 ? list[targetIdx] : undefined;
  if (!target || target.role !== "user") {
    return Promise.reject(invalidInput("目标消息不存在或不是用户消息"));
  }
  const remaining = list.slice(0, targetIdx);
  ctx.messagesBySession.set(input.sessionId, remaining);
  const lastTs =
    remaining.length > 0
      ? (remaining[remaining.length - 1]?.createdAtMs ?? session.createdAtMs)
      : session.createdAtMs;
  const updatedSession: SessionSummaryDto = {
    ...session,
    updatedAtMs: Math.max(session.createdAtMs, lastTs),
    isActive: false,
  };
  ctx.sessions.set(input.sessionId, updatedSession);
  const override = resolveRewindPreviewOverride(ctx, input.messageId);
  const files = override?.affectedFiles ?? [];
  return Promise.resolve({
    detail: {
      session: updatedSession,
      messages: ctx.normalizeAssistantStatusOnDetail
        ? remaining.map((m) => ({
            ...m,
            ...(m.role === "assistant" && !m.status ? { status: "completed" as const } : {}),
          }))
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
