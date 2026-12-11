// 内置工具展开区的渲染组件；按工具解析入参与出参的逻辑在 tool-presenters.tsx。
// 展开区外层已是 bg-surface-subtle 等宽限高块（patterns.md 第 4 节），这里只排内容，不再套边框或底色。

import { Terminal } from "lucide-react";
import { useLayoutEffect, useRef, type ReactNode } from "react";

import { cn } from "@/lib/cn";
import type { DiffLine } from "@/lib/line-diff";
import type { LiveOutput } from "@/types/ui-chat";

/** 内置工具展开区首行：原始工具名与可选右端快捷动作（如「在终端中查看」）。 */
export function BuiltinDetail({
  toolName,
  headerAction,
  children,
}: {
  toolName: string;
  headerAction?: ReactNode;
  children: ReactNode;
}) {
  return (
    <>
      <div className="flex items-center justify-between gap-2">
        <p className="text-meta text-fg-secondary">{toolName}</p>
        {headerAction}
      </div>
      {children}
    </>
  );
}

/** 终端工具展开区右端轻联动按钮：一键展开右栏并聚焦对应终端标签（ADR-0026 第 5 节）。 */
export function TerminalLinkButton({
  terminalId,
  awaitingInput = false,
  onOpenTerminal,
}: {
  terminalId: string;
  awaitingInput?: boolean;
  onOpenTerminal: (terminalId: string) => void;
}) {
  const label = awaitingInput ? "接管终端" : "在终端中查看";
  return (
    <button
      type="button"
      data-open-terminal={terminalId}
      onClick={() => onOpenTerminal(terminalId)}
      className={cn(
        "inline-flex shrink-0 items-center gap-1 rounded-xs px-1.5 py-0.5 font-sans text-meta font-medium transition-colors duration-140 focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none",
        awaitingInput
          ? "bg-warning-soft text-warning hover:bg-fill-hover"
          : "text-accent hover:bg-accent-soft",
      )}
    >
      <Terminal size={12} strokeWidth={1.6} aria-hidden className="shrink-0" />
      <span>{label}</span>
    </button>
  );
}

export function TextBlock({ text }: { text: string }) {
  return <pre className="mt-2 break-words whitespace-pre-wrap">{text}</pre>;
}

export function Caption({ children }: { children: ReactNode }) {
  return <p className="mt-2 text-fg">{children}</p>;
}

/** 未知工具的通用展示：入参 JSON 与出参文本（或实时输出）两段。 */
export function GenericDetail({
  argumentsText,
  outputText,
  liveOutput,
  running = false,
}: {
  argumentsText: string;
  outputText: string;
  liveOutput?: LiveOutput | undefined;
  running?: boolean;
}) {
  return (
    <>
      <p className="text-fg">入参</p>
      <pre className="break-words whitespace-pre-wrap">{argumentsText}</pre>
      <Caption>出参</Caption>
      {liveOutput ? (
        <TerminalLiveOutput liveOutput={liveOutput} running={running} />
      ) : (
        <pre className="break-words whitespace-pre-wrap">{outputText}</pre>
      )}
    </>
  );
}

const DIFF_PREFIX: Record<DiffLine["kind"], string> = { same: "  ", del: "- ", add: "+ " };

// 增删行采用克制语义信号色（翡翠绿 / 宝石红），上下文保持中性次级灰，统一 px-1 保持列首像素对齐。
const DIFF_TONE: Record<DiffLine["kind"], string | undefined> = {
  same: "px-1 text-fg-secondary",
  del: "rounded-xs bg-danger-soft px-1 text-danger",
  add: "rounded-xs bg-success-soft px-1 text-success",
};

export function DiffBlock({
  lines,
  className = "mt-2 whitespace-pre-wrap",
}: {
  lines: readonly DiffLine[];
  className?: string;
}) {
  return (
    <pre className={className}>
      {lines.map((line, index) => (
        <span key={index} data-diff-line={line.kind} className={cn("block", DIFF_TONE[line.kind])}>
          {DIFF_PREFIX[line.kind] + line.text}
        </span>
      ))}
    </pre>
  );
}

export interface TerminalSections {
  statusLabel: string;
  failed: boolean;
  runningInTerminal?: boolean | undefined;
  stdout?: string | undefined;
  stderr?: string | undefined;
  truncatedNotice?: string | undefined;
}

export function TerminalCommand({ command }: { command: string }) {
  return <pre className="mt-2 break-words whitespace-pre-wrap text-code text-fg">{`$ ${command}`}</pre>;
}

const LIVE_STICK_THRESHOLD_PX = 24;

/** 运行中或刚中止时的实时输出区：采用 useLayoutEffect 同步贴底跟随（用户手动上翻后暂不抢滚，滚回底部恢复）。 */
export function TerminalLiveOutput({
  liveOutput,
  running,
}: {
  liveOutput: LiveOutput;
  running: boolean;
}) {
  const preRef = useRef<HTMLPreElement | null>(null);
  const stickRef = useRef(true);

  useLayoutEffect(() => {
    if (!running || !stickRef.current) return;
    const pre = preRef.current;
    if (pre) {
      pre.scrollTop = pre.scrollHeight;
    }
  }, [liveOutput.text, running]);

  function handleScroll() {
    const pre = preRef.current;
    if (!pre) return;
    stickRef.current = pre.scrollHeight - pre.scrollTop - pre.clientHeight <= LIVE_STICK_THRESHOLD_PX;
  }

  return (
    <>
      {liveOutput.truncated && (
        <p data-live-truncated className="mt-2 text-meta text-fg-secondary">
          仅显示最近 64 KiB 输出
        </p>
      )}
      <pre
        ref={preRef}
        data-live-output
        onScroll={handleScroll}
        className="mt-1.5 max-h-24 overflow-auto whitespace-pre-wrap"
      >
        {liveOutput.text}
      </pre>
    </>
  );
}

export function TerminalResult({ sections }: { sections: TerminalSections }) {
  return (
    <>
      <p className={cn("mt-2 text-meta", sections.failed && "text-danger")}>{sections.statusLabel}</p>
      {sections.stdout !== undefined && (
        <>
          <Caption>{sections.runningInTerminal ? "当前屏幕" : "stdout"}</Caption>
          <pre className="break-words whitespace-pre-wrap">{sections.stdout}</pre>
        </>
      )}
      {sections.stderr !== undefined && (
        <>
          <Caption>stderr</Caption>
          <pre className="break-words whitespace-pre-wrap">{sections.stderr}</pre>
        </>
      )}
      {sections.truncatedNotice && <p className="mt-2 text-fg-secondary">{sections.truncatedNotice}</p>}
    </>
  );
}
