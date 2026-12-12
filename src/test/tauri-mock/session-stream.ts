// 对话流式推流状态机与 send_message 处理器。

import type {
  ChatStreamEnvelope,
  RunFinishedOutcome,
  SendMessageInput,
  SessionAttachmentDto,
  SessionSummaryDto,
  StartRunAck,
} from "../../types/ipc-chat";
import type { ApprovalMode, IpcError } from "../../types/ipc-common";
import {
  invalidInput,
  parseChannelToken,
  recordRecentModel,
  validateWorkspacePath,
} from "./defaults";
import type { ActiveMockRun, MockRuntimeContext } from "./types";

export function isSessionRunning(ctx: MockRuntimeContext, sessionId: string): boolean {
  for (const run of ctx.runs.values()) {
    if (run.sessionId === sessionId && !run.finished) return true;
  }
  return false;
}

export function listSortedSessions(ctx: MockRuntimeContext): SessionSummaryDto[] {
  return [...ctx.sessions.values()]
    .map((s) => ({ ...s, isActive: s.isActive || isSessionRunning(ctx, s.id) }))
    .sort(
      (a, b) =>
        b.updatedAtMs - a.updatedAtMs ||
        b.createdAtMs - a.createdAtMs ||
        a.id.localeCompare(b.id),
    );
}

function persistAssistantBuffer(
  ctx: MockRuntimeContext,
  run: ActiveMockRun,
  outcome: RunFinishedOutcome,
  finishedAtMs: number,
): void {
  if (run.assistantText.length === 0 || !ctx.sessions.has(run.sessionId)) return;
  const list = ctx.messagesBySession.get(run.sessionId) ?? [];
  list.push({
    id: `mock-asst-${++ctx.messageCounter}`,
    role: "assistant",
    content: run.assistantText,
    createdAtMs: finishedAtMs,
    status: outcome,
  });
  ctx.messagesBySession.set(run.sessionId, list);
  const existing = ctx.sessions.get(run.sessionId);
  if (existing) {
    ctx.sessions.set(run.sessionId, {
      ...existing,
      updatedAtMs: Math.max(existing.updatedAtMs, finishedAtMs),
    });
  }
}

export function sendEnvelope(
  ctx: MockRuntimeContext,
  run: ActiveMockRun,
  envelope: ChatStreamEnvelope,
): void {
  if (envelope.runId === run.runId) {
    run.seq = Math.max(run.seq, envelope.seq + 1);
  }
  if (envelope.type === "text_delta") {
    run.assistantText += envelope.delta;
    run.lastStepIndex = envelope.stepIndex;
    run.lastStepFinished = false;
  } else if (
    envelope.type === "step_started" ||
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
    ctx.pendingApprovalOptions.set(
      `${run.runId}:${envelope.toolUseId}`,
      envelope.rememberOptions.map((o) => ({ ...o })),
    );
    run.lastStepIndex = envelope.stepIndex;
    run.lastStepFinished = false;
  } else if (envelope.type === "approval_resolved") {
    ctx.pendingApprovalSteps.delete(`${run.runId}:${envelope.toolUseId}`);
    ctx.pendingApprovalOptions.delete(`${run.runId}:${envelope.toolUseId}`);
  } else if (envelope.type === "step_finished") {
    run.lastStepIndex = envelope.stepIndex;
    run.lastStepFinished = true;
  } else if (envelope.type === "run_finished" && ctx.streamMode === "manual") {
    run.finished = true;
    persistAssistantBuffer(ctx, run, envelope.outcome, envelope.finishedAtMs);
  }
  ctx.pushPacket(run.channelId, { message: envelope });
}

export function concludeRun(
  ctx: MockRuntimeContext,
  run: ActiveMockRun,
  outcome: RunFinishedOutcome,
  error?: IpcError,
): void {
  if (run.finished) return;
  run.finished = true;
  for (const timer of run.timers) {
    ctx.clearTimer(timer);
  }
  run.timers.length = 0;
  const finishedAtMs = Date.now();
  persistAssistantBuffer(ctx, run, outcome, finishedAtMs);
  sendEnvelope(ctx, run, {
    sessionId: run.sessionId,
    runId: run.runId,
    seq: run.seq++,
    type: "run_finished",
    outcome,
    usage: { inputTokens: 16, outputTokens: 24 },
    finishedAtMs,
    ...(error ? { error } : {}),
  });
  ctx.pushPacket(run.channelId, { end: true });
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
    return Promise.reject({
      code: "MISSING_API_KEY",
      message: `未配置「${activeProfile.name}」的 API Key`,
      retryable: false,
    });
  }

  const plan =
    ctx.streamMode === "auto"
      ? (ctx.sendPlans.shift() ?? {
          kind: "stream" as const,
          chunks: [{ delayMs: 20, delta: `已收到：${input.content}` }],
        })
      : undefined;
  if (plan?.kind === "reject") {
    return Promise.reject(plan.error);
  }

  const { token: channelToken, id: channelId } = parseChannelToken(args.onEvent);
  const sessionId =
    input.sessionId ??
    (plan?.kind === "stream" ? plan.sessionId : undefined) ??
    `sess-${++ctx.sessionCounter}`;
  if (ctx.streamMode === "auto" && isSessionRunning(ctx, sessionId)) {
    return Promise.reject({
      code: "RUN_ALREADY_ACTIVE",
      message: `会话 \`${sessionId}\` 已有正在进行的运行`,
      retryable: false,
    });
  }

  let effectiveWorkspaceRoot: string | undefined;
  if (input.sessionId) {
    if (input.approvalMode !== undefined && input.approvalMode !== null) {
      return Promise.reject(invalidInput("已有会话发起消息时不允许携带 approvalMode"));
    }
    const existing = ctx.sessions.get(sessionId);
    if (existing?.workspaceRoot) {
      if (ctx.streamMode === "auto") {
        const wsErr = validateWorkspacePath(existing.workspaceRoot, ctx.invalidWorkspaces);
        if (wsErr) return Promise.reject(wsErr);
      }
      effectiveWorkspaceRoot = existing.workspaceRoot;
    }
  } else if (input.workspaceRoot !== undefined && input.workspaceRoot !== null) {
    if (ctx.streamMode === "auto") {
      const wsErr = validateWorkspacePath(input.workspaceRoot, ctx.invalidWorkspaces);
      if (wsErr) return Promise.reject(wsErr);
    }
    effectiveWorkspaceRoot = input.workspaceRoot.trim();
  }

  const now = Date.now();
  if (!ctx.sessions.has(sessionId)) {
    const firstLine = input.content.trim().split(/\r?\n/)[0]?.trim() ?? "";
    const fallbackImageTitle = incomingAttachments[0]?.filename.trim() || "图片 #1";
    const initialMode: ApprovalMode = input.approvalMode ?? ctx.policy.defaultMode;
    ctx.sessions.set(sessionId, {
      id: sessionId,
      title: Array.from(firstLine).slice(0, 48).join("") || fallbackImageTitle,
      model: ctx.status.activeModel,
      ...(effectiveWorkspaceRoot !== undefined ? { workspaceRoot: effectiveWorkspaceRoot } : {}),
      approvalMode: initialMode,
      createdAtMs: now,
      updatedAtMs: now,
      isActive: false,
    });
    ctx.messagesBySession.set(sessionId, []);
  } else {
    const existing = ctx.sessions.get(sessionId);
    if (existing) {
      ctx.sessions.set(sessionId, {
        ...existing,
        updatedAtMs: Math.max(existing.updatedAtMs, now),
      });
    }
  }

  const history = ctx.messagesBySession.get(sessionId) ?? [];
  const committedUserId = `mock-user-${++ctx.messageCounter}`;
  const turnSeq = history.length;
  let maxSeqNo = 0;
  for (const msg of history) {
    for (const att of msg.attachments ?? []) {
      if (att.seqNo > maxSeqNo) maxSeqNo = att.seqNo;
    }
  }
  const createdAttachments: SessionAttachmentDto[] = incomingAttachments.map((att, idx) => {
    const id = `mock-att-${++ctx.attachmentCounter}`;
    const seqNo = maxSeqNo + idx + 1;
    ctx.attachmentDataById.set(id, {
      sessionId,
      data: { status: "active", dataUrl: `data:${att.mediaType};base64,${att.base64Data}` },
    });
    return {
      id,
      seqNo,
      messageSeq: turnSeq,
      filename: att.filename,
      mediaType: att.mediaType,
      byteSize: Math.floor((att.base64Data.length * 3) / 4),
      width: 64,
      height: 64,
      createdAtMs: now,
    };
  });
  history.push({
    id: committedUserId,
    role: "user",
    content: input.content,
    createdAtMs: now,
    ...(createdAttachments.length > 0 ? { attachments: createdAttachments } : {}),
  });
  ctx.messagesBySession.set(sessionId, history);

  const runId = (plan?.kind === "stream" ? plan.runId : undefined) ?? `run-${++ctx.runCounter}`;
  const run: ActiveMockRun = {
    sessionId,
    runId,
    channelId,
    seq: 0,
    finished: false,
    assistantText: "",
    lastStepIndex: 0,
    lastStepFinished: false,
    timers: [],
  };
  ctx.runs.set(runId, run);
  ctx.channels.set(runId, channelToken);
  ctx.status = {
    ...ctx.status,
    recentModels: recordRecentModel(ctx.status.recentModels, activeProfile.id, ctx.status.activeModel),
  };

  if (ctx.streamMode === "auto" && plan?.kind === "stream") {
    let elapsed = 0;
    const startTimer = ctx.scheduleTimer(() => {
      if (run.finished) return;
      sendEnvelope(ctx, run, { sessionId, runId, seq: run.seq++, type: "run_started" });
      sendEnvelope(ctx, run, {
        sessionId,
        runId,
        seq: run.seq++,
        type: "user_message_committed",
        messageId: committedUserId,
        turnSeq,
        createdAtMs: now,
      });
      sendEnvelope(ctx, run, {
        sessionId,
        runId,
        seq: run.seq++,
        type: "step_started",
        stepIndex: 0,
        ...(ctx.status.activeModel ? { model: ctx.status.activeModel } : {}),
      });
    }, 0);
    run.timers.push(startTimer);

    for (const chunk of plan.chunks) {
      elapsed += chunk.delayMs ?? 15;
      const timer = ctx.scheduleTimer(() => {
        if (run.finished) return;
        if (chunk.thinking !== undefined) {
          sendEnvelope(ctx, run, {
            sessionId,
            runId,
            seq: run.seq++,
            type: "thinking_delta",
            stepIndex: 0,
            blockIndex: 0,
            delta: chunk.thinking,
          });
        }
        if (chunk.delta !== undefined) {
          sendEnvelope(ctx, run, {
            sessionId,
            runId,
            seq: run.seq++,
            type: "text_delta",
            stepIndex: 0,
            blockIndex: 0,
            delta: chunk.delta,
          });
        }
        if (chunk.event !== undefined) {
          sendEnvelope(ctx, run, { sessionId, runId, seq: run.seq++, ...chunk.event });
        }
      }, elapsed);
      run.timers.push(timer);
    }

    if (!plan.holdOpen) {
      const finishTimer = ctx.scheduleTimer(() => {
        if (run.finished) return;
        if (!run.lastStepFinished) {
          sendEnvelope(ctx, run, {
            sessionId,
            runId,
            seq: run.seq++,
            type: "step_finished",
            stepIndex: run.lastStepIndex,
            durationMs: elapsed + 15,
            usage: { inputTokens: 12, outputTokens: plan.chunks.length },
            stopReason: { kind: "end_turn" },
            model: ctx.status.activeModel ?? "claude-sonnet-4-5",
          });
        }
        concludeRun(ctx, run, plan.outcome ?? "completed", plan.error);
      }, elapsed + 15);
      run.timers.push(finishTimer);
    }
  }

  const ackWorkspace = ctx.sessions.get(sessionId)?.workspaceRoot ?? effectiveWorkspaceRoot;
  const ackApprovalMode = ctx.sessions.get(sessionId)?.approvalMode ?? ctx.policy.defaultMode;
  const ack: StartRunAck = {
    sessionId,
    runId,
    approvalMode: ackApprovalMode,
    ...(ackWorkspace !== undefined ? { workspaceRoot: ackWorkspace } : {}),
    ...(createdAttachments.length > 0 ? { attachments: createdAttachments } : {}),
  };
  const intercepted = ctx.hooks?.interceptSendMessage?.(ack);
  return intercepted ?? Promise.resolve(ack);
}
