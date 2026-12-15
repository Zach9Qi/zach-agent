// 对话流式推流状态机与 send_message 薄命令 stub。

import type { ChatStreamEnvelope, ResumeSessionInput, RunFinishedOutcome, SendMessageInput, SessionAttachmentDto, SessionSummaryDto, SkipRetryWaitAck, SkipRetryWaitInput, StartRunAck } from "../../types/ipc-chat";
import type { IpcError } from "../../types/ipc-common";
import { invalidInput, parseChannelToken, recordRecentModel } from "./defaults";
import type { ActiveMockRun, MockRuntimeContext, MockSendPlan } from "./types";

const outcomesByCtx = new WeakMap<MockRuntimeContext, Map<string, RunFinishedOutcome>>();
const pendingRetryByRun = new WeakMap<ActiveMockRun, { stepIndex: number; attemptIndex: number }>();

function outcomeMap(ctx: MockRuntimeContext): Map<string, RunFinishedOutcome> {
  let map = outcomesByCtx.get(ctx);
  if (!map) { map = new Map(); outcomesByCtx.set(ctx, map); }
  return map;
}

export function clearMockSessionOutcome(ctx: MockRuntimeContext, sessionId: string): void {
  outcomesByCtx.get(ctx)?.delete(sessionId);
}

export function isMockResumable(ctx: MockRuntimeContext, sessionId: string): boolean {
  if (isSessionRunning(ctx, sessionId)) return false;
  const last = (ctx.messagesBySession.get(sessionId) ?? []).at(-1);
  if (!last) return false;
  const outcome = outcomesByCtx.get(ctx)?.get(sessionId);
  if (outcome !== undefined) return outcome !== "completed";
  if (last.role === "user") return true;
  return last.status === "failed" || last.status === "cancelled" || last.status === "max_steps_exceeded";
}

export function isSessionRunning(ctx: MockRuntimeContext, sessionId: string): boolean {
  for (const run of ctx.runs.values()) {
    if (run.sessionId === sessionId && !run.finished) return true;
  }
  return false;
}

export function listSortedSessions(ctx: MockRuntimeContext): SessionSummaryDto[] {
  return [...ctx.sessions.values()]
    .map((s) => ({ ...s, isActive: s.isActive || isSessionRunning(ctx, s.id) }))
    .sort((a, b) => b.updatedAtMs - a.updatedAtMs || b.createdAtMs - a.createdAtMs || a.id.localeCompare(b.id));
}

function persistAssistantBuffer(ctx: MockRuntimeContext, run: ActiveMockRun, outcome: RunFinishedOutcome, finishedAtMs: number): void {
  if (run.assistantText.length === 0 || !ctx.sessions.has(run.sessionId)) return;
  const list = ctx.messagesBySession.get(run.sessionId) ?? [];
  list.push({ id: `mock-asst-${++ctx.messageCounter}`, role: "assistant", content: run.assistantText, createdAtMs: finishedAtMs, status: outcome });
  ctx.messagesBySession.set(run.sessionId, list);
  const existing = ctx.sessions.get(run.sessionId);
  if (existing) ctx.sessions.set(run.sessionId, { ...existing, updatedAtMs: Math.max(existing.updatedAtMs, finishedAtMs) });
}

export function sendEnvelope(
  ctx: MockRuntimeContext,
  run: ActiveMockRun,
  envelope: ChatStreamEnvelope,
): void {
  if (envelope.runId === run.runId) run.seq = Math.max(run.seq, envelope.seq + 1);
  if (envelope.type === "text_delta") {
    run.assistantText += envelope.delta;
    run.lastStepIndex = envelope.stepIndex;
    run.lastStepFinished = false;
  } else if (envelope.type === "step_retry_scheduled") {
    if (envelope.resetDraft) run.assistantText = "";
    pendingRetryByRun.set(run, { stepIndex: envelope.stepIndex, attemptIndex: envelope.attemptIndex });
    run.lastStepIndex = envelope.stepIndex;
    run.lastStepFinished = false;
  } else if (envelope.type === "step_retry_resolved") {
    pendingRetryByRun.delete(run);
    run.lastStepIndex = envelope.stepIndex;
    run.lastStepFinished = false;
  } else if (
    envelope.type === "step_started" ||
    envelope.type === "step_attempt_failed" ||
    envelope.type === "model_progress" ||
    envelope.type === "model_finished" ||
    envelope.type === "thinking_delta" ||
    envelope.type === "redacted_thinking" ||
    envelope.type === "tool_call_started" ||
    envelope.type === "tool_output_delta" ||
    envelope.type === "tool_call_finished"
  ) {
    run.lastStepIndex = envelope.stepIndex;
    run.lastStepFinished = false;
  } else if (envelope.type === "approval_requested") {
    ctx.pendingApprovalSteps.set(`${run.runId}:${envelope.toolUseId}`, envelope.stepIndex);
    ctx.pendingApprovalOptions.set(`${run.runId}:${envelope.toolUseId}`, envelope.rememberOptions.map((o) => ({ ...o })));
    run.lastStepIndex = envelope.stepIndex;
    run.lastStepFinished = false;
  } else if (envelope.type === "approval_resolved") {
    ctx.pendingApprovalSteps.delete(`${run.runId}:${envelope.toolUseId}`);
    ctx.pendingApprovalOptions.delete(`${run.runId}:${envelope.toolUseId}`);
  } else if (envelope.type === "step_finished") {
    pendingRetryByRun.delete(run);
    run.lastStepIndex = envelope.stepIndex;
    run.lastStepFinished = true;
  } else if (envelope.type === "run_finished" && ctx.streamMode === "manual") {
    run.finished = true;
    pendingRetryByRun.delete(run);
    outcomeMap(ctx).set(run.sessionId, envelope.outcome);
    persistAssistantBuffer(ctx, run, envelope.outcome, envelope.finishedAtMs);
  }
  ctx.pushPacket(run.channelId, { message: envelope });
}

export function concludeRun(ctx: MockRuntimeContext, run: ActiveMockRun, outcome: RunFinishedOutcome, error?: IpcError): void {
  if (run.finished) return;
  run.finished = true;
  pendingRetryByRun.delete(run);
  for (const timer of run.timers) ctx.clearTimer(timer);
  run.timers.length = 0;
  const finishedAtMs = Date.now();
  outcomeMap(ctx).set(run.sessionId, outcome);
  persistAssistantBuffer(ctx, run, outcome, finishedAtMs);
  sendEnvelope(ctx, run, { sessionId: run.sessionId, runId: run.runId, seq: run.seq++, type: "run_finished", outcome, usage: { inputTokens: 16, outputTokens: 24 }, finishedAtMs, ...(error ? { error } : {}) });
  ctx.pushPacket(run.channelId, { end: true });
}

function scheduleAutoStream(
  ctx: MockRuntimeContext,
  run: ActiveMockRun,
  plan: Extract<MockSendPlan, { kind: "stream" }>,
  committedUser?: { messageId: string; turnSeq: number; createdAtMs: number },
): void {
  const { sessionId, runId } = run;
  let elapsed = 0;
  run.timers.push(ctx.scheduleTimer(() => {
    if (run.finished) return;
    sendEnvelope(ctx, run, { sessionId, runId, seq: run.seq++, type: "run_started" });
    if (committedUser) {
      sendEnvelope(ctx, run, { sessionId, runId, seq: run.seq++, type: "user_message_committed", ...committedUser });
    }
    sendEnvelope(ctx, run, { sessionId, runId, seq: run.seq++, type: "step_started", stepIndex: 0, ...(ctx.status.activeModel ? { model: ctx.status.activeModel } : {}) });
  }, 0));
  for (const chunk of plan.chunks) {
    elapsed += chunk.delayMs ?? 15;
    run.timers.push(ctx.scheduleTimer(() => {
      if (run.finished) return;
      if (chunk.thinking !== undefined) sendEnvelope(ctx, run, { sessionId, runId, seq: run.seq++, type: "thinking_delta", stepIndex: 0, blockIndex: 0, delta: chunk.thinking });
      if (chunk.delta !== undefined) sendEnvelope(ctx, run, { sessionId, runId, seq: run.seq++, type: "text_delta", stepIndex: 0, blockIndex: 0, delta: chunk.delta });
      if (chunk.event !== undefined) sendEnvelope(ctx, run, { sessionId, runId, seq: run.seq++, ...chunk.event });
    }, elapsed));
  }
  if (!plan.holdOpen) {
    run.timers.push(ctx.scheduleTimer(() => {
      if (run.finished) return;
      if (!run.lastStepFinished) {
        sendEnvelope(ctx, run, {
          sessionId, runId, seq: run.seq++, type: "step_finished", stepIndex: run.lastStepIndex,
          durationMs: elapsed + 15, usage: { inputTokens: 12, outputTokens: plan.chunks.length },
          stopReason: { kind: "end_turn" }, model: ctx.status.activeModel ?? "claude-sonnet-4-5",
        });
      }
      concludeRun(ctx, run, plan.outcome ?? "completed", plan.error);
    }, elapsed + 15));
  }
}

export function handleSendMessage(
  ctx: MockRuntimeContext,
  args: Record<string, unknown>,
): Promise<StartRunAck> {
  const input = args.input as SendMessageInput | undefined;
  const incomingAttachments = input?.attachments ?? [];
  if (!input || (!input.content.trim() && incomingAttachments.length === 0)) {
    return Promise.reject(invalidInput("消息内容不能为空"));
  }
  const activeProfile = ctx.status.profiles.find((p) => p.id === ctx.status.activeProfileId) ?? null;
  if (!activeProfile || !ctx.status.activeModel) {
    return Promise.reject(invalidInput("尚未配置激活的模型连接"));
  }
  if (!activeProfile.apiKeyConfigured) {
    return Promise.reject({ code: "MISSING_API_KEY", message: `未配置「${activeProfile.name}」的 API Key`, retryable: false });
  }

  const plan =
    ctx.streamMode === "auto"
      ? (ctx.sendPlans.shift() ?? { kind: "stream" as const, chunks: [{ delayMs: 20, delta: `已收到：${input.content}` }] })
      : undefined;
  if (plan?.kind === "reject") return Promise.reject(plan.error);

  const { token: channelToken, id: channelId } = parseChannelToken(args.onEvent);
  const sessionId = input.sessionId ?? (plan?.kind === "stream" ? plan.sessionId : undefined) ?? `sess-${++ctx.sessionCounter}`;
  const effectiveWorkspaceRoot = input.sessionId
    ? ctx.sessions.get(sessionId)?.workspaceRoot
    : input.workspaceRoot?.trim() || undefined;
  const existingSession = input.sessionId ? ctx.sessions.get(sessionId) : undefined;
  if (input.presetId !== undefined && input.presetId !== null && input.presetId.trim() === "") {
    return Promise.reject(invalidInput("preset_id 不能为空或纯空白"));
  }
  const requestedPresetId = input.presetId?.trim() || undefined;
  if (existingSession && requestedPresetId !== undefined && requestedPresetId !== existingSession.presetId) {
    return Promise.reject(invalidInput("已有会话不能在 send_message 中传入不同的 presetId，请调用 set_session_preset"));
  }
  const effectivePresetId = existingSession ? existingSession.presetId : (requestedPresetId ?? ctx.presets.defaultPresetId);

  const createdAttachments: SessionAttachmentDto[] = [];
  for (const att of incomingAttachments) {
    if (att.kind === "blob_ref") {
      const staged = ctx.stagedBlobs.get(att.sha256);
      if (!staged) {
        return Promise.reject(invalidInput(`引用的预暂存图片 \`${att.sha256}\` 不存在或已过期`));
      }
      createdAttachments.push({ ...staged });
    } else {
      const sha256 = (++ctx.attachmentCounter).toString(16).padStart(64, "0");
      createdAttachments.push({
        sha256,
        mediaType: att.mediaType,
        byteSize: Math.floor((att.base64Data.length * 3) / 4),
        width: 64,
        height: 64,
      });
    }
  }

  const now = Date.now();
  if (!ctx.sessions.has(sessionId)) {
    const firstLine = input.content.trim().split(/\r?\n/)[0]?.trim() ?? "";
    const fallbackTitle = incomingAttachments.length > 0 ? "图片消息" : "新对话";
    ctx.sessions.set(sessionId, {
      id: sessionId,
      title: Array.from(firstLine).slice(0, 48).join("") || fallbackTitle,
      model: ctx.status.activeModel,
      ...(effectiveWorkspaceRoot !== undefined ? { workspaceRoot: effectiveWorkspaceRoot } : {}),
      approvalMode: input.approvalMode ?? ctx.policy.defaultMode,
      ...(effectivePresetId !== undefined ? { presetId: effectivePresetId } : {}),
      createdAtMs: now,
      updatedAtMs: now,
      isActive: false,
    });
    ctx.messagesBySession.set(sessionId, []);
  } else {
    const existing = ctx.sessions.get(sessionId);
    if (existing) ctx.sessions.set(sessionId, { ...existing, updatedAtMs: Math.max(existing.updatedAtMs, now) });
  }

  const history = ctx.messagesBySession.get(sessionId) ?? [];
  const committedUserId = `mock-user-${++ctx.messageCounter}`;
  const turnSeq = history.length;
  history.push({
    id: committedUserId,
    role: "user",
    content: input.content,
    createdAtMs: now,
    ...(createdAttachments.length > 0 ? { attachments: createdAttachments } : {}),
  });
  ctx.messagesBySession.set(sessionId, history);

  clearMockSessionOutcome(ctx, sessionId);
  const runId = (plan?.kind === "stream" ? plan.runId : undefined) ?? `run-${++ctx.runCounter}`;
  const run: ActiveMockRun = {
    sessionId, runId, channelId, seq: 0, finished: false, assistantText: "", lastStepIndex: 0, lastStepFinished: false, timers: [],
  };
  ctx.runs.set(runId, run);
  ctx.channels.set(runId, channelToken);
  ctx.status = { ...ctx.status, recentModels: recordRecentModel(ctx.status.recentModels, activeProfile.id, ctx.status.activeModel) };

  if (ctx.streamMode === "auto" && plan?.kind === "stream") {
    scheduleAutoStream(ctx, run, plan, { messageId: committedUserId, turnSeq, createdAtMs: now });
  }

  const ackWorkspace = ctx.sessions.get(sessionId)?.workspaceRoot ?? effectiveWorkspaceRoot;
  const ackApprovalMode = ctx.sessions.get(sessionId)?.approvalMode ?? ctx.policy.defaultMode;
  const ackPresetId = ctx.sessions.get(sessionId)?.presetId ?? effectivePresetId;
  const ack: StartRunAck = {
    sessionId,
    runId,
    approvalMode: ackApprovalMode,
    ...(ackWorkspace !== undefined ? { workspaceRoot: ackWorkspace } : {}),
    ...(ackPresetId !== undefined ? { presetId: ackPresetId } : {}),
    ...(createdAttachments.length > 0 ? { attachments: createdAttachments } : {}),
  };
  return ctx.hooks?.interceptSendMessage?.(ack) ?? Promise.resolve(ack);
}

export function handleResumeSession(ctx: MockRuntimeContext, args: Record<string, unknown>): Promise<StartRunAck> {
  const sessionId = (args.input as ResumeSessionInput | undefined)?.sessionId?.trim() ?? "";
  if (!sessionId) return Promise.reject(invalidInput("sessionId 不能为空"));
  const session = ctx.sessions.get(sessionId);
  if (!session) return Promise.reject(invalidInput(`会话 \`${sessionId}\` 不存在`));
  if (isSessionRunning(ctx, sessionId)) return Promise.reject({ code: "RUN_ALREADY_ACTIVE", message: `会话 \`${sessionId}\` 正在生成中`, retryable: false });
  if (!isMockResumable(ctx, sessionId)) return Promise.reject({ code: "CONFLICT", message: `会话 \`${sessionId}\` 当前不满足检查点续跑条件`, retryable: false });
  const activeProfile = ctx.status.profiles.find((p) => p.id === ctx.status.activeProfileId) ?? null;
  if (!activeProfile || !ctx.status.activeModel) return Promise.reject(invalidInput("尚未配置激活的模型连接"));
  if (!activeProfile.apiKeyConfigured) return Promise.reject({ code: "MISSING_API_KEY", message: `未配置「${activeProfile.name}」的 API Key`, retryable: false });
  const plan = ctx.streamMode === "auto" ? (ctx.sendPlans.shift() ?? { kind: "stream" as const, chunks: [{ delayMs: 20, delta: "已从检查点继续完成" }] }) : undefined;
  if (plan?.kind === "reject") return Promise.reject(plan.error);
  const { token: channelToken, id: channelId } = parseChannelToken(args.onEvent);
  const runId = (plan?.kind === "stream" ? plan.runId : undefined) ?? `run-${++ctx.runCounter}`;
  const run: ActiveMockRun = { sessionId, runId, channelId, seq: 0, finished: false, assistantText: "", lastStepIndex: 0, lastStepFinished: false, timers: [] };
  ctx.runs.set(runId, run);
  ctx.channels.set(runId, channelToken);
  ctx.sessions.set(sessionId, { ...session, updatedAtMs: Math.max(session.updatedAtMs, Date.now()) });
  ctx.status = { ...ctx.status, recentModels: recordRecentModel(ctx.status.recentModels, activeProfile.id, ctx.status.activeModel) };
  if (ctx.streamMode === "auto" && plan?.kind === "stream") scheduleAutoStream(ctx, run, plan);
  return Promise.resolve({
    sessionId, runId, approvalMode: session.approvalMode,
    ...(session.workspaceRoot !== undefined ? { workspaceRoot: session.workspaceRoot } : {}),
    ...(session.presetId !== undefined ? { presetId: session.presetId } : {}),
  });
}

export function handleSkipRetryWait(ctx: MockRuntimeContext, input: SkipRetryWaitInput | undefined): Promise<SkipRetryWaitAck> {
  if (!input?.sessionId?.trim()) return Promise.reject(invalidInput("sessionId 不能为空"));
  if (input.runId !== undefined && input.runId.trim() === "") return Promise.reject(invalidInput("runId 不能为空白"));
  if (ctx.streamMode === "manual") return Promise.resolve({ accepted: true });
  for (const run of ctx.runs.values()) {
    if (run.sessionId === input.sessionId && (!input.runId || run.runId === input.runId) && !run.finished) {
      const waiting = pendingRetryByRun.get(run);
      if (!waiting) return Promise.resolve({ accepted: false });
      pendingRetryByRun.delete(run);
      sendEnvelope(ctx, run, { sessionId: run.sessionId, runId: run.runId, seq: run.seq++, type: "step_retry_resolved", stepIndex: waiting.stepIndex, attemptIndex: waiting.attemptIndex, resolution: "skipped_wait" });
      return Promise.resolve({ accepted: true });
    }
  }
  return Promise.resolve({ accepted: false });
}
