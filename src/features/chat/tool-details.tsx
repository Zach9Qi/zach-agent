// 内置工具展开区的渲染组件；按工具解析入参与出参的逻辑在 tool-presenters.tsx。
// 展开区外层已是 bg-surface-subtle 等宽限高块（patterns.md 第 4 节），这里只排内容，不再套边框或底色。

import { useEffect, useRef, type ReactNode } from "react";

import { cn } from "@/lib/cn";
import type { DiffLine } from "@/lib/line-diff";
import type { LiveOutput } from "@/types/ui-chat";

/** 内置工具展开区首行：原始工具名，保留调试与审计所需的信息。 */
export function BuiltinDetail({ toolName, children }: { toolName: string; children: ReactNode }) {
  return (
    <>
      <p className="text-meta text-fg-secondary">{toolName}</p>
      {children}
    </>
  );
}

export function TextBlock({ text }: { text: string }) {
  return <pre className="mt-2 whitespace-pre-wrap">{text}</pre>;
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
      <pre className="whitespace-pre-wrap">{argumentsText}</pre>
      <Caption>出参</Caption>
      {liveOutput ? (
        <TerminalLiveOutput liveOutput={liveOutput} running={running} />
      ) : (
        <pre className="whitespace-pre-wrap">{outputText}</pre>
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
  stdout?: string | undefined;
  stderr?: string | undefined;
  truncatedNotice?: string | undefined;
}

export function TerminalCommand({ command }: { command: string }) {
  return <pre className="mt-2 whitespace-pre-wrap text-code text-fg">{`$ ${command}`}</pre>;
}

/** 运行中或刚中止时的实时输出区：输出段限高可滚动并自动跟随底部，保留上方工具名、命令与截断提示可见。 */
export function TerminalLiveOutput({
  liveOutput,
  running,
}: {
  liveOutput: LiveOutput;
  running: boolean;
}) {
  const preRef = useRef<HTMLPreElement | null>(null);

  useEffect(() => {
    if (!running) return;
    const pre = preRef.current;
    if (pre) {
      pre.scrollTop = pre.scrollHeight;
    }
  }, [liveOutput.text, running]);

  return (
    <>
      {liveOutput.truncated && (
        <p data-live-truncated className="mt-2 text-meta text-fg-secondary">
          仅显示最近 64 KiB 输出
        </p>
      )}
      <pre ref={preRef} data-live-output className="mt-1.5 max-h-24 overflow-auto whitespace-pre-wrap">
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
          <Caption>stdout</Caption>
          <pre className="whitespace-pre-wrap">{sections.stdout}</pre>
        </>
      )}
      {sections.stderr !== undefined && (
        <>
          <Caption>stderr</Caption>
          <pre className="whitespace-pre-wrap">{sections.stderr}</pre>
        </>
      )}
      {sections.truncatedNotice && <p className="mt-2 text-fg-secondary">{sections.truncatedNotice}</p>}
    </>
  );
}
