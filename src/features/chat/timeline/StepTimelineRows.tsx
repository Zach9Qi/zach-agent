// 步骤时间轴内的四类子行（推理、模型响应、工具调用、异常/中止）与可展开详情壳。

import {
  CircleSlash,
  CircleX,
  Lightbulb,
  MessageSquareText,
  type LucideIcon,
} from "lucide-react";
import { Fragment, useId, useState, type ReactNode } from "react";

import { cn } from "@/lib/cn";
import { firstNonEmptyLine } from "@/lib/format";
import { Collapse } from "@/lib/ui/collapse";
import type { ApprovalDecision, Platform } from "@/types/ipc-common";
import type {
  ApprovalCardItem,
  TimelineStep,
  TimelineToolCall,
} from "@/types/ui-chat";

import { ApprovalCard } from "../approval/ApprovalCard";
import { ABORTED_TOOL_TEXT, computeLiveElapsedMs } from "./step-format";
import {
  approvalCardKey,
  formatDeniedApprovalNote,
  isPendingApproval,
  resolveToolErrorDisplay,
} from "./step-projection";
import { Metric, ROW_BUTTON_CLASS, UsageDetail } from "./step-timeline-metrics";
import { presentTool } from "./tool-presenters";

const DETAIL_BLOCK_BASE =
  "mb-1.5 ml-2 rounded-sm bg-surface-subtle p-2.5 font-mono text-meta text-fg-secondary @lg:ml-7.5";

const DETAIL_BLOCK = `${DETAIL_BLOCK_BASE} max-h-48 overflow-auto`;

// 内置工具齐平壳：外层与终端块一致无外层 p-2.5 留白，由 ToolDetailFrame / ResponsiveDiffView 自身承接边线顶栏与滚动视口（T-096）。
const DETAIL_BLOCK_FRAMED =
  "mb-1.5 ml-2 overflow-hidden rounded-sm bg-surface-subtle font-mono text-code text-fg @lg:ml-7.5";

// 内嵌只读终端面直接承载 bg-terminal-bg / text-terminal-fg，不再嵌套在 bg-surface-subtle 外壳中（零框套框）。
const DETAIL_BLOCK_TERMINAL =
  "mt-1 mb-2 ml-2 overflow-hidden rounded-sm border border-hairline bg-terminal-bg text-terminal-fg @lg:ml-7.5";

// 4 态有限状态机：区分自动展开（"auto"）与用户手动展开/收起（"open"/"closed"），
// 使两阶段事件序（tool_call_started -> approval_requested）可暂收未手动操作的自动展开并在获批后恢复，
// 同时始终尊重用户手动切换与正常完成后的已展开状态。
type ExpandMode = "idle" | "auto" | "open" | "closed";

interface ExpandableRowProps {
  label: string;
  icon: LucideIcon;
  action: string;
  target: string;
  danger?: boolean;
  // 时间轴与所属步骤均已展开且该行为运行中终端时自动展开一次；用户手动收起后不再抢夺，结束后不自动收起（T-034 Q1）。
  autoExpand?: boolean;
  // 过程叙事流中允许自动展开项在离场后恢复收起（仅回收 "auto" 态，绝不覆写用户手动 "open"/"closed"；T-052）。
  autoCollapseWhenInactive?: boolean;
  // 审批挂起期间抑制自动展开，若尚未被用户手动操作则从 "auto" 退回 "idle"（T-051）。
  suppressAutoExpand?: boolean;
  // 可选次级统计（如 edit 的中性灰 `+12 -4`），排在耗时之前。
  statsText?: string | null | undefined;
  metric: ReactNode;
  // 行说明：常规错误/拒绝落在触发行下方；终端短状态（退出码/超时/信号/已中止且非 alert）收敛至触发行右侧耗时前单处呈现。
  note?:
    | { text: string; tone: "danger" | "neutral"; isAlert?: boolean; inline?: boolean }
    | undefined;
  detailLabel: string;
  // default：常规工具浅底限高块；framed：带固定顶栏与内部滚动视口的高亮/Diff 详情壳；unconstrained：推理/模型步不限高；terminal：内嵌只读终端面。
  detailVariant?: "default" | "framed" | "unconstrained" | "terminal";
  afterDetail?: ReactNode;
  children: ReactNode;
}

function renderDiffStats(statsText: string): ReactNode {
  const parts = statsText.split(" ");
  return parts.map((part, index) => {
    const toneClass = part.startsWith("+")
      ? "text-success"
      : part.startsWith("-")
        ? "text-danger"
        : "text-fg-secondary";
    return (
      <Fragment key={`${part}-${index}`}>
        {index > 0 && " "}
        <span className={toneClass}>{part}</span>
      </Fragment>
    );
  });
}

function ExpandableRow({
  label,
  icon: Icon,
  action,
  target,
  danger = false,
  autoExpand = false,
  autoCollapseWhenInactive = false,
  suppressAutoExpand = false,
  statsText,
  metric,
  note,
  detailLabel,
  detailVariant = "default",
  afterDetail,
  children,
}: ExpandableRowProps) {
  const [mode, setMode] = useState<ExpandMode>(() =>
    autoExpand && !suppressAutoExpand ? "auto" : "idle",
  );
  const shouldReleaseAuto = suppressAutoExpand || (autoCollapseWhenInactive && !autoExpand);
  if (shouldReleaseAuto && mode === "auto") {
    setMode("idle");
  } else if (autoExpand && !suppressAutoExpand && mode === "idle") {
    setMode("auto");
  }
  const open =
    mode === "open" ||
    (mode === "auto" && !shouldReleaseAuto) ||
    (mode === "idle" && autoExpand && !suppressAutoExpand);
  const detailId = useId();
  // 终端展开后由下方内嵌终端流完整呈现命令，触发行视觉收口为「运行 + 状态/耗时」避免上下重复两遍同一命令，
  // 同时以 sr-only 保留完整可访问名称供键盘与辅助技术识别。
  const hideExpandedTarget = open && detailVariant === "terminal";
  const inlineNote = note && note.inline && !note.isAlert ? note : undefined;
  const belowNote = note && !inlineNote ? note : undefined;
  return (
    <li data-timeline-row={label}>
      <button
        type="button"
        aria-expanded={open}
        aria-controls={detailId}
        onClick={() => setMode(open ? "closed" : "open")}
        className={cn(ROW_BUTTON_CLASS, "h-7 text-ui")}
      >
        <Icon
          size={14}
          strokeWidth={1.6}
          aria-hidden
          className={cn("shrink-0", danger ? "text-danger" : "text-fg-secondary")}
        />
        <span className="relative min-w-0 flex-1 truncate">
          <span className="text-fg">{action}</span>
          {/* 空格须作为独立文本节点，写进 span 内会在可访问名称计算中被裁掉 */}
          {target && " "}
          {target && (
            <span className={hideExpandedTarget ? "sr-only" : "text-fg-secondary"}>{target}</span>
          )}
        </span>
        {statsText && " "}
        {statsText && (
          <span
            data-tool-stats
            className="shrink-0 font-mono text-meta font-medium tabular-nums"
          >
            {renderDiffStats(statsText)}
          </span>
        )}
        {inlineNote && " "}
        {inlineNote && (
          <span
            data-tool-status
            className={cn(
              "shrink-0 text-meta tabular-nums",
              inlineNote.tone === "danger" ? "font-medium text-danger" : "text-fg-secondary",
            )}
          >
            {inlineNote.text}
          </span>
        )}
        {inlineNote && metric && " "}
        {metric}
      </button>
      {belowNote && (
        <p
          role={belowNote.isAlert ? "alert" : undefined}
          className={cn(
            "pb-1 pl-2 text-meta @lg:pl-7.5",
            belowNote.tone === "danger"
              ? "whitespace-pre-wrap break-words text-danger"
              : "truncate text-fg-secondary",
          )}
        >
          {belowNote.text}
        </p>
      )}
      <Collapse open={open} id={detailId}>
        <section
          aria-label={detailLabel}
          data-inline-terminal={detailVariant === "terminal" ? "" : undefined}
          className={
            detailVariant === "terminal"
              ? DETAIL_BLOCK_TERMINAL
              : detailVariant === "framed"
                ? DETAIL_BLOCK_FRAMED
                : detailVariant === "unconstrained"
                  ? DETAIL_BLOCK_BASE
                  : DETAIL_BLOCK
          }
        >
          {children}
        </section>
      </Collapse>
      {afterDetail}
    </li>
  );
}

export function ReasoningRow({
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
  const target = step.thinkingText ? firstNonEmptyLine(step.thinkingText) : "内容已加密";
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
      detailVariant="unconstrained"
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

export function ModelRow({
  step,
  nowMs,
  stepAwaitingApproval,
  suppressHeaderDuplicates = false,
}: {
  step: TimelineStep;
  nowMs: number;
  stepAwaitingApproval: boolean;
  /** 按步视图中步头已呈现模型名与整步耗时，隐藏子行重复展示（无步头的过程流回落仍完整显示）。 */
  suppressHeaderDuplicates?: boolean;
}) {
  const modelName = step.model && step.model.trim() !== "" ? step.model : null;
  const running = step.status === "running" && step.modelDurationMs === undefined;
  const liveMs = running ? computeLiveElapsedMs(step, nowMs) : undefined;
  const rowDurationMs = suppressHeaderDuplicates
    ? undefined
    : (step.durationMs ?? step.modelDurationMs);
  return (
    <ExpandableRow
      label="model"
      icon={MessageSquareText}
      action="模型响应"
      target={suppressHeaderDuplicates ? "" : (modelName ?? "")}
      metric={
        <Metric
          running={running}
          awaitingApproval={running && stepAwaitingApproval}
          durationMs={rowDurationMs}
          liveMs={liveMs}
        />
      }
      detailLabel="模型步详情"
      detailVariant="unconstrained"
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

export function ToolRow({
  step,
  call,
  nowMs,
  stepVisible,
  workspaceRoot,
  platform,
  approvals,
  latestPendingApprovalKey,
  alertError,
  onResolveApproval,
  autoExpandOverride,
  autoCollapseWhenInactive = false,
  statsText,
}: {
  step: TimelineStep;
  call: TimelineToolCall;
  nowMs: number;
  stepVisible: boolean;
  workspaceRoot?: string | null | undefined;
  platform?: Platform | null | undefined;
  approvals: readonly ApprovalCardItem[];
  latestPendingApprovalKey: string | null;
  alertError?: string | undefined;
  onResolveApproval: (item: ApprovalCardItem, decision: ApprovalDecision) => void;
  autoExpandOverride?: boolean | undefined;
  autoCollapseWhenInactive?: boolean | undefined;
  statsText?: string | null | undefined;
}) {
  const isError = call.status === "error";
  const cancelled = call.status === "cancelled";
  const pendingApprovals = approvals.filter(isPendingApproval);
  const deniedCard = approvals.find((card) => card.status === "denied");
  const abortedCard = approvals.find((card) => card.status === "aborted");
  const hasPendingAttachedApproval = pendingApprovals.length > 0;
  // 附着审批已收敛为拒绝或中止（如 { resolved: false } 竞态或 max_steps_exceeded）时，工具不再处于运行/等待审批态。
  const approvalHalted =
    !hasPendingAttachedApproval && (deniedCard !== undefined || abortedCard !== undefined);
  const toolRunning = call.status === "running" && !approvalHalted;
  const toolAwaitingApproval =
    toolRunning && (hasPendingAttachedApproval || call.pausedAtMs !== undefined);
  const presentation = presentTool(call, {
    workspaceRoot,
    platform,
    awaitingApproval: toolAwaitingApproval,
  });
  const isTerminal = presentation.detailSurface === "terminal";
  const deniedNote = formatDeniedApprovalNote(deniedCard);
  // 用户主动停止不是故障：cancelled 工具中性显示，说明固定为中止文案；出参（可能带 isError 的真实输出）只在展开区审计。
  // 归属工具行的拒绝/中止卡不保留大卡片（T-053）：错误文案经 resolveToolErrorDisplay 与 hasTimelineCarryingChatError 共享同一判定。
  // terminal_exec 的短状态摘要（退出码/超时/信号/已中止）直接收敛到触发行右侧耗时前单处呈现，避免与展开终端面重复。
  const note = cancelled
    ? { text: ABORTED_TOOL_TEXT, tone: "neutral" as const, inline: isTerminal }
    : isError
      ? (() => {
          const resolved = resolveToolErrorDisplay(call, step.error, deniedNote, alertError);
          const inlineTerminalStatus =
            isTerminal && !resolved.isAlert && presentation.errorNote === resolved.text;
          return {
            text: resolved.text,
            tone: "danger" as const,
            isAlert: resolved.isAlert,
            inline: inlineTerminalStatus,
          };
        })()
      : deniedNote
        ? { text: deniedNote, tone: "danger" as const }
        : abortedCard
          ? { text: ABORTED_TOOL_TEXT, tone: "neutral" as const, inline: isTerminal }
          : undefined;
  const { icon, action, target } = presentation;
  const liveMs = toolRunning ? computeLiveElapsedMs(call, nowMs) : undefined;

  // 仅未决审批卡挂载在工具行正下方；已批准、已拒绝、已中止均退场由工具行自身状态承接（T-053）。
  const afterDetail =
    pendingApprovals.length > 0 ? (
      <div className="px-2">
        {pendingApprovals.map((card) => {
          const key = approvalCardKey(card);
          return (
            <ApprovalCard
              key={key}
              item={card}
              workspaceRoot={workspaceRoot}
              autoFocus={key === latestPendingApprovalKey}
              onResolve={onResolveApproval}
            />
          );
        })}
      </div>
    ) : undefined;
  const hasLiveOutputToPreserve =
    call.status === "cancelled" &&
    call.output === undefined &&
    call.liveOutput !== undefined &&
    call.liveOutput.text.length > 0;
  const defaultAutoExpand =
    stepVisible &&
    call.toolName === "exec" &&
    !toolAwaitingApproval &&
    (toolRunning || hasLiveOutputToPreserve);
  // 已中止终端仅在当屏保留实时输出时自动展开；切离重载剥离 liveOutput 后自动恢复收起，避免空“已中止”详情块卡在展开态。
  const releaseAutoWhenInactive = autoCollapseWhenInactive || call.status === "cancelled";
  return (
    <ExpandableRow
      label="tool"
      icon={icon}
      action={action}
      target={target}
      danger={isError || (deniedCard !== undefined && !cancelled)}
      // 审批挂起时工具尚未获批执行，抑制并暂收未手动操作的自动展开；获批恢复运行后再自动展开一次（T-051）。
      autoExpand={autoExpandOverride !== undefined ? stepVisible && !toolAwaitingApproval && autoExpandOverride : defaultAutoExpand}
      autoCollapseWhenInactive={releaseAutoWhenInactive}
      suppressAutoExpand={toolAwaitingApproval}
      statsText={statsText}
      metric={
        <Metric
          running={toolRunning}
          awaitingApproval={toolAwaitingApproval}
          hasAttachedApproval={hasPendingAttachedApproval}
          durationMs={call.durationMs}
          liveMs={liveMs}
        />
      }
      note={note}
      detailLabel={`${action}${target ? ` ${target}` : ""} 的详情`}
      detailVariant={
        presentation.detailSurface === "terminal"
          ? "terminal"
          : presentation.detailSurface === "framed"
            ? "framed"
            : "default"
      }
      afterDetail={afterDetail}
    >
      {presentation.detail}
    </ExpandableRow>
  );
}

export function AbnormalRow({
  step,
  alertError,
}: {
  step: TimelineStep;
  alertError?: string | undefined;
}) {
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
      {failed && step.error && (
        <p
          role={alertError !== undefined && step.error === alertError ? "alert" : undefined}
          className="pb-1 pl-2 text-meta whitespace-pre-wrap break-words text-danger @lg:pl-7.5"
        >
          {step.error}
        </p>
      )}
    </li>
  );
}
