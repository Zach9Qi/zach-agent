import ChevronRight from "~icons/lucide/chevron-right";
import FileText from "~icons/lucide/file-text";
import Lightbulb from "~icons/lucide/lightbulb";
import ListChecks from "~icons/lucide/list-checks";
import Search from "~icons/lucide/search";
import Terminal from "~icons/lucide/terminal";
import { useId, useState } from "react";

import { cn } from "@/lib/cn";

import { Collapse } from "./Collapse";
import type { DemoStep, StepKind } from "./demo-data";

const STEP_ICONS: Record<StepKind, typeof FileText> = {
  think: Lightbulb,
  read: FileText,
  command: Terminal,
  search: Search,
};

const ROW =
  "flex w-full min-w-0 items-center gap-2 rounded-sm px-2 text-left transition-colors duration-140 ease-apple " +
  "hover:bg-fill-hover focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none";

function BreathingDot() {
  return <span aria-hidden className="size-1.5 shrink-0 rounded-full bg-accent dot-accent-halo animate-breathe" />;
}

function StepRow({ step }: { step: DemoStep }) {
  const [open, setOpen] = useState(false);
  const ioId = useId();
  const Icon = STEP_ICONS[step.kind];
  const name = `${step.action} ${step.target}`;

  return (
    <li>
      <button
        type="button"
        aria-expanded={open}
        aria-controls={ioId}
        onClick={() => setOpen((v) => !v)}
        className={cn(ROW, "h-7 text-ui")}
      >
        <Icon
          size={14}
          strokeWidth={1.6}
          aria-hidden
          className={cn("shrink-0", step.error ? "text-danger" : "text-fg-secondary")}
        />
        <span className="min-w-0 flex-1 truncate">
          <span className="text-fg">{step.action}</span> <span className="text-fg-secondary">{step.target}</span>
        </span>
        {step.running ? (
          <BreathingDot />
        ) : (
          <span className="shrink-0 text-meta text-fg-secondary tabular-nums">{step.duration}</span>
        )}
      </button>
      {step.error && <p className="pb-1 pl-7.5 text-meta text-danger">{step.error}</p>}
      <Collapse open={open} id={ioId}>
        <section
          aria-label={`${name} 的入参与出参`}
          className="mb-1.5 ml-7.5 max-h-48 overflow-auto rounded-sm bg-surface-subtle p-2.5 font-mono text-meta text-fg-secondary"
        >
          <p className="text-fg">入参</p>
          <pre className="whitespace-pre-wrap">{step.input}</pre>
          <p className="mt-2 text-fg">出参</p>
          <pre className="whitespace-pre-wrap">{step.output}</pre>
        </section>
      </Collapse>
    </li>
  );
}

export interface StepTimelineProps {
  summary: string;
  steps: DemoStep[];
  running?: boolean;
}

// 汇总条默认收敛，点击原位展开 1px 竖向导轨时间轴；不包外框卡片、不加阴影（patterns.md 第 4 节）。
export function StepTimeline({ summary, steps, running = false }: StepTimelineProps) {
  const [open, setOpen] = useState(false);
  const listId = useId();

  return (
    <div className="mb-3">
      <button
        type="button"
        aria-expanded={open}
        aria-controls={listId}
        onClick={() => setOpen((v) => !v)}
        className={cn(ROW, "h-8 w-auto bg-surface-raised px-2.5 text-ui text-fg-secondary shadow-card hover:text-fg")}
      >
        {running ? <BreathingDot /> : <ListChecks size={14} strokeWidth={1.6} aria-hidden className="shrink-0 text-fg-secondary" />}
        <span className="truncate tabular-nums">{summary}</span>
        <ChevronRight
          size={14}
          strokeWidth={1.6}
          aria-hidden
          className={cn("shrink-0 transition-transform duration-180 ease-apple", open && "rotate-90")}
        />
      </button>
      <Collapse open={open} id={listId}>
        <ol aria-label="执行步骤" className="mt-1 ml-1.5 border-l border-hairline py-0.5 pl-2">
          {steps.map((step) => (
            <StepRow key={step.id} step={step} />
          ))}
        </ol>
      </Collapse>
    </div>
  );
}
