// 实时流事件到步骤时间轴的纯函数归并，以及汇总胶囊文案（契约见 ADR-0011 第 4 节）。
// 归并结果与历史投影共用 TraceStepDto 与步骤 id（`{runId}:step:{stepIndex}`），切回会话后直接换成 get_session_detail 的落盘步骤。

import type {
  ChatMessageStatus,
  ChatStreamEvent,
  RunFinishedOutcome,
  TokenUsageDto,
  ToolOutputDto,
  TraceStepDto,
  TraceToolCallDto,
} from "@/types/chat";

// 与 Rust 侧 TraceEntry.id 同构，实时步与落盘步的 key 保持一致。
export function liveStepId(runId: string, stepIndex: number): string {
  return `${runId}:step:${stepIndex}`;
}

function upsertStep(
  steps: readonly TraceStepDto[],
  runId: string,
  stepIndex: number,
  update: (step: TraceStepDto) => TraceStepDto,
): TraceStepDto[] {
  const id = liveStepId(runId, stepIndex);
  const index = steps.findIndex((step) => step.id === id);
  if (index === -1) {
    // 宿主可能跳过 step_started 直接下发增量（或事件在 ack 前缓冲），按需补建运行中步骤。
    const created: TraceStepDto = { id, stepIndex, toolCalls: [], status: "running" };
    return [...steps, update(created)];
  }
  return steps.map((step, position) => (position === index ? update(step) : step));
}

function updateToolCall(
  step: TraceStepDto,
  toolUseId: string,
  update: (call: TraceToolCallDto | undefined) => TraceToolCallDto,
): TraceStepDto {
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
  steps: readonly TraceStepDto[],
  runId: string,
  event: ChatStreamEvent,
): TraceStepDto[] {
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
    case "run_started":
    case "run_finished":
      return [...steps];
  }
}

export const ABORTED_TOOL_TEXT = "已中止";

/**
 * 取消发生在工具执行中时，内核只为正在执行的那个工具记下中止出参，后续工具不入 Trace，
 * 所以“已取消步骤的最后一个报错工具”就是被取消打断的工具：它是用户主动停止，不是故障，按中性色显示。
 */
export function isAbortedTool(step: TraceStepDto, call: TraceToolCallDto): boolean {
  return step.status === "cancelled" && call.status === "error" && step.toolCalls.at(-1) === call;
}

/**
 * 运行收口：取消/报错路径内核不补发 step_finished，仍处于 running 的步与工具在此统一闭合，
 * 保证呼吸点与运行态文案随 run_finished 立即停止。
 */
export function closeRunningSteps(
  steps: readonly TraceStepDto[],
  outcome: RunFinishedOutcome,
  errorMessage?: string,
): TraceStepDto[] {
  const aborted = outcome === "cancelled" || outcome === "failed";
  // 内核在这两条路径上不补发 tool_call_finished：失败时把运行错误写进出参，让工具行直接显示失败原因
  // （与历史投影中宿主报错工具的出参一致）；取消时写中止文案，由 isAbortedTool 判定为中性显示。
  const closingText = outcome === "failed" ? errorMessage || "执行失败" : ABORTED_TOOL_TEXT;
  return steps.map((step) => {
    const toolCalls = step.toolCalls.map((call): TraceToolCallDto => {
      if (call.status !== "running") return call;
      if (!aborted) return { ...call, status: "completed" };
      return {
        ...call,
        status: "error",
        output: call.output ?? { content: [{ type: "text", text: closingText }], isError: true },
      };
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
export function describeRunningAction(steps: readonly TraceStepDto[]): string | null {
  for (let i = steps.length - 1; i >= 0; i -= 1) {
    const running = steps[i]?.toolCalls.findLast((call) => call.status === "running");
    if (running) {
      const target = describeToolTarget(running.arguments);
      return target ? `正在执行 ${running.toolName} ${target}` : `正在执行 ${running.toolName}`;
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
  steps: readonly TraceStepDto[],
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
  | { kind: "reasoning"; key: string; step: TraceStepDto }
  | { kind: "model"; key: string; step: TraceStepDto }
  | { kind: "tool"; key: string; step: TraceStepDto; call: TraceToolCallDto }
  | { kind: "abnormal"; key: string; step: TraceStepDto };

/**
 * 每个步骤按需投影为若干子行：① 推理行（无推理且无工具时改为 1 行模型步）；② 每个工具独占一行；
 * ③ 步骤失败/中止且没有错误工具行承接时补 1 行状态。
 */
export function buildTimelineRows(steps: readonly TraceStepDto[]): TimelineRow[] {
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
    const aborted = step.status === "failed" || step.status === "cancelled";
    if (aborted && !step.toolCalls.some((call) => call.status === "error")) {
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
