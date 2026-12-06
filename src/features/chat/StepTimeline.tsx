import {
  ArrowDown,
  ArrowUp,
  ChevronRight,
  CircleSlash,
  CircleX,
  Clock,
  Gauge,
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
  TokenUsageDto,
} from "@/types/chat";

import { ApprovalCard } from "./ApprovalCard";
import { MarkdownContent } from "./MarkdownContent";
import { presentTool } from "./tool-presenters";
import {
  ABORTED_TOOL_TEXT,
  aggregateStepTokens,
  aggregateTurnTokens,
  approvalCardKey,
  buildStepRows,
  computeLiveElapsedMs,
  computeTokensPerSecond,
  computeTurnLiveElapsedMs,
  formatCompactRate,
  formatCompactTokenCount,
  formatDuration,
  formatLiveSeconds,
  formatTokenCount,
  formatTokensPerSecond,
  formatToolOutput,
  isPendingApproval,
  isStepWaitingForFirstToken,
  type DirectionalTokens,
} from "./trace-steps";
import { useLiveClock } from "./use-live-clock";
import { useSmoothedCount } from "./use-smoothed-count";

const ROW =
  "flex w-full min-w-0 items-center gap-2 rounded-sm px-2 text-left transition-colors duration-140 ease-apple " +
  "hover:bg-fill-hover focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none";

const STEP_BUTTON =
  "flex w-full min-w-0 flex-col rounded-sm px-2 py-1 text-left transition-colors duration-140 ease-apple " +
  "hover:bg-fill-hover focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none";

const MICRO_GROUP =
  "inline-flex items-center gap-1.5 rounded-xs bg-surface-subtle px-1.5 py-0.5 text-meta tabular-nums";

const DETAIL_BLOCK_BASE =
  "mb-1.5 ml-7.5 rounded-sm bg-surface-subtle p-2.5 font-mono text-meta text-fg-secondary";

const DETAIL_BLOCK = `${DETAIL_BLOCK_BASE} max-h-48 overflow-auto`;

const NOOP_APPROVAL = () => undefined;

function BreathingDot() {
  return <span aria-hidden className="size-1.5 shrink-0 rounded-full bg-fg-secondary animate-breathe" />;
}

function HairlineDivider() {
  return <span aria-hidden className="h-2.5 w-px shrink-0 bg-hairline" />;
}

function TokenMicroGroup({
  tokens,
  dataAttr,
  live,
}: {
  tokens: DirectionalTokens;
  dataAttr: "summary" | "step";
  live: boolean;
}) {
  // 流中 Token 按帧缓出过渡到真实值（终态立即落定），千级起缩写，悬浮 title 给出精确千分位值（T-041）。
  const smoothedInput = useSmoothedCount(tokens.inputTokens, live);
  const smoothedOutput = useSmoothedCount(tokens.outputTokens, live);
  const hasInput = tokens.inputTokens !== undefined && smoothedInput !== undefined;
  const hasOutput = tokens.outputTokens !== undefined && smoothedOutput !== undefined;
  if (!hasInput && !hasOutput) return null;
  return (
    <span
      data-metric-group="tokens"
      data-token-scope={dataAttr}
      className={MICRO_GROUP}
    >
      {hasInput && (
        <span
          data-token-direction="input"
          title={`上行 ${formatTokenCount(tokens.inputTokens as number)}`}
          className="inline-flex items-center gap-0.5"
        >
          <ArrowUp size={12} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
          <span className="sr-only">↑</span>
          <span className="font-medium text-fg">{formatCompactTokenCount(smoothedInput)}</span>
        </span>
      )}
      {hasInput && hasOutput && (
        <>
          {" "}
          <HairlineDivider />
        </>
      )}
      {hasOutput && (
        <span
          data-token-direction="output"
          title={`下行 ${formatTokenCount(tokens.outputTokens as number)}`}
          className="inline-flex items-center gap-0.5"
        >
          <ArrowDown size={12} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
          <span className="sr-only">↓</span>
          <span className="font-medium text-fg">{formatCompactTokenCount(smoothedOutput)}</span>
        </span>
      )}
    </span>
  );
}

function Metric({
  running,
  awaitingApproval = false,
  durationMs,
  liveMs,
}: {
  running: boolean;
  awaitingApproval?: boolean;
  durationMs: number | undefined;
  liveMs?: number | undefined;
}) {
  if (running) {
    if (awaitingApproval) {
      return (
        <span
          data-row-metric
          className="inline-flex shrink-0 items-center gap-1.5 text-meta text-fg-secondary tabular-nums"
        >
          <span>等待审批</span>
          <BreathingDot />
        </span>
      );
    }
    if (liveMs !== undefined) {
      return (
        <span
          data-row-metric
          className="inline-flex shrink-0 items-center gap-1.5 text-meta text-fg-secondary tabular-nums"
        >
          <span>{formatLiveSeconds(liveMs)}</span>
          <BreathingDot />
        </span>
      );
    }
    return <BreathingDot />;
  }
  if (durationMs === undefined) return null;
  return (
    <span data-row-metric className="shrink-0 text-meta text-fg-secondary tabular-nums">
      {formatDuration(durationMs)}
    </span>
  );
}

function firstLine(text: string): string {
  return text.trim().split(/\r?\n/)[0] ?? "";
}

interface DetailField {
  key: string;
  label: string;
  value: string;
  fullRow?: boolean;
}

function DetailGridSection({
  section,
  fields,
  separated,
}: {
  section: string;
  fields: readonly DetailField[];
  separated: boolean;
}) {
  if (fields.length === 0) return null;
  return (
    <dl
      data-usage-section={section}
      className={cn(
        "grid grid-cols-[repeat(auto-fill,minmax(88px,1fr))] gap-x-3 gap-y-1.5 tabular-nums",
        separated && "mt-2 border-t border-hairline pt-2",
      )}
    >
      {fields.map((field) => (
        <div
          key={field.key}
          className={cn("min-w-0", field.fullRow && "col-span-full")}
        >
          <dt className="font-sans text-meta text-fg-secondary">{field.label}</dt>
          <dd className={cn("font-mono text-meta font-medium text-fg", field.fullRow && "break-all")}>
            {field.value}
          </dd>
        </div>
      ))}
    </dl>
  );
}

function UsageDetail({
  step,
  includeModel = false,
  fallbackUnknownModel = false,
  includeStopReason = false,
  hasPrecedingContent = false,
}: {
  step: TimelineStep;
  includeModel?: boolean;
  fallbackUnknownModel?: boolean;
  includeStopReason?: boolean;
  hasPrecedingContent?: boolean;
}) {
  const modelName = step.model && step.model.trim() !== "" ? step.model : null;
  const identityFields: DetailField[] = [];
  if (includeModel && (modelName !== null || fallbackUnknownModel)) {
    identityFields.push({
      key: "model",
      label: "模型",
      value: modelName ?? "未知",
      fullRow: true,
    });
  }
  if (includeStopReason && step.stopReason) {
    identityFields.push({
      key: "stopReason",
      label: "停止原因",
      value:
        step.stopReason.kind === "other"
          ? `${step.stopReason.kind} ${step.stopReason.value}`
          : step.stopReason.kind,
      fullRow: true,
    });
  }

  const rate = computeTokensPerSecond(step);
  const timingFields: DetailField[] = [];
  if (step.firstTokenMs !== undefined) {
    timingFields.push({ key: "firstToken", label: "首字", value: formatDuration(step.firstTokenMs) });
  }
  if (step.modelDurationMs !== undefined) {
    timingFields.push({ key: "modelDuration", label: "模型", value: formatDuration(step.modelDurationMs) });
  }
  if (step.durationMs !== undefined) {
    timingFields.push({ key: "stepDuration", label: "整步", value: formatDuration(step.durationMs) });
  }
  if (rate !== null) {
    timingFields.push({ key: "rate", label: "速率", value: formatTokensPerSecond(rate) });
  }

  const effectiveUsage = step.usage ?? step.liveUsage;
  const tokenFields: DetailField[] = [];
  if (effectiveUsage?.inputTokens !== undefined) {
    tokenFields.push({ key: "input", label: "上行", value: formatTokenCount(effectiveUsage.inputTokens) });
  }
  if (effectiveUsage?.outputTokens !== undefined) {
    tokenFields.push({ key: "output", label: "下行", value: formatTokenCount(effectiveUsage.outputTokens) });
  }
  if (effectiveUsage?.cacheReadTokens !== undefined) {
    tokenFields.push({
      key: "cacheRead",
      label: "缓存读",
      value: formatTokenCount(effectiveUsage.cacheReadTokens),
    });
  }
  if (effectiveUsage?.cacheCreationTokens !== undefined) {
    tokenFields.push({
      key: "cacheCreation",
      label: "缓存写",
      value: formatTokenCount(effectiveUsage.cacheCreationTokens),
    });
  }
  if (effectiveUsage?.reasoningTokens !== undefined) {
    tokenFields.push({
      key: "reasoning",
      label: "推理",
      value: formatTokenCount(effectiveUsage.reasoningTokens),
    });
  }

  if (identityFields.length === 0 && timingFields.length === 0 && tokenFields.length === 0) {
    return null;
  }

  const hasIdentity = identityFields.length > 0;
  const hasTiming = timingFields.length > 0;
  return (
    <div data-usage-detail>
      <DetailGridSection
        section="identity"
        fields={identityFields}
        separated={hasPrecedingContent}
      />
      <DetailGridSection
        section="timing"
        fields={timingFields}
        separated={hasPrecedingContent || hasIdentity}
      />
      <DetailGridSection
        section="tokens"
        fields={tokenFields}
        separated={hasPrecedingContent || hasIdentity || hasTiming}
      />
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
  // 工具出参详情整体限高可滚动；推理/模型步仅对长文本正文限高，避免底部 <dl> 指标网格在窄屏被裁切。
  constrainDetailHeight?: boolean;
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
  constrainDetailHeight = true,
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
        <section
          aria-label={detailLabel}
          className={constrainDetailHeight ? DETAIL_BLOCK : DETAIL_BLOCK_BASE}
        >
          {children}
        </section>
      </Collapse>
      {afterDetail}
    </li>
  );
}

function ReasoningRow({
  step,
  nowMs,
  stepAwaitingApproval,
}: {
  step: TimelineStep;
  nowMs: number;
  stepAwaitingApproval: boolean;
}) {
  const running =
    step.status === "running" && step.toolCalls.length === 0 && step.modelDurationMs === undefined;
  const liveMs = running ? computeLiveElapsedMs(step, nowMs) : undefined;
  const target = step.thinkingText ? firstLine(step.thinkingText) : "内容已加密";
  const hasPreceding = Boolean(step.thinkingText) || step.hasRedactedThinking === true;
  return (
    <ExpandableRow
      label="reasoning"
      icon={Lightbulb}
      action="推理"
      target={target}
      metric={
        <Metric
          running={running}
          awaitingApproval={running && stepAwaitingApproval}
          durationMs={step.toolCalls.length === 0 ? (step.durationMs ?? step.modelDurationMs) : undefined}
          liveMs={liveMs}
        />
      }
      detailLabel="推理与 Token 详情"
      constrainDetailHeight={false}
    >
      {step.thinkingText && (
        <pre className="max-h-48 overflow-auto whitespace-pre-wrap">{step.thinkingText}</pre>
      )}
      {step.hasRedactedThinking && (
        <p className={cn(step.thinkingText && "mt-2")}>部分推理内容已由模型加密，无法查看</p>
      )}
      <UsageDetail step={step} includeModel hasPrecedingContent={hasPreceding} />
    </ExpandableRow>
  );
}

function ModelRow({
  step,
  nowMs,
  stepAwaitingApproval,
}: {
  step: TimelineStep;
  nowMs: number;
  stepAwaitingApproval: boolean;
}) {
  const modelName = step.model && step.model.trim() !== "" ? step.model : null;
  const running = step.status === "running" && step.modelDurationMs === undefined;
  const liveMs = running ? computeLiveElapsedMs(step, nowMs) : undefined;
  return (
    <ExpandableRow
      label="model"
      icon={MessageSquareText}
      action="模型响应"
      target={modelName ?? ""}
      metric={
        <Metric
          running={running}
          awaitingApproval={running && stepAwaitingApproval}
          durationMs={step.durationMs ?? step.modelDurationMs}
          liveMs={liveMs}
        />
      }
      detailLabel="模型步详情"
      constrainDetailHeight={false}
    >
      <UsageDetail
        step={step}
        includeModel
        fallbackUnknownModel
        includeStopReason
      />
    </ExpandableRow>
  );
}

function ToolRow({
  step,
  call,
  nowMs,
  stepVisible,
  approvals,
  latestPendingApprovalKey,
  onResolveApproval,
}: {
  step: TimelineStep;
  call: TimelineToolCall;
  nowMs: number;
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
  const toolRunning = call.status === "running";
  const toolAwaitingApproval =
    toolRunning && (approvals.some(isPendingApproval) || call.pausedAtMs !== undefined);
  const liveMs = toolRunning ? computeLiveElapsedMs(call, nowMs) : undefined;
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
      metric={
        <Metric
          running={toolRunning}
          awaitingApproval={toolAwaitingApproval}
          durationMs={call.durationMs}
          liveMs={liveMs}
        />
      }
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
  // 流中每步完成即收起，不等整轮结束；运行步与失败/中止步保持展开（T-041）。
  // 末步完成后暂不收起，留到 run_finished 按终态规则处理，避免异常收口时先收后展的抖动。
  if (turnStatus === "streaming") return step.status !== "completed" || isLastStep;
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
  nowMs: number;
  outerOpen: boolean;
  hideText: boolean;
  approvals: readonly ApprovalCardItem[];
  latestPendingApprovalKey: string | null;
  onResolveApproval: (item: ApprovalCardItem, decision: ApprovalDecision) => void;
}

// 单步聚合容器：双行结构化步头（首行步序+模型名+整步耗时，次行左对齐极简微分组指标带），
// 严禁卡片套框、彩色左竖条、彩色胶囊、渐变与阴影（ADR-0017/0019、patterns.md 第 4 节）。
function StepGroup({
  step,
  displayIndex,
  totalSteps,
  isLastStep,
  turnStatus,
  nowMs,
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
  const isStepRunning = step.status === "running";
  const stepAwaitingApproval = isStepRunning && (stepLockedOpen || step.pausedAtMs !== undefined);
  const liveStepMs = isStepRunning ? computeLiveElapsedMs(step, nowMs) : undefined;
  const stepRightStatus = stepAwaitingApproval
    ? "等待审批"
    : isStepRunning
      ? liveStepMs !== undefined
        ? formatLiveSeconds(liveStepMs)
        : null
      : step.durationMs !== undefined
        ? formatDuration(step.durationMs)
        : null;

  const waitingForFirstToken = isStepWaitingForFirstToken(step);
  const showWaitingTtft = waitingForFirstToken && liveStepMs !== undefined;
  const hasLockedTtft = !showWaitingTtft && step.firstTokenMs !== undefined;
  const rate = computeTokensPerSecond(step);
  const hasTimingGroup = showWaitingTtft || hasLockedTtft || rate !== null;
  const stepTokens = aggregateStepTokens(step);
  const hasTokenGroup =
    stepTokens !== undefined &&
    (stepTokens.inputTokens !== undefined || stepTokens.outputTokens !== undefined);
  const hasSecondaryRow = hasTimingGroup || hasTokenGroup;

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
        className={cn(STEP_BUTTON, "min-h-7 text-ui")}
      >
        <span data-step-primary className="flex w-full min-w-0 items-center gap-2">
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
            <span data-step-label className="shrink-0 font-medium text-fg">
              {label}
            </span>
            {/* 空格须作为独立文本节点，确保按钮可访问名称在步序、模型、耗时与指标间保持清晰分隔 */}
            {modelName && " "}
            {modelName && (
              <span
                data-step-model
                title={modelName}
                className="min-w-0 truncate font-mono text-meta text-fg-secondary"
              >
                {modelName}
              </span>
            )}
          </span>
          {stepRightStatus && " "}
          {stepRightStatus && (
            <span
              data-step-duration
              className="shrink-0 text-meta text-fg-secondary tabular-nums"
            >
              {stepRightStatus}
            </span>
          )}
          {isStepRunning && <BreathingDot />}
        </span>

        {hasSecondaryRow && (
          <>
            {" "}
            <span
              data-step-metrics
              className="mt-1 flex w-full min-w-0 flex-wrap items-center gap-x-2 gap-y-1 pl-5.5 text-meta tabular-nums"
            >
              {hasTimingGroup && (
                <span data-metric-group="timing" className={MICRO_GROUP}>
                  {showWaitingTtft && (
                    <span className="inline-flex items-center gap-1">
                      <Clock size={12} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
                      <span className="text-fg-secondary">等待首字</span>
                      {" "}
                      <span className="font-medium text-fg">{formatLiveSeconds(liveStepMs)}</span>
                    </span>
                  )}
                  {hasLockedTtft && (
                    <span className="inline-flex items-center gap-1">
                      <Clock size={12} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
                      <span className="text-fg-secondary">首字</span>
                      {" "}
                      <span className="font-medium text-fg">{formatDuration(step.firstTokenMs as number)}</span>
                    </span>
                  )}
                  {(showWaitingTtft || hasLockedTtft) && rate !== null && (
                    <>
                      {" "}
                      <HairlineDivider />
                    </>
                  )}
                  {rate !== null && (
                    <span
                      data-metric-rate
                      title={formatTokensPerSecond(rate)}
                      className="inline-flex items-center gap-1"
                    >
                      <Gauge size={12} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
                      <span className="font-medium text-fg">{formatCompactRate(rate)}</span>
                      {" "}
                      <span className="text-fg-secondary">tok/s</span>
                    </span>
                  )}
                </span>
              )}
              {hasTimingGroup && hasTokenGroup && " "}
              {hasTokenGroup && stepTokens && (
                <TokenMicroGroup tokens={stepTokens} dataAttr="step" live={turnStatus === "streaming"} />
              )}
            </span>
          </>
        )}
      </button>

      <Collapse open={effectiveOpen} id={bodyId}>
        <div className="space-y-1 pt-0.5 pb-1 pl-3">
          {leadRow && (
            <ul aria-label={`${label}推理与响应`} className="space-y-0.5">
              {leadRow.kind === "reasoning" ? (
                <ReasoningRow
                  key={leadRow.key}
                  step={leadRow.step}
                  nowMs={nowMs}
                  stepAwaitingApproval={stepAwaitingApproval}
                />
              ) : (
                <ModelRow
                  key={leadRow.key}
                  step={leadRow.step}
                  nowMs={nowMs}
                  stepAwaitingApproval={stepAwaitingApproval}
                />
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
                  nowMs={nowMs}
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
  summaryUsage?: TokenUsageDto | undefined;
  hasPendingApproval?: boolean;
  running?: boolean;
  status?: ChatMessageStatus;
  closingStepId?: string | null;
  approvalsByStepId?: ReadonlyMap<string, readonly ApprovalCardItem[]>;
  latestPendingApprovalKey?: string | null;
  onResolveApproval?: (item: ApprovalCardItem, decision: ApprovalDecision) => void;
}

// 汇总条与按步聚合时间轴：流中展开、正常完成自动收折（尊重用户手动切换）、异常终态保持展开；
// 外层 1px 竖向导轨无外框卡片、无阴影（patterns.md 第 4 节、ADR-0017/0019）。
export function StepTimeline({
  steps,
  summary,
  summaryUsage,
  hasPendingApproval = false,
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
  const outerLockedOpen =
    hasPendingApproval ||
    steps.some((step) => (approvalsByStepId?.get(step.id) ?? []).some(isPendingApproval));
  const [outerManualOpen, setOuterManualOpen] = useState<boolean | null>(null);
  const effectiveOuterOpen = outerLockedOpen || (outerManualOpen ?? outerAutoOpen);
  const listId = useId();

  // 仅当存在运行中且非审批挂起的计时目标时开启 100ms 时钟，空闲/暂停/卸载零后台定时器（ADR-0019 第 2 节）。
  const hasActiveTicker =
    isRunning &&
    !hasPendingApproval &&
    steps.some((step) => {
      if (step.status !== "running") return false;
      const stepApprovals = approvalsByStepId?.get(step.id) ?? [];
      const stepPaused = step.pausedAtMs !== undefined || stepApprovals.some(isPendingApproval);
      if (stepPaused) return false;
      return (
        step.startedAtMs !== undefined ||
        step.toolCalls.some(
          (call) =>
            call.status === "running" && call.startedAtMs !== undefined && call.pausedAtMs === undefined,
        )
      );
    });
  const nowMs = useLiveClock(hasActiveTicker);

  function handleOuterToggle() {
    // 存在 pending/submitting 审批卡锁定展开期间，忽略折叠点击以免篡改手动记忆态（ADR-0017 第 4 节）。
    if (outerLockedOpen) return;
    setOuterManualOpen(!(outerManualOpen ?? outerAutoOpen));
  }

  const summaryDurationMs = isRunning
    ? computeTurnLiveElapsedMs(steps, nowMs)
    : (() => {
        const timed = steps.filter((step) => step.durationMs !== undefined);
        return timed.length > 0
          ? timed.reduce((sum, step) => sum + (step.durationMs ?? 0), 0)
          : undefined;
      })();
  const summaryDurationText =
    summaryDurationMs !== undefined
      ? isRunning
        ? formatLiveSeconds(summaryDurationMs)
        : formatDuration(summaryDurationMs)
      : null;
  const summaryTokens = aggregateTurnTokens(steps, summaryUsage, effectiveStatus);
  const hasSummaryTokens =
    summaryTokens !== undefined &&
    (summaryTokens.inputTokens !== undefined || summaryTokens.outputTokens !== undefined);

  return (
    <div data-step-timeline>
      {/* status 不支持从内容取名：放在按钮内部会让 Chromium 算出空的按钮名称，所以包在按钮外层 */}
      <div role={isRunning ? "status" : undefined} className="flex">
        <button
          type="button"
          aria-expanded={effectiveOuterOpen}
          aria-controls={listId}
          onClick={handleOuterToggle}
          className={cn(
            ROW,
            "-mx-2 min-h-8 w-auto max-w-full flex-wrap gap-x-2 gap-y-1 py-1 text-ui text-fg-secondary hover:text-fg",
          )}
        >
          <span className="inline-flex min-w-0 max-w-full items-center gap-2">
            {isRunning ? (
              <BreathingDot />
            ) : (
              <ListChecks size={14} strokeWidth={1.6} aria-hidden className="shrink-0" />
            )}
            <span className="min-w-0 truncate tabular-nums" title={summary}>
              {summary}
            </span>
          </span>
          {summaryDurationText && " "}
          {summaryDurationText && (
            <span data-summary-duration data-metric-group="duration" className={MICRO_GROUP}>
              <Clock size={12} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />
              <span className="font-medium text-fg">{summaryDurationText}</span>
            </span>
          )}
          {hasSummaryTokens && summaryTokens && " "}
          {hasSummaryTokens && summaryTokens && (
            <TokenMicroGroup tokens={summaryTokens} dataAttr="summary" live={isRunning} />
          )}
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
              nowMs={nowMs}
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
