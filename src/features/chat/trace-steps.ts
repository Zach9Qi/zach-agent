// 实时流事件到步骤时间轴的纯函数归并，以及汇总胶囊文案（契约见 ADR-0011 第 4 节）。
// 归并结果与历史投影共用 TraceStepDto 与步骤 id（`{runId}:step:{stepIndex}`），切回会话后直接换成 get_session_detail 的落盘步骤。

import type {
  ChatMessageStatus,
  ChatStreamEvent,
  LiveOutput,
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

function upsertStep(
  steps: readonly TimelineStep[],
  runId: string,
  stepIndex: number,
  update: (step: TimelineStep) => TimelineStep,
): TimelineStep[] {
  const id = liveStepId(runId, stepIndex);
  const index = steps.findIndex((step) => step.id === id);
  if (index === -1) {
    // 宿主可能跳过 step_started 直接下发增量（或事件在 ack 前缓冲），按需补建运行中步骤。
    const created: TimelineStep = { id, stepIndex, toolCalls: [], status: "running" };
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

/** 将单个流事件归并进当前回合的步骤列表；与步骤无关的事件原样返回。 */
export function applyStepEvent(
  steps: readonly TimelineStep[],
  runId: string,
  event: ChatStreamEvent,
): TimelineStep[] {
  switch (event.type) {
    case "step_started":
    case "text_delta":
      return upsertStep(steps, runId, event.stepIndex, (step) => step);
    case "thinking_delta":
      return upsertStep(steps, runId, event.stepIndex, (step) => ({
        ...step,
        thinkingText: (step.thinkingText ?? "") + event.delta,
      }));
    case "redacted_thinking":
      return upsertStep(steps, runId, event.stepIndex, (step) => ({
        ...step,
        hasRedactedThinking: true,
      }));
    case "tool_call_started":
      return upsertStep(steps, runId, event.stepIndex, (step) =>
        updateToolCall(step, event.toolUseId, (call) => ({
          ...call,
          toolUseId: event.toolUseId,
          toolName: event.toolName,
          arguments: event.arguments,
          status: "running",
        })),
      );
    case "tool_output_delta":
      return upsertStep(steps, runId, event.stepIndex, (step) =>
        updateToolCall(step, event.toolUseId, (call) => ({
          toolUseId: event.toolUseId,
          toolName: call?.toolName ?? "",
          arguments: call?.arguments ?? {},
          status: call?.status ?? "running",
          ...(call?.output ? { output: call.output } : {}),
          ...(call?.durationMs !== undefined ? { durationMs: call.durationMs } : {}),
          liveOutput: appendLiveOutput(call?.liveOutput, event.text),
        })),
      );
    case "tool_call_finished":
      return upsertStep(steps, runId, event.stepIndex, (step) =>
        updateToolCall(step, event.toolUseId, (call) => ({
          toolUseId: event.toolUseId,
          toolName: event.toolName,
          arguments: call?.arguments ?? {},
          output: event.output,
          durationMs: event.durationMs,
          status: event.output.isError ? "error" : "completed",
        })),
      );
    case "step_finished":
      return upsertStep(steps, runId, event.stepIndex, (step) => ({
        ...step,
        durationMs: event.durationMs,
        usage: event.usage,
        ...(event.stopReason ? { stopReason: event.stopReason } : {}),
        ...(event.model ? { model: event.model } : {}),
        status: "completed",
      }));
    case "approval_requested":
    case "approval_resolved":
    case "run_started":
    case "run_finished":
      return [...steps];
  }
}

/** 移除实时视图层字段，还原为纯历史投影结构（用于会话切换回退快照，切回会话后只展示历史投影）。 */
export function stripLiveOutput(steps: readonly TimelineStep[]): TraceStepDto[] {
  return steps.map((step) => ({
    ...step,
    toolCalls: step.toolCalls.map((call): TraceToolCallDto => {
      if (!("liveOutput" in call)) return call;
      const copy: TimelineToolCall = { ...call };
      delete copy.liveOutput;
      return copy;
    }),
  }));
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
  return steps.map((step) => {
    const toolCalls = step.toolCalls.map((call): TimelineToolCall => {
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

export function formatTokens(total: number): string {
  if (total < 1000) return `${total} tokens`;
  return `${(total / 1000).toFixed(1)}k tokens`;
}

function totalTokens(usage: TokenUsageDto): number {
  return usage.inputTokens + usage.outputTokens;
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

/** 完成态胶囊文案：`已完成 N 步 · X.Xs · Y tokens`；缺耗时或用量（旧会话兜底步骤）时省略对应段。 */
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
  const stepUsage = steps.filter((step) => step.usage !== undefined);
  const tokens = usage
    ? totalTokens(usage)
    : stepUsage.length > 0
      ? stepUsage.reduce((sum, step) => sum + (step.usage ? totalTokens(step.usage) : 0), 0)
      : null;
  if (tokens !== null) {
    parts.push(formatTokens(tokens));
  }
  return parts.join(" · ");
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
 * 每个步骤按需投影为若干子行：① 推理行（无推理且无工具时改为 1 行模型步）；② 每个工具独占一行；
 * ③ 失败步没有 error 工具行、或取消步没有 cancelled 工具行承接时补 1 行状态。
 * 取消步里的 error 工具是取消前的真实报错，不承接中止，所以仍补中性中止行。
 */
export function buildTimelineRows(steps: readonly TimelineStep[]): TimelineRow[] {
  const rows: TimelineRow[] = [];
  for (const step of steps) {
    const hasReasoning = Boolean(step.thinkingText) || step.hasRedactedThinking === true;
    if (hasReasoning) {
      rows.push({ kind: "reasoning", key: `${step.id}:reasoning`, step });
    } else if (step.toolCalls.length === 0) {
      rows.push({ kind: "model", key: `${step.id}:model`, step });
    }
    for (const call of step.toolCalls) {
      rows.push({ kind: "tool", key: `${step.id}:tool:${call.toolUseId}`, step, call });
    }
    const carrier = step.status === "failed" ? "error" : step.status === "cancelled" ? "cancelled" : null;
    if (carrier && !step.toolCalls.some((call) => call.status === carrier)) {
      rows.push({ kind: "abnormal", key: `${step.id}:abnormal`, step });
    }
  }
  return rows;
}

export function formatToolArguments(args: unknown): string {
  try {
    return JSON.stringify(args, null, 2) ?? "";
  } catch {
    return String(args);
  }
}
