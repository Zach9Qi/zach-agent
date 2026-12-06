// 实时流事件到步骤时间轴的纯函数归并，以及汇总胶囊文案（契约见 ADR-0011 第 4 节、ADR-0017 第 2–4 节）。
// 归并结果与历史投影共用 TraceStepDto 与步骤 id（`{runId}:step:{stepIndex}`），切回会话后直接换成 get_session_detail 的落盘步骤。

import type {
  ApprovalCardItem,
  ChatMessage,
  ChatMessageStatus,
  ChatStreamEvent,
  LiveOutput,
  PartialTokenUsageDto,
  RunFinishedOutcome,
  TimelineStep,
  TimelineToolCall,
  TokenUsageDto,
  ToolOutputDto,
  TraceStepDto,
  TraceToolCallDto,
} from "@/types/chat";

// 与 tool-presenters 互相引用：两侧只在函数调用时取对方导出，模块求值阶段不触发循环。
import { presentTool } from "./tool-presenters";

// 前端单工具实时输出缓冲上限（UTF-16 码元，按尾部保留，ADR-0015 第 6 节）。
export const LIVE_OUTPUT_MAX_CODE_UNITS = 64 * 1024;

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

function clearStepTransientTiming(step: TimelineStep): TimelineStep {
  const next: TimelineStep = { ...step };
  delete next.liveUsage;
  delete next.startedAtMs;
  delete next.pausedAtMs;
  delete next.excludedWaitMs;
  return next;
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

// 规范运行步骤 ID 后缀（`<runId>:step:<u32>`），与无前缀兜底步骤（`<messageId>:step`）互斥。
const CANONICAL_STEP_ID_RE = /:step:\d+$/;

function joinTextBlocks(blocks: Readonly<Record<number, string>>): string | undefined {
  const parts = Object.entries(blocks)
    .map(([index, text]) => [Number(index), text] as const)
    .sort((a, b) => a[0] - b[0])
    .map(([, text]) => text)
    .filter((text) => text.length > 0);
  return parts.length > 0 ? parts.join("\n\n") : undefined;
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
        const nextBlocks: Record<number, string> = {
          ...(step.textBlocks ?? {}),
          [event.blockIndex]: (step.textBlocks?.[event.blockIndex] ?? "") + event.delta,
        };
        const nextText = joinTextBlocks(nextBlocks);
        const nextStep: TimelineStep = { ...step, textBlocks: nextBlocks };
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
        thinkingText: (step.thinkingText ?? "") + event.delta,
      }));
    case "redacted_thinking":
      return upsertStep(steps, runId, event.stepIndex, nowMs, (step) => ({
        ...step,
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
        const next: TimelineStep = {
          ...step,
          ...(event.model && event.model.trim() !== "" ? { model: event.model } : {}),
          ...(event.firstTokenMs !== undefined ? { firstTokenMs: event.firstTokenMs } : {}),
          modelDurationMs: event.modelDurationMs,
          usage: event.usage,
          ...(event.stopReason ? { stopReason: event.stopReason } : {}),
        };
        delete next.liveUsage;
        return next;
      });
    case "tool_call_started":
      return upsertStep(steps, runId, event.stepIndex, nowMs, (step) =>
        updateToolCall(step, event.toolUseId, (call) => ({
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
    case "approval_requested": {
      const targetId = liveStepId(runId, event.stepIndex);
      return steps.map((step) => {
        if (step.id !== targetId || step.status !== "running") return step;
        const nextToolCalls = step.toolCalls.map((call) => {
          if (call.toolUseId !== event.toolUseId || call.status !== "running") return call;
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
    case "approval_resolved": {
      const targetId = liveStepId(runId, event.stepIndex);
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
          if (call.toolUseId !== event.toolUseId || call.pausedAtMs === undefined) return call;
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
    case "step_finished":
      return upsertStep(steps, runId, event.stepIndex, nowMs, (step) => {
        const cleaned = clearStepTransientTiming(step);
        return {
          ...cleaned,
          durationMs: event.durationMs,
          ...(event.firstTokenMs !== undefined ? { firstTokenMs: event.firstTokenMs } : {}),
          ...(event.modelDurationMs !== undefined ? { modelDurationMs: event.modelDurationMs } : {}),
          usage: event.usage,
          ...(event.stopReason ? { stopReason: event.stopReason } : {}),
          ...(event.model && event.model.trim() !== "" ? { model: event.model } : {}),
          status: "completed",
        };
      });
    case "run_started":
    case "run_finished":
      return [...steps];
  }
}

/** 移除实时视图层字段（`liveOutput`/`textBlocks`/`liveUsage` 与瞬态计时字段），还原为纯历史投影结构。 */
export function stripLiveOutput(steps: readonly TimelineStep[]): TraceStepDto[] {
  return steps.map((step) => {
    const copy: TimelineStep = clearStepTransientTiming(step);
    delete copy.textBlocks;
    return {
      ...copy,
      toolCalls: step.toolCalls.map((call): TraceToolCallDto => {
        const callCopy: TimelineToolCall = clearToolTransientTiming(call);
        delete callCopy.liveOutput;
        return callCopy;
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

// 已中止工具的说明文字与空出参占位；工具状态本身由 status 表达，不写进出参。
export const ABORTED_TOOL_TEXT = "已中止";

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

export function formatDuration(ms: number): string {
  if (ms < 1000) return `${Math.max(0, Math.round(ms))}ms`;
  return `${(ms / 1000).toFixed(1)}s`;
}

/** 固定英文千分位整数格式（不依赖宿主系统 locale，如 `1,240`；ADR-0018 第 4 节）。 */
export function formatTokenCount(count: number): string {
  const normalized = Math.max(0, Math.round(count));
  return String(normalized).replace(/\B(?=(\d{3})+(?!\d))/g, ",");
}

/** 上下行 Token 拆分展示：`↑上行 ↓下行`（如 `↑1,240 ↓340`；ADR-0018 第 4 节）。 */
export function formatTokenPair(usage: Pick<TokenUsageDto, "inputTokens" | "outputTokens">): string {
  return `↑${formatTokenCount(usage.inputTokens)} ↓${formatTokenCount(usage.outputTokens)}`;
}

/**
 * 计算单步模型输出速率（`tok/s`，ADR-0018 第 4 节）：
 * - 仅当 `outputTokens > 0` 且 `modelDurationMs > 0` 时计算；
 * - 若 `firstTokenMs` 存在且 `modelDurationMs > firstTokenMs`，以纯生成阶段 `decodeMs = modelDurationMs - firstTokenMs` 计算；
 * - 否则回落使用 `modelDurationMs`（防止单帧或瞬时 flush 除零）。
 */
export function computeTokensPerSecond(
  step: Pick<TimelineStep, "usage" | "firstTokenMs" | "modelDurationMs">,
): number | null {
  const outputTokens = step.usage?.outputTokens;
  const modelDurationMs = step.modelDurationMs;
  if (outputTokens === undefined || outputTokens <= 0) return null;
  if (modelDurationMs === undefined || modelDurationMs <= 0) return null;
  const elapsedMs =
    step.firstTokenMs !== undefined && modelDurationMs > step.firstTokenMs
      ? modelDurationMs - step.firstTokenMs
      : modelDurationMs;
  if (elapsedMs <= 0) return null;
  return (outputTokens * 1000) / elapsedMs;
}

/** 格式化输出速率：小于 `0.1` 显示 `"<0.1 tok/s"`，其余保留 1 位小数（如 `"64.5 tok/s"`）。 */
export function formatTokensPerSecond(rate: number): string {
  if (rate < 0.1) return "<0.1 tok/s";
  return `${rate.toFixed(1)} tok/s`;
}

function addOptNumber(lhs: number | undefined, rhs: number | undefined): number | undefined {
  if (lhs !== undefined && rhs !== undefined) return lhs + rhs;
  return lhs ?? rhs;
}

/** 汇总步骤列表中所有带 `usage` 的步骤用量；无任意步携带用量时返回 `undefined`。 */
export function sumStepUsages(steps: readonly Pick<TimelineStep, "usage">[]): TokenUsageDto | undefined {
  let acc: TokenUsageDto | undefined;
  for (const step of steps) {
    if (!step.usage) continue;
    if (!acc) {
      acc = { ...step.usage };
      continue;
    }
    const cacheRead = addOptNumber(acc.cacheReadTokens, step.usage.cacheReadTokens);
    const cacheCreation = addOptNumber(acc.cacheCreationTokens, step.usage.cacheCreationTokens);
    const reasoning = addOptNumber(acc.reasoningTokens, step.usage.reasoningTokens);
    const total = addOptNumber(acc.totalTokens, step.usage.totalTokens);
    acc = {
      inputTokens: acc.inputTokens + step.usage.inputTokens,
      outputTokens: acc.outputTokens + step.usage.outputTokens,
      ...(cacheRead !== undefined ? { cacheReadTokens: cacheRead } : {}),
      ...(cacheCreation !== undefined ? { cacheCreationTokens: cacheCreation } : {}),
      ...(reasoning !== undefined ? { reasoningTokens: reasoning } : {}),
      ...(total !== undefined ? { totalTokens: total } : {}),
    };
  }
  return acc;
}

/** 当前运行中的动作；无工具在跑时返回 null，由调用方回落为“正在思考/正在生成”。 */
export function describeRunningAction(steps: readonly TimelineStep[]): string | null {
  for (let i = steps.length - 1; i >= 0; i -= 1) {
    const running = steps[i]?.toolCalls.findLast((call) => call.status === "running");
    if (running) {
      return presentTool(running).runningLabel;
    }
  }
  return null;
}

const TERMINAL_LABELS: Record<RunFinishedOutcome, string> = {
  completed: "已完成",
  cancelled: "已停止",
  failed: "未完成",
  max_steps_exceeded: "已达步数上限",
};

/** 完成态胶囊文案：`已完成 N 步 · X.Xs · ↑上行 ↓下行`；缺耗时或用量（旧会话兜底步骤）时省略对应段（ADR-0018 第 4 节）。 */
export function formatStepSummary(
  steps: readonly TimelineStep[],
  status: ChatMessageStatus | undefined,
  usage?: TokenUsageDto,
): string {
  const label = TERMINAL_LABELS[status === undefined || status === "streaming" ? "completed" : status];
  const parts = [`${label} ${steps.length} 步`];
  const timed = steps.filter((step) => step.durationMs !== undefined);
  if (timed.length > 0) {
    parts.push(formatDuration(timed.reduce((sum, step) => sum + (step.durationMs ?? 0), 0)));
  }
  const effectiveUsage = usage ?? sumStepUsages(steps);
  if (effectiveUsage !== undefined) {
    parts.push(formatTokenPair(effectiveUsage));
  }
  return parts.join(" · ");
}

/**
 * 单步右侧指标串：`首字 420ms · 64.5 tok/s · ↑1,240 ↓340`（缺项省略；
 * TTFT 与速率均缺失但有整步耗时时回落显示整步耗时），供 `formatStepHeader` 与 `StepGroup` 共用（ADR-0018 第 4 节）。
 */
export function formatStepMetrics(step: TimelineStep): string {
  const parts: string[] = [];
  const rate = computeTokensPerSecond(step);
  if (step.firstTokenMs !== undefined) {
    parts.push(`首字 ${formatDuration(step.firstTokenMs)}`);
  }
  if (rate !== null) {
    parts.push(formatTokensPerSecond(rate));
  }
  if (step.firstTokenMs === undefined && rate === null && step.durationMs !== undefined) {
    parts.push(formatDuration(step.durationMs));
  }
  if (step.usage !== undefined) {
    parts.push(formatTokenPair(step.usage));
  }
  return parts.join(" · ");
}

/** 单步完整步头摘要：`第 K 步 · 模型名 · 首字 ... · ... tok/s · ↑... ↓...`，缺项省略（ADR-0018 第 4 节）。 */
export function formatStepHeader(displayIndex: number, step: TimelineStep): string {
  const parts = [`第 ${displayIndex} 步`];
  if (step.model && step.model.trim() !== "") {
    parts.push(step.model);
  }
  const metrics = formatStepMetrics(step);
  if (metrics.length > 0) {
    parts.push(metrics);
  }
  return parts.join(" · ");
}

export interface TurnPresentation {
  closingStepId: string | null;
  closingText: string | null;
}

/**
 * 判定助手回合是否拥有可铺在画布底部的“纯正文收尾步”（ADR-0017 第 2 节）：
 * - 无步骤回合直接铺 `message.content`；
 * - 流式运行中与异常终态绝不铺底；
 * - 正常完成且末步 `status === "completed"`、无工具调用、正文非空时，末步正文铺底并在时间轴内去重。
 */
export function resolveTurnPresentation(
  message: Pick<ChatMessage, "content" | "status" | "steps">,
): TurnPresentation {
  const steps = message.steps ?? [];
  if (steps.length === 0) {
    return {
      closingStepId: null,
      closingText: message.content.length > 0 ? message.content : null,
    };
  }
  if (message.status !== "completed") {
    return { closingStepId: null, closingText: null };
  }
  const last = steps[steps.length - 1];
  if (
    last !== undefined &&
    last.status === "completed" &&
    last.toolCalls.length === 0 &&
    typeof last.text === "string" &&
    last.text.length > 0
  ) {
    return { closingStepId: last.id, closingText: last.text };
  }
  return { closingStepId: null, closingText: null };
}

export function approvalCardKey(item: Pick<ApprovalCardItem, "runId" | "toolUseId">): string {
  return `${item.runId}:${item.toolUseId}`;
}

export function isPendingApproval(card: ApprovalCardItem): boolean {
  return card.status === "pending" || card.status === "submitting";
}

export interface StepApprovalAssignment {
  byStepId: Map<string, ApprovalCardItem[]>;
  unmatched: ApprovalCardItem[];
}

/**
 * 按 `(runId, stepIndex)` 将回合内审批卡分发至所属步骤（ADR-0017 第 4 节）：
 * 优先精确匹配 `step.id === "${runId}:step:${stepIndex}"`；仅当未命中时允许回退匹配非规范兜底步
 * （`!/:step:\d+$/.test(step.id)` 且同 `stepIndex`），严禁跨不同 `runId` 错绑。
 */
export function assignApprovalsToSteps(
  steps: readonly TimelineStep[],
  turnApprovals: readonly ApprovalCardItem[],
): StepApprovalAssignment {
  const byStepId = new Map<string, ApprovalCardItem[]>();
  const unmatched: ApprovalCardItem[] = [];
  for (const card of turnApprovals) {
    const exactId = liveStepId(card.runId, card.stepIndex);
    const matched =
      steps.find((step) => step.id === exactId) ??
      steps.find((step) => !CANONICAL_STEP_ID_RE.test(step.id) && step.stepIndex === card.stepIndex);
    if (!matched) {
      unmatched.push(card);
      continue;
    }
    const list = byStepId.get(matched.id);
    if (list) {
      list.push(card);
    } else {
      byStepId.set(matched.id, [card]);
    }
  }
  return { byStepId, unmatched };
}

/**
 * 切回后台已结束会话时合并磁盘步骤与内存终态快照（ADR-0017 第 2 节）：
 * 1) 优先按 `step.id` 对齐；未命中时对磁盘 `fallback_step`（`id.endsWith(":step")` 且非规范格式）按 `stepIndex` 去重；
 * 2) 保留磁盘经脱敏与计时的规范字段，仅补齐磁盘因未落盘而缺失的 `text`、`thinkingText`、`hasRedactedThinking`、`error`；
 * 3) 既未命中 `id` 也未命中兜底步的未落盘快照尾部步按序追加。
 */
export function mergeTerminalSteps(
  diskSteps: readonly TraceStepDto[],
  snapshotSteps: readonly TraceStepDto[],
): TraceStepDto[] {
  const merged: TraceStepDto[] = diskSteps.map((step) => ({ ...step }));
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
    const next: TraceStepDto = { ...disk };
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

const TARGET_KEYS = ["path", "file", "file_path", "cmd", "command", "query", "pattern", "url"];

/** 从（已脱敏的）工具入参中挑一个最能说明目标的字符串字段，供子行“动作 + 目标”展示。 */
export function describeToolTarget(args: unknown): string {
  if (typeof args !== "object" || args === null || Array.isArray(args)) return "";
  const record = args as Record<string, unknown>;
  for (const key of TARGET_KEYS) {
    const value = record[key];
    if (typeof value === "string" && value.length > 0) return value;
  }
  return "";
}

/** 工具出参的纯文本视图：图片只显示来源摘要，base64 数据不展开。 */
export function formatToolOutput(output: ToolOutputDto): string {
  return output.content
    .map((item) => {
      if (item.type === "text") return item.text;
      return item.source.type === "url"
        ? `[图片] ${item.source.url}`
        : `[图片 ${item.source.mediaType}]`;
    })
    .join("\n");
}

export type TimelineRow =
  | { kind: "reasoning"; key: string; step: TimelineStep }
  | { kind: "model"; key: string; step: TimelineStep }
  | { kind: "tool"; key: string; step: TimelineStep; call: TimelineToolCall }
  | { kind: "abnormal"; key: string; step: TimelineStep };

/**
 * 将单个步骤投影为子行：① 推理行（无推理、无工具且步内无可见正文时改为 1 行模型步）；
 * ② 每个工具独占一行；③ 失败步没有 error 工具行、或取消步没有 cancelled 工具行承接时补 1 行状态。
 * 取消步里的 error 工具是取消前的真实报错，不承接中止，所以仍补中性中止行。
 */
export function buildStepRows(
  step: TimelineStep,
  options?: { hideText?: boolean },
): TimelineRow[] {
  const rows: TimelineRow[] = [];
  const hasReasoning = Boolean(step.thinkingText) || step.hasRedactedThinking === true;
  const hasVisibleText = !(options?.hideText ?? false) && Boolean(step.text);
  if (hasReasoning) {
    rows.push({ kind: "reasoning", key: `${step.id}:reasoning`, step });
  } else if (step.toolCalls.length === 0 && !hasVisibleText) {
    rows.push({ kind: "model", key: `${step.id}:model`, step });
  }
  for (const call of step.toolCalls) {
    rows.push({ kind: "tool", key: `${step.id}:tool:${call.toolUseId}`, step, call });
  }
  const carrier = step.status === "failed" ? "error" : step.status === "cancelled" ? "cancelled" : null;
  if (carrier && !step.toolCalls.some((call) => call.status === carrier)) {
    rows.push({ kind: "abnormal", key: `${step.id}:abnormal`, step });
  }
  return rows;
}

/** 将多个步骤依次展开为子行列表（保留供双端黄金契约测试使用）。 */
export function buildTimelineRows(steps: readonly TimelineStep[]): TimelineRow[] {
  return steps.flatMap((step) => buildStepRows(step, { hideText: true }));
}

export function formatToolArguments(args: unknown): string {
  try {
    return JSON.stringify(args, null, 2) ?? "";
  } catch {
    return String(args);
  }
}
