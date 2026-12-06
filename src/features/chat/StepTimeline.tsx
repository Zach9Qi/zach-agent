import {
  ChevronRight,
  CircleSlash,
  CircleX,
  Lightbulb,
  ListChecks,
  MessageSquareText,
  type LucideIcon,
} from "lucide-react";
import { useId, useState, type ReactNode } from "react";

import { cn } from "@/lib/cn";
import { Collapse } from "@/lib/ui/collapse";
import type {
  ApprovalCardItem,
  ApprovalDecision,
  ChatMessageStatus,
  TimelineStep,
  TimelineToolCall,
} from "@/types/chat";

import { ApprovalCard } from "./ApprovalCard";
import { MarkdownContent } from "./MarkdownContent";
import { presentTool } from "./tool-presenters";
import {
  ABORTED_TOOL_TEXT,
  approvalCardKey,
  buildStepRows,
  computeTokensPerSecond,
  formatDuration,
  formatStepMetrics,
  formatTokenCount,
  formatTokenPair,
  formatTokensPerSecond,
  formatToolOutput,
  isPendingApproval,
} from "./trace-steps";

const ROW =
  "flex w-full min-w-0 items-center gap-2 rounded-sm px-2 text-left transition-colors duration-140 ease-apple " +
  "hover:bg-fill-hover focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none";

const DETAIL_BLOCK =
  "mb-1.5 ml-7.5 max-h-48 overflow-auto rounded-sm bg-surface-subtle p-2.5 font-mono text-meta text-fg-secondary";

const NOOP_APPROVAL = () => undefined;

function BreathingDot() {
  return <span aria-hidden className="size-1.5 shrink-0 rounded-full bg-fg-secondary animate-breathe" />;
}

function Metric({ running, durationMs }: { running: boolean; durationMs: number | undefined }) {
  if (running) return <BreathingDot />;
  if (durationMs === undefined) return null;
  return (
    <span className="shrink-0 text-meta text-fg-secondary tabular-nums">{formatDuration(durationMs)}</span>
  );
}

function firstLine(text: string): string {
  return text.trim().split(/\r?\n/)[0] ?? "";
}

function UsageDetail({ step, includeModel = false }: { step: TimelineStep; includeModel?: boolean }) {
  const modelName = step.model && step.model.trim() !== "" ? step.model : null;
  const rate = computeTokensPerSecond(step);
  const timingParts: string[] = [];
  if (step.firstTokenMs !== undefined) {
    timingParts.push(`首字 ${formatDuration(step.firstTokenMs)}`);
  }
  if (step.modelDurationMs !== undefined) {
    timingParts.push(`模型 ${formatDuration(step.modelDurationMs)}`);
  }
  if (step.durationMs !== undefined) {
    timingParts.push(`整步 ${formatDuration(step.durationMs)}`);
  }
  if (rate !== null) {
    timingParts.push(formatTokensPerSecond(rate));
  }

  const tokenExtras: string[] = [];
  if (step.usage?.cacheReadTokens !== undefined) {
    tokenExtras.push(`缓存读 ${formatTokenCount(step.usage.cacheReadTokens)}`);
  }
  if (step.usage?.cacheCreationTokens !== undefined) {
    tokenExtras.push(`缓存写 ${formatTokenCount(step.usage.cacheCreationTokens)}`);
  }
  if (step.usage?.reasoningTokens !== undefined) {
    tokenExtras.push(`推理 ${formatTokenCount(step.usage.reasoningTokens)}`);
  }

  const showModel = includeModel && modelName !== null;
  if (!showModel && timingParts.length === 0 && !step.usage) return null;

  return (
    <div className="mt-2 space-y-0.5 tabular-nums">
      {showModel && <p>模型 {modelName}</p>}
      {timingParts.length > 0 && <p>耗时 {timingParts.join(" · ")}</p>}
      {step.usage && (
        <p>
          Token {formatTokenPair(step.usage)}
          {tokenExtras.length > 0 ? ` · ${tokenExtras.join(" · ")}` : ""}
        </p>
      )}
    </div>
  );
}

interface ExpandableRowProps {
  label: string;
  icon: LucideIcon;
  action: string;
  target: string;
  danger?: boolean;
  // 时间轴与所属步骤均已展开且该行为运行中终端时自动展开一次；用户手动收起后不再抢夺，结束后不自动收起（T-034 Q1）。
  autoExpand?: boolean;
  metric: ReactNode;
  // 行下方的说明文字：报错原因用 text-danger，用户主动中止用中性灰。
  note?: { text: string; tone: "danger" | "neutral" } | undefined;
  detailLabel: string;
  afterDetail?: ReactNode;
  children: ReactNode;
}

function ExpandableRow({
  label,
  icon: Icon,
  action,
  target,
  danger = false,
  autoExpand = false,
  metric,
  note,
  detailLabel,
  afterDetail,
  children,
}: ExpandableRowProps) {
  const [open, setOpen] = useState(autoExpand);
  const [hasAutoExpanded, setHasAutoExpanded] = useState(autoExpand);
  if (autoExpand && !hasAutoExpanded) {
    setHasAutoExpanded(true);
    setOpen(true);
  }
  const detailId = useId();
  return (
    <li data-timeline-row={label}>
      <button
        type="button"
        aria-expanded={open}
        aria-controls={detailId}
        onClick={() => setOpen((value) => !value)}
        className={cn(ROW, "h-7 text-ui")}
      >
        <Icon
          size={14}
          strokeWidth={1.6}
          aria-hidden
          className={cn("shrink-0", danger ? "text-danger" : "text-fg-secondary")}
        />
        <span className="min-w-0 flex-1 truncate">
          <span className="text-fg">{action}</span>
          {/* 空格须作为独立文本节点，写进 span 内会在可访问名称计算中被裁掉 */}
          {target && " "}
          {target && <span className="text-fg-secondary">{target}</span>}
        </span>
        {metric}
      </button>
      {note && (
        <p
          className={cn(
            "truncate pb-1 pl-7.5 text-meta",
            note.tone === "danger" ? "text-danger" : "text-fg-secondary",
          )}
        >
          {note.text}
        </p>
      )}
      <Collapse open={open} id={detailId}>
        <section aria-label={detailLabel} className={DETAIL_BLOCK}>
          {children}
        </section>
      </Collapse>
      {afterDetail}
    </li>
  );
}

function ReasoningRow({ step }: { step: TimelineStep }) {
  const running = step.status === "running" && step.toolCalls.length === 0;
  const target = step.thinkingText ? firstLine(step.thinkingText) : "内容已加密";
  return (
    <ExpandableRow
      label="reasoning"
      icon={Lightbulb}
      action="推理"
      target={target}
      metric={<Metric running={running} durationMs={step.toolCalls.length === 0 ? step.durationMs : undefined} />}
      detailLabel="推理与 Token 详情"
    >
      {step.thinkingText && <pre className="whitespace-pre-wrap">{step.thinkingText}</pre>}
      {step.hasRedactedThinking && (
        <p className={cn(step.thinkingText && "mt-2")}>部分推理内容已由模型加密，无法查看</p>
      )}
      <UsageDetail step={step} includeModel />
    </ExpandableRow>
  );
}

function ModelRow({ step }: { step: TimelineStep }) {
  const modelName = step.model && step.model.trim() !== "" ? step.model : null;
  return (
    <ExpandableRow
      label="model"
      icon={MessageSquareText}
      action="模型响应"
      target={modelName ?? ""}
      metric={<Metric running={step.status === "running"} durationMs={step.durationMs} />}
      detailLabel="模型步详情"
    >
      <p>模型 {modelName ?? "未知"}</p>
      {step.stopReason && (
        <p>
          停止原因 {step.stopReason.kind}
          {step.stopReason.kind === "other" ? ` ${step.stopReason.value}` : ""}
        </p>
      )}
      <UsageDetail step={step} />
    </ExpandableRow>
  );
}

function ToolRow({
  step,
  call,
  stepVisible,
  approvals,
  latestPendingApprovalKey,
  onResolveApproval,
}: {
  step: TimelineStep;
  call: TimelineToolCall;
  stepVisible: boolean;
  approvals: readonly ApprovalCardItem[];
  latestPendingApprovalKey: string | null;
  onResolveApproval: (item: ApprovalCardItem, decision: ApprovalDecision) => void;
}) {
  const isError = call.status === "error";
  const cancelled = call.status === "cancelled";
  const presentation = presentTool(call);
  // 用户主动停止不是故障：cancelled 工具中性显示，说明固定为中止文案；出参（可能带 isError 的真实输出）只在展开区审计。
  const note = cancelled
    ? { text: ABORTED_TOOL_TEXT, tone: "neutral" as const }
    : isError
      ? {
          text:
            presentation.errorNote ||
            firstLine(call.output ? formatToolOutput(call.output) : "") ||
            step.error ||
            "执行失败",
          tone: "danger" as const,
        }
      : undefined;
  const { icon, action, target } = presentation;
  const afterDetail =
    approvals.length > 0 ? (
      <div className="pl-2">
        {approvals.map((card) => {
          const key = approvalCardKey(card);
          return (
            <ApprovalCard
              key={key}
              item={card}
              autoFocus={key === latestPendingApprovalKey}
              onResolve={onResolveApproval}
            />
          );
        })}
      </div>
    ) : undefined;
  return (
    <ExpandableRow
      label="tool"
      icon={icon}
      action={action}
      target={target}
      danger={isError}
      autoExpand={stepVisible && call.toolName === "terminal_exec" && call.status === "running"}
      metric={<Metric running={call.status === "running"} durationMs={call.durationMs} />}
      note={note}
      detailLabel={`${action}${target ? ` ${target}` : ""} 的详情`}
      afterDetail={afterDetail}
    >
      {presentation.detail}
    </ExpandableRow>
  );
}

function AbnormalRow({ step }: { step: TimelineStep }) {
  const failed = step.status === "failed";
  const Icon = failed ? CircleX : CircleSlash;
  return (
    <li data-timeline-row="abnormal">
      <div className="flex h-7 min-w-0 items-center gap-2 px-2 text-ui">
        <Icon
          size={14}
          strokeWidth={1.6}
          aria-hidden
          className={cn("shrink-0", failed ? "text-danger" : "text-fg-secondary")}
        />
        <span className="min-w-0 flex-1 truncate text-fg">{failed ? "执行失败" : "已中止"}</span>
      </div>
      {failed && step.error && <p className="truncate pb-1 pl-7.5 text-meta text-danger">{step.error}</p>}
    </li>
  );
}

function inferTimelineStatus(steps: readonly TimelineStep[], running: boolean): ChatMessageStatus {
  if (running) return "streaming";
  if (steps.some((step) => step.status === "failed")) return "failed";
  if (steps.some((step) => step.status === "cancelled")) return "cancelled";
  return "completed";
}

function computeStepAutoOpen(
  turnStatus: ChatMessageStatus,
  step: TimelineStep,
  isLastStep: boolean,
  totalSteps: number,
): boolean {
  if (turnStatus === "streaming") return true;
  if (turnStatus === "completed") {
    if (totalSteps === 1) return true;
    return step.status === "failed";
  }
  return (
    isLastStep ||
    step.status !== "completed" ||
    step.toolCalls.some((call) => call.status === "error" || call.status === "cancelled")
  );
}

interface StepGroupProps {
  step: TimelineStep;
  displayIndex: number;
  totalSteps: number;
  isLastStep: boolean;
  turnStatus: ChatMessageStatus;
  outerOpen: boolean;
  hideText: boolean;
  approvals: readonly ApprovalCardItem[];
  latestPendingApprovalKey: string | null;
  onResolveApproval: (item: ApprovalCardItem, decision: ApprovalDecision) => void;
}

// 单步聚合容器：轻量步头支持按步折叠，严禁卡片套框、彩色左竖条、渐变与阴影（ADR-0017 第 3–4 节）。
function StepGroup({
  step,
  displayIndex,
  totalSteps,
  isLastStep,
  turnStatus,
  outerOpen,
  hideText,
  approvals,
  latestPendingApprovalKey,
  onResolveApproval,
}: StepGroupProps) {
  const stepAutoOpen = computeStepAutoOpen(turnStatus, step, isLastStep, totalSteps);
  const stepLockedOpen = approvals.some(isPendingApproval);
  const [manualOpen, setManualOpen] = useState<boolean | null>(null);
  const effectiveOpen = stepLockedOpen || (manualOpen ?? stepAutoOpen);
  const bodyId = useId();

  function handleStepToggle() {
    // 存在 pending/submitting 审批卡锁定展开期间，忽略折叠点击以免破坏原有展开记忆（ADR-0017 第 4 节）。
    if (stepLockedOpen) return;
    setManualOpen(!(manualOpen ?? stepAutoOpen));
  }

  const label = `第 ${displayIndex} 步`;
  const modelName = step.model && step.model.trim() !== "" ? step.model : null;
  const metricsText = formatStepMetrics(step);

  const rows = buildStepRows(step, { hideText });
  const leadRow = rows.find((row) => row.kind === "reasoning" || row.kind === "model");
  const toolRows = rows.filter((row): row is Extract<typeof row, { kind: "tool" }> => row.kind === "tool");
  const abnormalRow = rows.find((row) => row.kind === "abnormal");
  const visibleStepText = !hideText && step.text ? step.text : null;

  const approvalsByToolUseId = new Map<string, ApprovalCardItem[]>();
  const matchedApprovalKeys = new Set<string>();
  for (const card of approvals) {
    const list = approvalsByToolUseId.get(card.toolUseId);
    if (list) {
      list.push(card);
    } else {
      approvalsByToolUseId.set(card.toolUseId, [card]);
    }
  }
  for (const row of toolRows) {
    for (const card of approvalsByToolUseId.get(row.call.toolUseId) ?? []) {
      matchedApprovalKeys.add(approvalCardKey(card));
    }
  }
  const trailingApprovals = approvals.filter((card) => !matchedApprovalKeys.has(approvalCardKey(card)));
  const stepVisible = outerOpen && effectiveOpen;

  return (
    <li data-timeline-step={step.id} data-step-index={step.stepIndex}>
      <button
        type="button"
        aria-expanded={effectiveOpen}
        aria-controls={bodyId}
        onClick={handleStepToggle}
        className={cn(ROW, "h-7 text-ui")}
      >
        <ChevronRight
          size={14}
          strokeWidth={1.6}
          aria-hidden
          className={cn(
            "shrink-0 text-fg-secondary transition-transform duration-180 ease-apple",
            effectiveOpen && "rotate-90",
          )}
        />
        <span className="flex min-w-0 flex-1 items-center gap-1.5">
          <span className="shrink-0 text-fg">{label}</span>
          {/* 空格须作为独立文本节点，确保按钮可访问名称在步序、模型与右侧指标间保持清晰分隔 */}
          {modelName && " "}
          {modelName && (
            <span data-step-model title={modelName} className="min-w-0 truncate text-meta text-fg-secondary">
              {modelName}
            </span>
          )}
        </span>
        {metricsText && " "}
        {metricsText && (
          <span data-step-metrics className="shrink-0 text-meta text-fg-secondary tabular-nums">
            {metricsText}
          </span>
        )}
        {step.status === "running" && <BreathingDot />}
      </button>

      <Collapse open={effectiveOpen} id={bodyId}>
        <div className="space-y-1 pt-0.5 pb-1 pl-3">
          {leadRow && (
            <ul aria-label={`${label}推理与响应`} className="space-y-0.5">
              {leadRow.kind === "reasoning" ? (
                <ReasoningRow key={leadRow.key} step={leadRow.step} />
              ) : (
                <ModelRow key={leadRow.key} step={leadRow.step} />
              )}
            </ul>
          )}

          {visibleStepText !== null && (
            <div data-step-text className="px-2 py-1 text-body text-fg">
              <MarkdownContent content={visibleStepText} />
            </div>
          )}

          {toolRows.length > 0 && (
            <ul aria-label={`${label}工具调用`} className="space-y-0.5">
              {toolRows.map((row) => (
                <ToolRow
                  key={row.key}
                  step={row.step}
                  call={row.call}
                  stepVisible={stepVisible}
                  approvals={approvalsByToolUseId.get(row.call.toolUseId) ?? []}
                  latestPendingApprovalKey={latestPendingApprovalKey}
                  onResolveApproval={onResolveApproval}
                />
              ))}
            </ul>
          )}

          {trailingApprovals.length > 0 && (
            <div data-step-approvals className="px-2">
              {trailingApprovals.map((card) => {
                const key = approvalCardKey(card);
                return (
                  <ApprovalCard
                    key={key}
                    item={card}
                    autoFocus={key === latestPendingApprovalKey}
                    onResolve={onResolveApproval}
                  />
                );
              })}
            </div>
          )}

          {abnormalRow && (
            <ul aria-label={`${label}状态`} className="space-y-0.5">
              <AbnormalRow key={abnormalRow.key} step={abnormalRow.step} />
            </ul>
          )}
        </div>
      </Collapse>
    </li>
  );
}

export interface StepTimelineProps {
  steps: readonly TimelineStep[];
  summary: string;
  running?: boolean;
  status?: ChatMessageStatus;
  closingStepId?: string | null;
  approvalsByStepId?: ReadonlyMap<string, readonly ApprovalCardItem[]>;
  latestPendingApprovalKey?: string | null;
  onResolveApproval?: (item: ApprovalCardItem, decision: ApprovalDecision) => void;
}

// 汇总条与按步聚合时间轴：流中展开、正常完成自动收折（尊重用户手动切换）、异常终态保持展开；
// 外层 1px 竖向导轨无外框卡片、无阴影（patterns.md 第 4 节、ADR-0017 第 3–4 节）。
export function StepTimeline({
  steps,
  summary,
  running = false,
  status,
  closingStepId = null,
  approvalsByStepId,
  latestPendingApprovalKey = null,
  onResolveApproval = NOOP_APPROVAL,
}: StepTimelineProps) {
  const effectiveStatus = status ?? inferTimelineStatus(steps, running);
  const isRunning = effectiveStatus === "streaming";
  const outerAutoOpen = effectiveStatus !== "completed";
  const outerLockedOpen = steps.some((step) =>
    (approvalsByStepId?.get(step.id) ?? []).some(isPendingApproval),
  );
  const [outerManualOpen, setOuterManualOpen] = useState<boolean | null>(null);
  const effectiveOuterOpen = outerLockedOpen || (outerManualOpen ?? outerAutoOpen);
  const listId = useId();

  function handleOuterToggle() {
    // 存在 pending/submitting 审批卡锁定展开期间，忽略折叠点击以免篡改手动记忆态（ADR-0017 第 4 节）。
    if (outerLockedOpen) return;
    setOuterManualOpen(!(outerManualOpen ?? outerAutoOpen));
  }

  return (
    <div data-step-timeline>
      {/* status 不支持从内容取名：放在按钮内部会让 Chromium 算出空的按钮名称，所以包在按钮外层 */}
      <div role={isRunning ? "status" : undefined} className="flex">
        <button
          type="button"
          aria-expanded={effectiveOuterOpen}
          aria-controls={listId}
          onClick={handleOuterToggle}
          className={cn(ROW, "-mx-2 h-8 w-auto max-w-full text-ui text-fg-secondary hover:text-fg")}
        >
          {isRunning ? (
            <BreathingDot />
          ) : (
            <ListChecks size={14} strokeWidth={1.6} aria-hidden className="shrink-0" />
          )}
          <span className="truncate tabular-nums">{summary}</span>
          <ChevronRight
            size={14}
            strokeWidth={1.6}
            aria-hidden
            className={cn(
              "shrink-0 transition-transform duration-180 ease-apple",
              effectiveOuterOpen && "rotate-90",
            )}
          />
        </button>
      </div>
      <Collapse open={effectiveOuterOpen} id={listId}>
        <ol aria-label="执行步骤" className="mt-1 ml-1.5 space-y-1 border-l border-hairline py-0.5 pl-2">
          {steps.map((step, index) => (
            <StepGroup
              key={step.id}
              step={step}
              displayIndex={index + 1}
              totalSteps={steps.length}
              isLastStep={index === steps.length - 1}
              turnStatus={effectiveStatus}
              outerOpen={effectiveOuterOpen}
              hideText={closingStepId === step.id}
              approvals={approvalsByStepId?.get(step.id) ?? []}
              latestPendingApprovalKey={latestPendingApprovalKey}
              onResolveApproval={onResolveApproval}
            />
          ))}
        </ol>
      </Collapse>
    </div>
  );
}
