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
import type { TimelineStep, TimelineToolCall } from "@/types/chat";

import { presentTool } from "./tool-presenters";
import { ABORTED_TOOL_TEXT, buildTimelineRows, formatDuration, formatToolOutput } from "./trace-steps";

const ROW =
  "flex w-full min-w-0 items-center gap-2 rounded-sm px-2 text-left transition-colors duration-140 ease-apple " +
  "hover:bg-fill-hover focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none";

const DETAIL_BLOCK =
  "mb-1.5 ml-7.5 max-h-48 overflow-auto rounded-sm bg-surface-subtle p-2.5 font-mono text-meta text-fg-secondary";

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

function UsageDetail({ step }: { step: TimelineStep }) {
  if (!step.usage) return null;
  const reasoning = step.usage.reasoningTokens;
  return (
    <p className="mt-2 tabular-nums">
      Token 输入 {step.usage.inputTokens} · 输出 {step.usage.outputTokens}
      {reasoning !== undefined ? ` · 推理 ${reasoning}` : ""}
    </p>
  );
}

interface ExpandableRowProps {
  label: string;
  icon: LucideIcon;
  action: string;
  target: string;
  danger?: boolean;
  // 时间轴已展开且该行为运行中终端时自动展开一次；用户手动收起后不再抢夺，结束后不自动收起（T-034 Q1）。
  autoExpand?: boolean;
  metric: ReactNode;
  // 行下方的说明文字：报错原因用 text-danger，用户主动中止用中性灰。
  note?: { text: string; tone: "danger" | "neutral" } | undefined;
  detailLabel: string;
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
      <UsageDetail step={step} />
    </ExpandableRow>
  );
}

function ModelRow({ step }: { step: TimelineStep }) {
  return (
    <ExpandableRow
      label="model"
      icon={MessageSquareText}
      action="模型响应"
      target={step.model ?? ""}
      metric={<Metric running={step.status === "running"} durationMs={step.durationMs} />}
      detailLabel="模型步详情"
    >
      <p>模型 {step.model ?? "未知"}</p>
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
  timelineOpen,
}: {
  step: TimelineStep;
  call: TimelineToolCall;
  timelineOpen: boolean;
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
  return (
    <ExpandableRow
      label="tool"
      icon={icon}
      action={action}
      target={target}
      danger={isError}
      autoExpand={timelineOpen && call.toolName === "terminal_exec" && call.status === "running"}
      metric={<Metric running={call.status === "running"} durationMs={call.durationMs} />}
      note={note}
      detailLabel={`${action}${target ? ` ${target}` : ""} 的详情`}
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

export interface StepTimelineProps {
  steps: readonly TimelineStep[];
  summary: string;
  running?: boolean;
}

// 汇总胶囊默认收敛，点击原位展开 1px 竖向导轨时间轴；不包外框卡片、不加阴影（patterns.md 第 4 节）。
export function StepTimeline({ steps, summary, running = false }: StepTimelineProps) {
  const [open, setOpen] = useState(false);
  const listId = useId();
  const rows = buildTimelineRows(steps);

  return (
    <div data-step-timeline>
      {/* status 不支持从内容取名：放在按钮内部会让 Chromium 算出空的按钮名称，所以包在按钮外层 */}
      <div role={running ? "status" : undefined} className="flex">
        <button
          type="button"
          aria-expanded={open}
          aria-controls={listId}
          onClick={() => setOpen((value) => !value)}
          className={cn(ROW, "-mx-2 h-8 w-auto max-w-full text-ui text-fg-secondary hover:text-fg")}
        >
          {running ? (
            <BreathingDot />
          ) : (
            <ListChecks size={14} strokeWidth={1.6} aria-hidden className="shrink-0" />
          )}
          <span className="truncate tabular-nums">{summary}</span>
          <ChevronRight
            size={14}
            strokeWidth={1.6}
            aria-hidden
            className={cn("shrink-0 transition-transform duration-180 ease-apple", open && "rotate-90")}
          />
        </button>
      </div>
      <Collapse open={open} id={listId}>
        <ol aria-label="执行步骤" className="mt-1 ml-1.5 border-l border-hairline py-0.5 pl-2">
          {rows.map((row) => {
            switch (row.kind) {
              case "reasoning":
                return <ReasoningRow key={row.key} step={row.step} />;
              case "model":
                return <ModelRow key={row.key} step={row.step} />;
              case "tool":
                return <ToolRow key={row.key} step={row.step} call={row.call} timelineOpen={open} />;
              case "abnormal":
                return <AbnormalRow key={row.key} step={row.step} />;
            }
          })}
        </ol>
      </Collapse>
    </div>
  );
}
