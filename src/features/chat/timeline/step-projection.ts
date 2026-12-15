// 步骤时间轴视图投影、流式阶段推导、纯正文收尾判定与流内审批归位（ADR-0017 / ADR-0019）。
// 单向依赖 step-reducer 与 tool-presenters，零反向引用。

import { firstNonEmptyLine } from "@/lib/format";
import type { IpcError } from "@/types/ipc-common";
import type { ApprovalCardItem, ChatMessage, TimelineStep, TimelineToolCall } from "@/types/ui-chat";

import { formatToolOutput } from "./step-format";
import { CANONICAL_STEP_ID_RE, liveStepId } from "./step-reducer";
import { parseTerminalOutput, terminalStatusLabel } from "./terminal-output";
import { presentTool } from "./tool-presenters";

/** 判定运行中步骤是否处于“等待首字”阶段且具备可计时的 `startedAtMs`（ADR-0019 第 2 节）。 */
export function isStepWaitingForFirstToken(step: TimelineStep): boolean {
  return (
    step.status === "running" &&
    step.retryWait === undefined &&
    step.startedAtMs !== undefined &&
    step.firstTokenMs === undefined &&
    step.modelDurationMs === undefined &&
    !step.thinkingText &&
    !step.hasRedactedThinking &&
    !step.text &&
    step.toolCalls.length === 0
  );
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

/** 按严格优先级推导流式运行态阶段文案：等待审批 → 正在执行的工具 → 等待模型响应 → 正在思考 → 正在生成。 */
export function resolveStreamingPhase(
  message: Pick<ChatMessage, "content" | "isThinking" | "steps">,
  hasPendingApproval: boolean,
): string {
  if (hasPendingApproval) return "等待审批";
  const steps = message.steps ?? [];
  if (steps.some((step) => step.status === "running" && step.retryWait !== undefined)) {
    return "等待重试";
  }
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

/** 兜底槽位（无匹配工具行）是否需展示该审批项：批准后直接退场，仅未决或拒绝/中止留痕（T-053）。 */
export function isVisibleFallbackApproval(card: ApprovalCardItem): boolean {
  return card.status !== "approved";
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

export interface StepToolApprovalPartition {
  byToolUseId: Map<string, ApprovalCardItem[]>;
  trailing: ApprovalCardItem[];
}

/** 将归属单步的审批卡按 toolUseId 挂到对应工具行，未命中任何工具行的归入步末兜底列表。 */
export function partitionStepApprovals(
  toolCalls: readonly TimelineToolCall[],
  approvals: readonly ApprovalCardItem[],
): StepToolApprovalPartition {
  const byToolUseId = new Map<string, ApprovalCardItem[]>();
  const matchedKeys = new Set<string>();
  for (const card of approvals) {
    const list = byToolUseId.get(card.toolUseId);
    if (list) {
      list.push(card);
    } else {
      byToolUseId.set(card.toolUseId, [card]);
    }
  }
  for (const call of toolCalls) {
    for (const card of byToolUseId.get(call.toolUseId) ?? []) {
      matchedKeys.add(approvalCardKey(card));
    }
  }
  const trailing = approvals.filter((card) => !matchedKeys.has(approvalCardKey(card)));
  return { byToolUseId, trailing };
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
  const carrier =
    step.status === "failed" ? "error" : step.status === "cancelled" ? "cancelled" : null;
  if (carrier && !step.toolCalls.some((call) => call.status === carrier)) {
    rows.push({ kind: "abnormal", key: `${step.id}:abnormal`, step });
  }
  return rows;
}

export function formatDeniedApprovalNote(
  deniedCard: ApprovalCardItem | undefined,
): string | undefined {
  if (!deniedCard) return undefined;
  return deniedCard.resolvedReason ? `已拒绝：${deniedCard.resolvedReason}` : "已拒绝";
}

/**
 * 统一解析报错工具行下方展示的错误文案及其是否完整承接本轮 `alertError`：
 * `ToolRow` 渲染与 `hasTimelineCarryingChatError` 判定共用此单一真相源，确保绝不出现
 * “输入舱横幅被抑制但工具行只显示退出码/首行/拒绝原因而吞掉或截断真实错误”的分歧。
 */
export function resolveToolErrorDisplay(
  call: TimelineToolCall,
  stepError: string | undefined,
  deniedNote: string | undefined,
  alertError: string | undefined,
): { text: string; isAlert: boolean } {
  const rawOutput = call.output ? formatToolOutput(call.output).trim() : "";
  const terminalParsed =
    call.toolName === "exec" && rawOutput !== ""
      ? parseTerminalOutput(rawOutput)
      : null;
  const terminalErrorNote = terminalParsed ? terminalStatusLabel(terminalParsed.status) : undefined;
  const normalizedAlert = alertError?.trim();
  const stepMatchesAlert =
    normalizedAlert !== undefined &&
    normalizedAlert !== "" &&
    stepError?.trim() === normalizedAlert;

  // 1. exec 规范出参优先展示状态摘要（如“退出码 1”），仅当摘要本身即完整错误时才算承接。
  if (terminalErrorNote) {
    return {
      text: terminalErrorNote,
      isAlert: stepMatchesAlert && terminalErrorNote === normalizedAlert,
    };
  }

  // 2. 存在非空出参：仅当整段出参恰好等于本轮 alertError（如 closeRunningSteps 写入的失败原因）时
  //    完整展示不截断并接管 role="alert"；其余常规工具出参保持首行摘要且不吞掉步级错误。
  if (rawOutput !== "") {
    if (stepMatchesAlert && rawOutput === normalizedAlert) {
      return { text: rawOutput, isAlert: true };
    }
    return { text: firstNonEmptyLine(rawOutput), isAlert: false };
  }

  // 3. 无出参且附带拒绝审批说明：优先展示拒绝说明，不吞掉不同内容的 alertError。
  if (deniedNote) {
    return {
      text: deniedNote,
      isAlert: stepMatchesAlert && deniedNote.trim() === normalizedAlert,
    };
  }

  // 4. 无出参且无拒绝说明：回退至完整 step.error（不截断）。
  if (stepError && stepError.trim() !== "") {
    return {
      text: stepError,
      isAlert: stepMatchesAlert,
    };
  }

  return { text: "执行失败", isAlert: false };
}

/** 判定错误是否属于必须跳转设置修复的鉴权/计费/凭据类错误（仅呈现「前往设置」，绝不呈现「重试 / 继续」）。 */
export function isSettingsFixRequiredError(error: IpcError | null | undefined): boolean {
  if (!error) return false;
  return (
    error.category === "auth" ||
    error.category === "billing" ||
    error.code === "MISSING_API_KEY" ||
    error.code === "CREDENTIAL_ERROR"
  );
}

/**
 * 判断当前会话的 chatError 是否已由最新失败回合的步骤时间轴（异常行或报错工具行）完整承接：
 * 需要输入舱快捷修复按钮（缺密钥、钥匙串、鉴权/计费、工作区失效）的错误保留输入舱横幅，
 * 其余仅在时间轴实际完整展示同一失败原因时收口输入舱横幅，避免一错两显或吞错。
 */
export function hasTimelineCarryingChatError(
  messages: readonly ChatMessage[],
  chatError: IpcError | null,
  approvals: readonly ApprovalCardItem[] = [],
): boolean {
  if (!chatError) return false;
  if (isSettingsFixRequiredError(chatError) || chatError.code === "INVALID_WORKSPACE") {
    return false;
  }
  const last = messages.at(-1);
  if (!last || last.role !== "assistant" || last.status !== "failed") return false;
  const steps = last.steps ?? [];
  if (steps.length === 0) return false;

  const turnApprovals = last.runId
    ? approvals.filter((item) => item.runId === last.runId)
    : [];
  const { byStepId } = assignApprovalsToSteps(steps, turnApprovals);

  return steps.some((step) => {
    if (step.status !== "failed") return false;
    const errorTools = step.toolCalls.filter((call) => call.status === "error");
    if (errorTools.length === 0) {
      return step.error === chatError.message;
    }
    const { byToolUseId } = partitionStepApprovals(
      step.toolCalls,
      byStepId.get(step.id) ?? [],
    );
    return errorTools.some((call) => {
      const deniedCard = (byToolUseId.get(call.toolUseId) ?? []).find(
        (card) => card.status === "denied",
      );
      const deniedNote = formatDeniedApprovalNote(deniedCard);
      return resolveToolErrorDisplay(call, step.error, deniedNote, chatError.message).isAlert;
    });
  });
}
