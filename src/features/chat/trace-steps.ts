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

export interface LiveTimingTarget {
  startedAtMs?: number | undefined;
  pausedAtMs?: number | undefined;
  excludedWaitMs?: number | undefined;
}

export interface DirectionalTokens {
  inputTokens?: number | undefined;
  outputTokens?: number | undefined;
}

export function formatDuration(ms: number): string {
  if (ms < 1000) return `${Math.max(0, Math.round(ms))}ms`;
  return `${(ms / 1000).toFixed(1)}s`;
}

/** 运行中实时秒表格式：统一保留 1 位小数（如 `0.4s`、`12.3s`），配合 `tabular-nums` 防抖动（ADR-0019 第 2 节）。 */
export function formatLiveSeconds(ms: number): string {
  return `${(Math.max(0, ms) / 1000).toFixed(1)}s`;
}

/**
 * 计算单步或单个工具调用的实时已用耗时（毫秒，扣除人工审批挂起时长，ADR-0019 第 2 节）：
 * 缺失 `startedAtMs` 时返回 `undefined`，绝不虚构 `0.0s`。
 */
export function computeLiveElapsedMs(
  target: LiveTimingTarget,
  nowMs: number,
): number | undefined {
  if (target.startedAtMs === undefined) return undefined;
  const effectiveNow = target.pausedAtMs ?? nowMs;
  return Math.max(0, effectiveNow - target.startedAtMs - (target.excludedWaitMs ?? 0));
}

/** 汇总回合内已完成步的权威 `durationMs` 与运行步的实时耗时；无任何步可计时时返回 `undefined`。 */
export function computeTurnLiveElapsedMs(
  steps: readonly TimelineStep[],
  nowMs: number,
): number | undefined {
  let total = 0;
  let hasAny = false;
  for (const step of steps) {
    if (step.durationMs !== undefined) {
      total += Math.max(0, step.durationMs);
      hasAny = true;
    } else if (step.status === "running") {
      const live = computeLiveElapsedMs(step, nowMs);
      if (live !== undefined) {
        total += live;
        hasAny = true;
      }
    }
  }
  return hasAny ? total : undefined;
}

/** 固定英文千分位整数格式（不依赖宿主系统 locale，如 `1,240`；ADR-0018 第 4 节）。 */
export function formatTokenCount(count: number): string {
  const normalized = Math.max(0, Math.round(count));
  return String(normalized).replace(/\B(?=(\d{3})+(?!\d))/g, ",");
}

const COMPACT_UNITS = [
  { value: 1_000_000, suffix: "M" },
  { value: 1_000, suffix: "k" },
] as const;

/**
 * 按 k/M 缩写非负数值：缩写后小于 100 保留 1 位小数（`12.3k`），否则取整（`123k`）；
 * 舍入进位到下一档时升档（`999,500` → `1.0M`，不出现 `1000k`）。返回 `null` 表示低于最小档位。
 */
function formatWithUnit(value: number): string | null {
  for (let i = COMPACT_UNITS.length - 1; i >= 0; i -= 1) {
    const unit = COMPACT_UNITS[i];
    if (!unit) continue;
    const scaled = value / unit.value;
    const oneDecimal = Math.round(scaled * 10) / 10;
    if (oneDecimal < 1) continue;
    const text = oneDecimal < 100 ? oneDecimal.toFixed(1) : String(Math.round(scaled));
    const higher = COMPACT_UNITS[i - 1];
    if (higher && Math.round(scaled) >= higher.value / unit.value) continue;
    return `${text}${unit.suffix}`;
  }
  return null;
}

/**
 * 指标带（汇总条与步头次行）Token 缩写（T-041）：四舍五入后小于 `10,000` 保持千分位精确值（如 `9,999`），
 * 万级起按 k/M 缩写（`12.3k`、`123k`、`1.2M`）；展开详情仍用 `formatTokenCount` 精确值。
 */
export function formatCompactTokenCount(count: number): string {
  const normalized = Math.max(0, Math.round(count));
  if (normalized < 10_000) return formatTokenCount(normalized);
  return formatWithUnit(normalized) ?? formatTokenCount(normalized);
}

/** 指标带速率数值缩写（不含单位，T-041）：`<0.1`、百以下 1 位小数、百级取整、千级起按 k 缩写。 */
export function formatCompactRate(rate: number): string {
  if (rate < 0.1) return "<0.1";
  const oneDecimal = Math.round(rate * 10) / 10;
  if (oneDecimal < 100) return oneDecimal.toFixed(1);
  if (Math.round(rate) < 1000) return String(Math.round(rate));
  return formatWithUnit(rate) ?? String(Math.round(rate));
}

/** 上下行 Token 拆分展示：`↑上行 ↓下行`（如 `↑1,240 ↓340`；ADR-0018 第 4 节）。 */
export function formatTokenPair(usage: Pick<TokenUsageDto, "inputTokens" | "outputTokens">): string {
  return `↑${formatTokenCount(usage.inputTokens)} ↓${formatTokenCount(usage.outputTokens)}`;
}

/** 按已真实上报的方向格式化 Token：仅知上行时输出 `↑1,500`，绝不虚构 `↓0`（ADR-0019 第 2 节）。 */
export function formatDirectionalTokens(tokens: DirectionalTokens): string {
  const parts: string[] = [];
  if (tokens.inputTokens !== undefined) {
    parts.push(`↑${formatTokenCount(tokens.inputTokens)}`);
  }
  if (tokens.outputTokens !== undefined) {
    parts.push(`↓${formatTokenCount(tokens.outputTokens)}`);
  }
  return parts.join(" ");
}

/** 提取单步已真实上报的上下行用量：优先权威 `usage`，其次流中 `liveUsage`；未上报方向保持 `undefined`。 */
export function aggregateStepTokens(
  step: Pick<TimelineStep, "usage" | "liveUsage">,
): DirectionalTokens | undefined {
  if (step.usage !== undefined) {
    return {
      inputTokens: step.usage.inputTokens,
      outputTokens: step.usage.outputTokens,
    };
  }
  if (step.liveUsage !== undefined) {
    const result: DirectionalTokens = {};
    if (step.liveUsage.inputTokens !== undefined) {
      result.inputTokens = step.liveUsage.inputTokens;
    }
    if (step.liveUsage.outputTokens !== undefined) {
      result.outputTokens = step.liveUsage.outputTokens;
    }
    if (result.inputTokens !== undefined || result.outputTokens !== undefined) {
      return result;
    }
  }
  return undefined;
}

/**
 * 聚合回合级真实上下行 Token（ADR-0019 第 2 节）：
 * - 运行中（`streaming`）：分步累加 `usage ?? liveUsage` 中已真实上报的方向，绝不虚构未上报方向；
 * - 终态：若所有步骤均无权威 `step.usage` 且 `messageUsage` 为全零 `0/0`（如流中途取消/报错），返回 `undefined` 省略 Token 组；
 *   其余情况优先采用 `messageUsage`，缺失时按各步累加。
 */
export function aggregateTurnTokens(
  steps: readonly Pick<TimelineStep, "usage" | "liveUsage">[],
  messageUsage?: TokenUsageDto,
  status?: ChatMessageStatus,
): DirectionalTokens | undefined {
  if (status === "streaming") {
    let inputSum = 0;
    let outputSum = 0;
    let hasInput = false;
    let hasOutput = false;
    for (const step of steps) {
      const part = aggregateStepTokens(step);
      if (!part) continue;
      if (part.inputTokens !== undefined) {
        inputSum += part.inputTokens;
        hasInput = true;
      }
      if (part.outputTokens !== undefined) {
        outputSum += part.outputTokens;
        hasOutput = true;
      }
    }
    if (!hasInput && !hasOutput) return undefined;
    return {
      ...(hasInput ? { inputTokens: inputSum } : {}),
      ...(hasOutput ? { outputTokens: outputSum } : {}),
    };
  }

  const hasAuthoritativeStepUsage = steps.some((step) => step.usage !== undefined);
  if (messageUsage !== undefined) {
    if (
      !hasAuthoritativeStepUsage &&
      messageUsage.inputTokens === 0 &&
      messageUsage.outputTokens === 0
    ) {
      return undefined;
    }
    return {
      inputTokens: messageUsage.inputTokens,
      outputTokens: messageUsage.outputTokens,
    };
  }

  let inputSum = 0;
  let outputSum = 0;
  let hasInput = false;
  let hasOutput = false;
  for (const step of steps) {
    const part = aggregateStepTokens(step);
    if (!part) continue;
    if (part.inputTokens !== undefined) {
      inputSum += part.inputTokens;
      hasInput = true;
    }
    if (part.outputTokens !== undefined) {
      outputSum += part.outputTokens;
      hasOutput = true;
    }
  }
  if (!hasInput && !hasOutput) return undefined;
  return {
    ...(hasInput ? { inputTokens: inputSum } : {}),
    ...(hasOutput ? { outputTokens: outputSum } : {}),
  };
}

/** 判定运行中步骤是否处于“等待首字”阶段且具备可计时的 `startedAtMs`（ADR-0019 第 2 节）。 */
export function isStepWaitingForFirstToken(step: TimelineStep): boolean {
  return (
    step.status === "running" &&
    step.startedAtMs !== undefined &&
    step.firstTokenMs === undefined &&
    step.modelDurationMs === undefined &&
    !step.thinkingText &&
    !step.hasRedactedThinking &&
    !step.text &&
    step.toolCalls.length === 0
  );
}

/** 按严格优先级推导流式运行态阶段文案：等待审批 → 正在执行的工具 → 等待模型响应 → 正在思考 → 正在生成。 */
export function resolveStreamingPhase(
  message: Pick<ChatMessage, "content" | "isThinking" | "steps">,
  hasPendingApproval: boolean,
): string {
  if (hasPendingApproval) return "等待审批";
  const steps = message.steps ?? [];
  const runningTool = describeRunningAction(steps);
  if (runningTool !== null) return runningTool;
  if (steps.some((step) => step.toolCalls.some((call) => call.status === "running"))) {
    return "正在执行工具";
  }
  if (steps.length === 0) {
    if (message.content.length === 0 && message.isThinking) return "正在思考";
    if (message.content.length === 0) return "等待模型响应";
    return "正在生成";
  }
  const latest = steps[steps.length - 1];
  if (
    latest &&
    latest.status === "running" &&
    latest.firstTokenMs === undefined &&
    latest.modelDurationMs === undefined &&
    !latest.thinkingText &&
    !latest.hasRedactedThinking &&
    !latest.text &&
    latest.toolCalls.length === 0
  ) {
    return "等待模型响应";
  }
  if (
    latest &&
    latest.status === "running" &&
    !latest.text &&
    (message.isThinking || Boolean(latest.thinkingText) || latest.hasRedactedThinking === true)
  ) {
    return "正在思考";
  }
  return "正在生成";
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

/** 终态顶部汇总条前缀文案：`已完成 N 步` / `已停止 N 步` / `未完成 N 步` / `已达步数上限 N 步`。 */
export function formatStepStatusLabel(
  steps: readonly TimelineStep[],
  status: ChatMessageStatus | undefined,
): string {
  const label = TERMINAL_LABELS[status === undefined || status === "streaming" ? "completed" : status];
  return `${label} ${steps.length} 步`;
}

/** 完成态胶囊文案：`已完成 N 步 · X.Xs · ↑上行 ↓下行`；缺耗时、单向用量或未收敛全零终态时省略对应段（ADR-0018/0019）。 */
export function formatStepSummary(
  steps: readonly TimelineStep[],
  status: ChatMessageStatus | undefined,
  usage?: TokenUsageDto,
): string {
  const parts = [formatStepStatusLabel(steps, status)];
  const timed = steps.filter((step) => step.durationMs !== undefined);
  if (timed.length > 0) {
    parts.push(formatDuration(timed.reduce((sum, step) => sum + (step.durationMs ?? 0), 0)));
  }
  const effectiveTokens = aggregateTurnTokens(steps, usage, status);
  if (effectiveTokens !== undefined) {
    const tokenText = formatDirectionalTokens(effectiveTokens);
    if (tokenText.length > 0) {
      parts.push(tokenText);
    }
  }
  return parts.join(" · ");
}

/**
 * 单步右侧指标串：`首字 420ms · 64.5 tok/s · ↑1,240 ↓340`（缺项省略；
 * 仅知单向真实用量时不虚构 `↓0`；TTFT 与速率均缺失但有整步耗时时回落显示整步耗时）。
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
  const stepTokens = aggregateStepTokens(step);
  if (stepTokens !== undefined) {
    const tokenText = formatDirectionalTokens(stepTokens);
    if (tokenText.length > 0) {
      parts.push(tokenText);
    }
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
