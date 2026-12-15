// 实时流事件到步骤时间轴的纯函数归并、运行态收口与磁盘/快照终态合并（ADR-0011/0015/0017/0018/0019）。
// 零同层依赖：仅消费纯 IPC 与视图态类型，归并结果与历史投影共用 TraceStepDto 与步骤 id（`{runId}:step:{stepIndex}`）。

import type {
  ChatStreamEvent,
  PartialTokenUsageDto,
  RunFinishedOutcome,
  TraceAttemptDto,
  TraceStepDto,
  TraceToolCallDto,
} from "@/types/ipc-chat";
import type { LiveOutput, TimelineStep, TimelineToolCall } from "@/types/ui-chat";

// 前端单工具实时输出缓冲上限（UTF-16 码元，按尾部保留，ADR-0015 第 6 节）。
export const LIVE_OUTPUT_MAX_CODE_UNITS = 64 * 1024;

// 规范运行步骤 ID 后缀（`<runId>:step:<u32>`），与无前缀兜底步骤（`<messageId>:step`）互斥。
export const CANONICAL_STEP_ID_RE = /:step:\d+$/;

// 与 Rust 侧 TraceEntry.id 同构，实时步与落盘步的 key 保持一致。
export function liveStepId(runId: string, stepIndex: number): string {
  return `${runId}:step:${stepIndex}`;
}

function appendLiveOutput(prev: LiveOutput | undefined, delta: string): LiveOutput {
  const combined = (prev?.text ?? "") + delta;
  if (combined.length <= LIVE_OUTPUT_MAX_CODE_UNITS) {
    return { text: combined, truncated: prev?.truncated ?? false };
  }
  let start = combined.length - LIVE_OUTPUT_MAX_CODE_UNITS;
  // 若尾部起点恰好落在 UTF-16 低位代理（U+DC00..U+DFFF），再跳过 1 个码元避免切裂代理对。
  const code = combined.charCodeAt(start);
  if (code >= 0xdc00 && code <= 0xdfff) {
    start += 1;
  }
  return { text: combined.slice(start), truncated: true };
}

function mergePartialUsage(
  prev: PartialTokenUsageDto | undefined,
  patch: PartialTokenUsageDto,
): PartialTokenUsageDto | undefined {
  const next: PartialTokenUsageDto = { ...(prev ?? {}) };
  if (patch.inputTokens !== undefined) next.inputTokens = patch.inputTokens;
  if (patch.outputTokens !== undefined) next.outputTokens = patch.outputTokens;
  if (patch.cacheReadTokens !== undefined) next.cacheReadTokens = patch.cacheReadTokens;
  if (patch.cacheCreationTokens !== undefined) next.cacheCreationTokens = patch.cacheCreationTokens;
  if (patch.reasoningTokens !== undefined) next.reasoningTokens = patch.reasoningTokens;
  if (patch.totalTokens !== undefined) next.totalTokens = patch.totalTokens;
  return Object.keys(next).length > 0 ? next : undefined;
}

function clearStepTransientTiming(
  step: TimelineStep,
  options?: { keepThinkingDuration?: boolean },
): TimelineStep {
  const next: TimelineStep = { ...step };
  delete next.liveUsage;
  delete next.startedAtMs;
  delete next.pausedAtMs;
  delete next.excludedWaitMs;
  delete next.thinkingStartedAtMs;
  delete next.retryWait;
  if (!options?.keepThinkingDuration) {
    delete next.thinkingDurationMs;
  }
  return next;
}

function settleThinkingDuration(step: TimelineStep, nowMs: number): TimelineStep {
  if (step.thinkingStartedAtMs === undefined || step.thinkingDurationMs !== undefined) {
    return step;
  }
  return {
    ...step,
    thinkingDurationMs: Math.max(0, nowMs - step.thinkingStartedAtMs),
  };
}

function clearToolTransientTiming(call: TimelineToolCall): TimelineToolCall {
  const next: TimelineToolCall = { ...call };
  delete next.startedAtMs;
  delete next.pausedAtMs;
  delete next.excludedWaitMs;
  return next;
}

function upsertStep(
  steps: readonly TimelineStep[],
  runId: string,
  stepIndex: number,
  nowMs: number,
  update: (step: TimelineStep) => TimelineStep,
): TimelineStep[] {
  const id = liveStepId(runId, stepIndex);
  const index = steps.findIndex((step) => step.id === id);
  if (index === -1) {
    // 宿主可能跳过 step_started 直接下发增量（或事件在 ack 前缓冲），按需补建运行中步骤。
    const created: TimelineStep = {
      id,
      stepIndex,
      toolCalls: [],
      status: "running",
      startedAtMs: nowMs,
    };
    return [...steps, update(created)];
  }
  return steps.map((step, position) => (position === index ? update(step) : step));
}

function updateToolCall(
  step: TimelineStep,
  toolUseId: string,
  update: (call: TimelineToolCall | undefined) => TimelineToolCall,
): TimelineStep {
  const index = step.toolCalls.findIndex((call) => call.toolUseId === toolUseId);
  if (index === -1) {
    return { ...step, toolCalls: [...step.toolCalls, update(undefined)] };
  }
  return {
    ...step,
    toolCalls: step.toolCalls.map((call, position) => (position === index ? update(call) : call)),
  };
}

function joinTextBlocks(blocks: Readonly<Record<number, string>>): string | undefined {
  const parts = Object.entries(blocks)
    .map(([index, text]) => [Number(index), text] as const)
    .sort((a, b) => a[0] - b[0])
    .map(([, text]) => text)
    .filter((text) => text.length > 0);
  return parts.length > 0 ? parts.join("\n\n") : undefined;
}

function applyApprovalRequested(
  steps: readonly TimelineStep[],
  runId: string,
  stepIndex: number,
  toolUseId: string,
  nowMs: number,
): TimelineStep[] {
  const targetId = liveStepId(runId, stepIndex);
  return steps.map((step) => {
    if (step.id !== targetId || step.status !== "running") return step;
    const nextToolCalls = step.toolCalls.map((call) => {
      if (call.toolUseId !== toolUseId || call.status !== "running") return call;
      return {
        ...call,
        pausedAtMs: call.pausedAtMs ?? nowMs,
      };
    });
    return {
      ...step,
      pausedAtMs: step.pausedAtMs ?? nowMs,
      toolCalls: nextToolCalls,
    };
  });
}

function applyApprovalResolved(
  steps: readonly TimelineStep[],
  runId: string,
  stepIndex: number,
  toolUseId: string,
  nowMs: number,
): TimelineStep[] {
  const targetId = liveStepId(runId, stepIndex);
  return steps.map((step) => {
    if (step.id !== targetId) return step;
    let changed = false;
    const nextStep: TimelineStep = { ...step };
    if (nextStep.pausedAtMs !== undefined) {
      const waited = Math.max(0, nowMs - nextStep.pausedAtMs);
      nextStep.excludedWaitMs = (nextStep.excludedWaitMs ?? 0) + waited;
      delete nextStep.pausedAtMs;
      changed = true;
    }
    const nextToolCalls = step.toolCalls.map((call) => {
      if (call.toolUseId !== toolUseId || call.pausedAtMs === undefined) return call;
      changed = true;
      const nextCall: TimelineToolCall = { ...call };
      const waited = Math.max(0, nowMs - call.pausedAtMs);
      nextCall.excludedWaitMs = (nextCall.excludedWaitMs ?? 0) + waited;
      delete nextCall.pausedAtMs;
      return nextCall;
    });
    if (!changed) return step;
    nextStep.toolCalls = nextToolCalls;
    return nextStep;
  });
}

/** 将单个流事件归并进当前回合的步骤列表；与步骤无关的事件原样返回。 */
export function applyStepEvent(
  steps: readonly TimelineStep[],
  runId: string,
  event: ChatStreamEvent,
  nowMs: number = Date.now(),
): TimelineStep[] {
  switch (event.type) {
    case "step_started":
      return upsertStep(steps, runId, event.stepIndex, nowMs, (step) => ({
        ...step,
        startedAtMs: step.startedAtMs ?? nowMs,
        ...(event.model && event.model.trim() !== "" ? { model: event.model } : {}),
      }));
    case "text_delta":
      return upsertStep(steps, runId, event.stepIndex, nowMs, (step) => {
        const settled = settleThinkingDuration(step, nowMs);
        const nextBlocks: Record<number, string> = {
          ...(settled.textBlocks ?? {}),
          [event.blockIndex]: (settled.textBlocks?.[event.blockIndex] ?? "") + event.delta,
        };
        const nextText = joinTextBlocks(nextBlocks);
        const nextStep: TimelineStep = { ...settled, textBlocks: nextBlocks };
        if (nextText !== undefined) {
          nextStep.text = nextText;
        } else {
          delete nextStep.text;
        }
        return nextStep;
      });
    case "thinking_delta":
      return upsertStep(steps, runId, event.stepIndex, nowMs, (step) => ({
        ...step,
        thinkingStartedAtMs: step.thinkingStartedAtMs ?? nowMs,
        thinkingText: (step.thinkingText ?? "") + event.delta,
      }));
    case "redacted_thinking":
      return upsertStep(steps, runId, event.stepIndex, nowMs, (step) => ({
        ...step,
        thinkingStartedAtMs: step.thinkingStartedAtMs ?? nowMs,
        hasRedactedThinking: true,
      }));
    case "model_progress":
      return upsertStep(steps, runId, event.stepIndex, nowMs, (step) => {
        const next: TimelineStep = { ...step };
        if (event.model && event.model.trim() !== "") {
          next.model = event.model;
        }
        if (event.firstTokenMs !== undefined && next.firstTokenMs === undefined) {
          next.firstTokenMs = event.firstTokenMs;
        }
        if (event.usage !== undefined && next.usage === undefined) {
          const merged = mergePartialUsage(next.liveUsage, event.usage);
          if (merged !== undefined) {
            next.liveUsage = merged;
          }
        }
        return next;
      });
    case "model_finished":
      return upsertStep(steps, runId, event.stepIndex, nowMs, (step) => {
        const settled = settleThinkingDuration(step, nowMs);
        const next: TimelineStep = {
          ...settled,
          ...(event.model && event.model.trim() !== "" ? { model: event.model } : {}),
          ...(event.firstTokenMs !== undefined ? { firstTokenMs: event.firstTokenMs } : {}),
          modelDurationMs: event.modelDurationMs,
          usage: event.usage,
          ...(event.costMicroUsd !== undefined ? { costMicroUsd: event.costMicroUsd } : {}),
          ...(event.stopReason ? { stopReason: event.stopReason } : {}),
        };
        delete next.liveUsage;
        return next;
      });
    case "tool_call_started":
      return upsertStep(steps, runId, event.stepIndex, nowMs, (step) =>
        updateToolCall(settleThinkingDuration(step, nowMs), event.toolUseId, (call) => ({
          ...call,
          toolUseId: event.toolUseId,
          toolName: event.toolName,
          arguments: event.arguments,
          status: "running",
          startedAtMs: call?.startedAtMs ?? nowMs,
        })),
      );
    case "tool_output_delta":
      return upsertStep(steps, runId, event.stepIndex, nowMs, (step) =>
        updateToolCall(step, event.toolUseId, (call) => ({
          toolUseId: event.toolUseId,
          toolName: call?.toolName ?? "",
          arguments: call?.arguments ?? {},
          status: call?.status ?? "running",
          ...(call?.output ? { output: call.output } : {}),
          ...(call?.durationMs !== undefined ? { durationMs: call.durationMs } : {}),
          ...(call?.startedAtMs !== undefined ? { startedAtMs: call.startedAtMs } : {}),
          ...(call?.pausedAtMs !== undefined ? { pausedAtMs: call.pausedAtMs } : {}),
          ...(call?.excludedWaitMs !== undefined ? { excludedWaitMs: call.excludedWaitMs } : {}),
          liveOutput: appendLiveOutput(call?.liveOutput, event.text),
        })),
      );
    case "tool_call_finished":
      return upsertStep(steps, runId, event.stepIndex, nowMs, (step) =>
        updateToolCall(step, event.toolUseId, (call) => ({
          toolUseId: event.toolUseId,
          toolName: event.toolName,
          arguments: call?.arguments ?? {},
          output: event.output,
          durationMs: event.durationMs,
          status: event.output.isError ? "error" : "completed",
        })),
      );
    case "approval_requested":
      return applyApprovalRequested(steps, runId, event.stepIndex, event.toolUseId, nowMs);
    case "approval_resolved":
      return applyApprovalResolved(steps, runId, event.stepIndex, event.toolUseId, nowMs);
    case "step_finished":
      return upsertStep(steps, runId, event.stepIndex, nowMs, (step) => {
        const settled = settleThinkingDuration(step, nowMs);
        // step_finished 保留 thinkingDurationMs 供同轮运行中过程叙事流展示已完成思考耗时，收口与剥离时统一清理。
        const cleaned = clearStepTransientTiming(settled, { keepThinkingDuration: true });
        return {
          ...cleaned,
          durationMs: event.durationMs,
          ...(event.firstTokenMs !== undefined ? { firstTokenMs: event.firstTokenMs } : {}),
          ...(event.modelDurationMs !== undefined
            ? { modelDurationMs: event.modelDurationMs }
            : {}),
          usage: event.usage,
          ...(event.costMicroUsd !== undefined ? { costMicroUsd: event.costMicroUsd } : {}),
          ...(event.stopReason ? { stopReason: event.stopReason } : {}),
          ...(event.model && event.model.trim() !== "" ? { model: event.model } : {}),
          status: "completed",
        };
      });
    case "step_attempt_failed":
      return upsertStep(steps, runId, event.stepIndex, nowMs, (step) => {
        const attempt: TraceAttemptDto = {
          attemptIndex: event.attemptIndex,
          model: event.model,
          status: "failed",
          ...(event.errorCode !== undefined ? { errorCode: event.errorCode } : {}),
          errorMessage: event.errorMessage,
          durationMs: event.durationMs,
          ...(event.firstTokenMs !== undefined ? { firstTokenMs: event.firstTokenMs } : {}),
          hadPartialOutput: event.hadPartialOutput,
          createdAtMs: nowMs,
        };
        return {
          ...step,
          ...(event.model.trim() !== "" && !step.model ? { model: event.model } : {}),
          attempts: [...(step.attempts ?? []), attempt],
        };
      });
    case "step_retry_scheduled":
      return upsertStep(steps, runId, event.stepIndex, nowMs, (step) => {
        const next: TimelineStep = {
          ...step,
          retryWait: {
            attemptIndex: event.attemptIndex,
            maxAttempts: event.maxAttempts,
            delayMs: event.delayMs,
            scheduledAtMs: nowMs,
            reason: event.reason,
            recovery: event.recovery,
          },
        };
        if (event.resetDraft) {
          delete next.text;
          delete next.textBlocks;
          delete next.thinkingText;
          delete next.hasRedactedThinking;
          delete next.thinkingStartedAtMs;
          delete next.thinkingDurationMs;
          delete next.firstTokenMs;
          delete next.liveUsage;
        }
        return next;
      });
    case "step_retry_resolved":
      return upsertStep(steps, runId, event.stepIndex, nowMs, (step) => {
        if (step.retryWait === undefined) return step;
        const next: TimelineStep = { ...step };
        delete next.retryWait;
        return next;
      });
    case "run_started":
    case "user_message_committed":
    case "context_status_updated":
    case "context_compaction_started":
    case "context_compacted":
    case "context_compaction_failed":
    case "run_finished":
      return [...steps];
  }
}

/** 移除实时视图层字段（`liveOutput`/`textBlocks`/`liveUsage` 与瞬态计时字段），还原为纯历史投影结构。 */
export function stripLiveOutput(steps: readonly TimelineStep[]): TraceStepDto[] {
  return steps.map((step): TraceStepDto => {
    const copy: TimelineStep = clearStepTransientTiming(step);
    delete copy.textBlocks;
    return {
      ...copy,
      status: copy.status === "running" ? "cancelled" : copy.status,
      toolCalls: step.toolCalls.map((call): TraceToolCallDto => {
        const callCopy: TimelineToolCall = clearToolTransientTiming(call);
        delete callCopy.liveOutput;
        return {
          ...callCopy,
          status: callCopy.status === "running" ? "cancelled" : callCopy.status,
        };
      }),
    };
  });
}

/** 将回合内各步骤的非空正文按 `"\n\n"` 拼接，与 Rust `session_projection.rs` 保持逐字符一致（ADR-0017 第 2 节）。 */
export function joinStepTexts(steps: readonly TimelineStep[]): string {
  return steps
    .map((step) => step.text ?? "")
    .filter((text) => text.length > 0)
    .join("\n\n");
}

/**
 * 运行收口：取消/报错路径内核不补发 step_finished 与 tool_call_finished，仍处于 running 的步与工具在此统一闭合，
 * 保证呼吸点与运行态文案随 run_finished 立即停止；已收到的 liveOutput 原样保留供当屏查看。
 * M1 串行执行工具，取消时仍在 running 的就是被打断的那个工具（T-026 设计要点），与历史 Trace 的 cancelled 一致。
 */
export function closeRunningSteps(
  steps: readonly TimelineStep[],
  outcome: RunFinishedOutcome,
  errorMessage?: string,
): TimelineStep[] {
  return steps.map((rawStep) => {
    const step = clearStepTransientTiming(rawStep);
    const toolCalls = step.toolCalls.map((rawCall): TimelineToolCall => {
      const call = clearToolTransientTiming(rawCall);
      if (call.status !== "running") return call;
      if (outcome === "cancelled") return { ...call, status: "cancelled" };
      if (outcome === "failed") {
        // 失败时把运行错误写进出参，让工具行直接显示失败原因（与历史投影中宿主报错工具的出参一致）。
        return {
          ...call,
          status: "error",
          output: call.output ?? {
            content: [{ type: "text", text: errorMessage || "执行失败" }],
            isError: true,
          },
        };
      }
      return { ...call, status: "completed" };
    });
    if (step.status !== "running") {
      return { ...step, toolCalls };
    }
    if (outcome === "cancelled") {
      return { ...step, toolCalls, status: "cancelled" };
    }
    if (outcome === "failed") {
      return {
        ...step,
        toolCalls,
        status: "failed",
        ...(errorMessage && !step.error ? { error: errorMessage } : {}),
      };
    }
    return { ...step, toolCalls, status: "completed" };
  });
}

/**
 * 切回后台已结束会话时合并磁盘步骤与内存终态快照（ADR-0017 第 2 节）：
 * 1) 优先按 `step.id` 对齐；未命中时对磁盘 `fallback_step`（`id.endsWith(":step")` 且非规范格式）按 `stepIndex` 去重；
 * 2) 保留磁盘经脱敏与计时的规范字段，仅补齐磁盘因未落盘而缺失的 `text`、`thinkingText`、`hasRedactedThinking`、`error`；
 * 3) 既未命中 `id` 也未命中兜底步的未落盘快照尾部步按序追加。
 */
export function mergeTerminalSteps(
  diskSteps: readonly TimelineStep[],
  snapshotSteps: readonly TraceStepDto[],
): TimelineStep[] {
  const merged: TimelineStep[] = diskSteps.map((step) => ({ ...step }));
  const matchedDiskIndices = new Set<number>();

  for (const snap of snapshotSteps) {
    let diskIndex = merged.findIndex((step) => step.id === snap.id);
    if (diskIndex === -1) {
      diskIndex = merged.findIndex(
        (step, idx) =>
          !matchedDiskIndices.has(idx) &&
          step.id.endsWith(":step") &&
          !CANONICAL_STEP_ID_RE.test(step.id) &&
          step.stepIndex === snap.stepIndex,
      );
    }
    if (diskIndex === -1) {
      merged.push({ ...snap });
      continue;
    }
    matchedDiskIndices.add(diskIndex);
    const disk = merged[diskIndex];
    if (!disk) continue;
    const isDiskFallback = disk.id.endsWith(":step") && !CANONICAL_STEP_ID_RE.test(disk.id);
    const next: TimelineStep = { ...disk };
    if (next.text === undefined && snap.text !== undefined) {
      next.text = snap.text;
    }
    if (next.thinkingText === undefined && snap.thinkingText !== undefined) {
      next.thinkingText = snap.thinkingText;
    }
    if (next.hasRedactedThinking === undefined && snap.hasRedactedThinking !== undefined) {
      next.hasRedactedThinking = snap.hasRedactedThinking;
    }
    if (next.error === undefined && snap.error !== undefined) {
      next.error = snap.error;
    }
    if ((next.attempts === undefined || next.attempts.length === 0) && snap.attempts?.length) {
      next.attempts = snap.attempts;
    }
    // 磁盘无 Trace 的兜底步（id 以 ":step" 结尾）在投影期缺失指标且硬编码了 completed 状态，
    // 合并终态快照时须补齐模型/计时/用量/停止原因并恢复真实步态与无出参工具的 cancelled/error 状态（ADR-0018 第 4 节）。
    if (isDiskFallback) {
      if (next.model === undefined && snap.model !== undefined && snap.model.trim() !== "") {
        next.model = snap.model;
      }
      if (next.durationMs === undefined && snap.durationMs !== undefined) {
        next.durationMs = snap.durationMs;
      }
      if (next.firstTokenMs === undefined && snap.firstTokenMs !== undefined) {
        next.firstTokenMs = snap.firstTokenMs;
      }
      if (next.modelDurationMs === undefined && snap.modelDurationMs !== undefined) {
        next.modelDurationMs = snap.modelDurationMs;
      }
      if (next.usage === undefined && snap.usage !== undefined) {
        next.usage = snap.usage;
      }
      if (next.costMicroUsd === undefined && snap.costMicroUsd !== undefined) {
        next.costMicroUsd = snap.costMicroUsd;
      }
      if (next.stopReason === undefined && snap.stopReason !== undefined) {
        next.stopReason = snap.stopReason;
      }
      if (snap.status !== "completed") {
        next.status = snap.status;
      }
      if (disk.toolCalls.length > 0 && snap.toolCalls.length > 0) {
        next.toolCalls = disk.toolCalls.map((call) => {
          if (call.output !== undefined) return call;
          const snapCall = snap.toolCalls.find((candidate) => candidate.toolUseId === call.toolUseId);
          if (!snapCall || (snapCall.status !== "cancelled" && snapCall.status !== "error")) {
            return call;
          }
          return {
            ...call,
            status: snapCall.status,
            ...(snapCall.status === "error" && snapCall.output !== undefined
              ? { output: snapCall.output }
              : {}),
          };
        });
      }
    }
    merged[diskIndex] = next;
  }

  return merged;
}
